//! Merging private backing files. Every imported asset has a file of its own, and a session may
//! hold only so many open, so small files are packed together into larger ones.
//!
//! A pack merges files of like size, as a log-structured store does: a large pack is left alone
//! until what would join it is about as large, so an asset is rewritten a few times over a
//! session's life and not once per pack. The copying holds neither the store's operation gate nor
//! its cache, so edits and reads go on meanwhile; only binding the result takes the cache, briefly.
use super::*;

/// The backing-file count at which output, and an idle session, pack first.
pub(crate) const COMPACT_BEFORE_OUTPUT: u64 = 24;
/// The count at which an import can't go on without packing.
pub(super) const COMPACT_BEFORE_IMPORT: u64 = 30;
/// The count at which only a pack still fits, since it opens a file before it closes any.
const ONLY_A_PACK: u64 = crate::disk_quota::MAX_BACKINGS - 1;
/// What a pack beside the session leaves free on the disk, for the recovery journal and a save:
/// an edit that finds the disk full breaks the journal.
const SPARE: u64 = 1 << 30;
/// A pack brings the count to this, however large the files are.
const TARGET: u64 = 16;

/// What came of a pack beside the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compacted {
    /// It brought the number of files down.
    Packed,
    /// There was nothing to gain.
    Nothing,
    /// It needs this many bytes free on the disk, which has fewer. Nothing was written.
    NoSpace(u64),
}
/// The cached assets sharing one backing file.
pub(super) struct Group<T> {
    pub bytes: u64,
    /// Nothing but the cache holds the file, so packing it away closes it.
    pub reclaimable: bool,
    pub items: Vec<T>,
}
/// The groups to merge, smallest first, when `count` files are open. Fewer than two is no merge.
pub(super) fn choose<T>(count: u64, mut groups: Vec<Group<T>>) -> Vec<Group<T>> {
    groups.sort_by_key(|group| group.bytes);
    let mut left = count.saturating_add(1);
    let (mut chosen, mut sum) = (Vec::new(), 0u64);
    for group in groups {
        if chosen.len() >= 2 && left <= TARGET && group.bytes / 2 > sum {
            break;
        }
        left = left.saturating_sub(u64::from(group.reclaimable));
        sum = sum.saturating_add(group.bytes);
        chosen.push(group);
    }
    chosen
}

/// Takes `lock` once it is free, looking at `cancel` meanwhile: its holder may be copying for long.
pub(super) fn wait_for<'a>(lock: &'a Mutex<()>, cancel: &TransferCancel) -> Result<std::sync::MutexGuard<'a, ()>, Error> {
    loop {
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::WouldBlock) => cancel.check()?,
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(unavailable()),
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

struct Record {
    hash: Blake3,
    /// Keeps the asset's identity, and so its cache record, through the copy.
    identity: Arc<AssetIdentity>,
    range: AssetRange,
    crc32: u32,
}
struct Plan(Vec<Record>);

impl AssetContext {
    /// Packs once `threshold` files are open; see [`choose`]. Runs under the operation gate,
    /// and `stage` when the caller holds the staging pool.
    pub(super) fn pack_if_needed(
        &self,
        cancel: &TransferCancel,
        metrics: &StreamMetrics,
        threshold: u64,
        stage: Option<&crate::disk_quota::StageOperation<'_>>,
    ) -> Result<(), Error> {
        let workspace = self.0.workspace.as_ref().ok_or_else(unavailable)?;
        if workspace.quota().backing_count()? < threshold {
            return Ok(());
        }
        // One running in the background is nearly done with the same work.
        let _packing = wait_for(&self.0.packing, cancel)?;
        let count = workspace.quota().backing_count()?;
        if count < threshold {
            return Ok(());
        }
        let groups = self.groups()?;
        let reclaimable = groups.iter().filter(|group| group.reclaimable).count() as u64;
        if count.saturating_sub(reclaimable).saturating_add(1) >= 31 {
            return Err(Error::new(ErrorKind::Busy, "retired readers retain backing capacity; release them before importing"));
        }
        let Some(plan) = Plan::of(choose(count, groups))? else { return Ok(()) };
        let ranges = plan.ranges();
        let sealed = match stage {
            Some(stage) => workspace.seal_pack_in(stage, &ranges, cancel, metrics)?,
            None => workspace.seal_pack(&ranges, cancel, metrics)?,
        };
        drop(ranges);
        self.bind(plan, sealed, cancel, metrics)
    }
    /// Packs in the background once [`COMPACT_BEFORE_OUTPUT`] files are open, so that imports and
    /// saves find it done. It takes neither the operation gate nor the staging pool: both stay
    /// free for the session.
    pub(crate) fn compact_aside(&self, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<Compacted, Error> {
        let workspace = self.0.workspace.as_ref().ok_or_else(unavailable)?;
        let Ok(_packing) = self.0.packing.try_lock() else { return Ok(Compacted::Nothing) };
        self.compact_locked(workspace, COMPACT_BEFORE_OUTPUT, SPARE, cancel, metrics)
    }
    /// [`Self::compact_aside`] for one more file, once there is no room for it without packing.
    /// Until then a pack that is running, which may copy gigabytes, isn't waited for. The last file
    /// is a pack's: rather than give it away, this uses the disk's last space, and refuses when
    /// that isn't enough.
    pub(super) fn compact_for_one_more(&self, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<(), Error> {
        let workspace = self.0.workspace.as_ref().ok_or_else(unavailable)?;
        if workspace.quota().backing_count()? < COMPACT_BEFORE_IMPORT {
            return Ok(());
        }
        let _packing = wait_for(&self.0.packing, cancel)?;
        let last = workspace.quota().backing_count()? >= ONLY_A_PACK;
        match self.compact_locked(workspace, COMPACT_BEFORE_IMPORT, if last { 0 } else { SPARE }, cancel, metrics)? {
            Compacted::NoSpace(needed) if last => Err(Error::new(
                ErrorKind::Busy,
                format!(
                    "Not enough free disk space to store another media file: about {} must be free. Free some space, then try again.",
                    crate::space::size(needed)
                ),
            )),
            _ => Ok(()),
        }
    }
    fn compact_locked(
        &self,
        workspace: &crate::NativeAssetWorkspace,
        threshold: u64,
        spare: u64,
        cancel: &TransferCancel,
        metrics: &StreamMetrics,
    ) -> Result<Compacted, Error> {
        let count = workspace.quota().backing_count()?;
        if count < threshold {
            return Ok(Compacted::Nothing);
        }
        let chosen = choose(count, self.groups()?);
        // A pack that closes no more files than it opens gains nothing.
        if chosen.iter().filter(|group| group.reclaimable).count() < 2 {
            return Ok(Compacted::Nothing);
        }
        // The copy is written before the files it replaces go.
        let needed = chosen.iter().fold(spare, |sum, group| sum.saturating_add(group.bytes));
        if workspace.free_space().is_some_and(|free| free < needed) {
            return Ok(Compacted::NoSpace(needed));
        }
        let Some(plan) = Plan::of(chosen)? else { return Ok(Compacted::Nothing) };
        let sealed = workspace.seal_pack_aside(&plan.ranges(), cancel, metrics)?;
        self.bind(plan, sealed, cancel, metrics)?;
        Ok(Compacted::Packed)
    }
    /// The bytes output's own pack would write first, once assets of the sizes `copies` are verified
    /// into a file each. `None` when there are too few files to pack.
    pub(super) fn pack_estimate(&self, copies: &[u64]) -> Result<Option<u64>, Error> {
        let workspace = self.0.workspace.as_ref().ok_or_else(unavailable)?;
        let count = workspace.quota().backing_count()?.saturating_add(copies.len() as u64);
        if count < COMPACT_BEFORE_OUTPUT {
            return Ok(None);
        }
        // Under the cache for as long as the inventory holds the files: a pack counting their
        // readers meanwhile would take it for one.
        let cache = self.0.cache.lock().map_err(|_| unavailable())?;
        let mut groups: Vec<Group<()>> =
            Self::groups_of(&cache)?.into_iter().map(|group| Group { bytes: group.bytes, reclaimable: group.reclaimable, items: Vec::new() }).collect();
        drop(cache);
        groups.extend(copies.iter().map(|bytes| Group { bytes: *bytes, reclaimable: true, items: Vec::new() }));
        // Many copies pack on the way, in an order not known here: as if all went into one.
        if !copies.is_empty() && count >= COMPACT_BEFORE_IMPORT {
            return Ok(Some(groups.iter().fold(0u64, |sum, group| sum.saturating_add(group.bytes))));
        }
        let chosen = choose(count, groups);
        Ok((chosen.len() >= 2).then(|| chosen.iter().fold(0u64, |sum, group| sum.saturating_add(group.bytes))))
    }
    /// For the holder of `packing`: no other inventory exists meanwhile.
    fn groups(&self) -> Result<Vec<Group<Record>>, Error> {
        Self::groups_of(&*self.0.cache.lock().map_err(|_| unavailable())?)
    }
    fn groups_of(cache: &BTreeMap<Blake3, crate::asset_context::CacheRecord>) -> Result<Vec<Group<Record>>, Error> {
        let mut groups: Vec<Group<Record>> = Vec::new();
        for (hash, record) in cache.iter() {
            let Some(identity) = record.identity.upgrade() else { continue };
            let range = &record.data.range;
            let item = Record { hash: *hash, identity, range: range.clone(), crc32: record.data.crc32 };
            match groups.iter_mut().find(|group| group.items.first().is_some_and(|first| first.range.same_backing(range))) {
                Some(group) => {
                    group.bytes = group.bytes.saturating_add(range.byte_len());
                    group.items.push(item);
                }
                None => {
                    groups.try_reserve(1).map_err(|_| invalid("cannot allocate bounded backing inventory"))?;
                    groups.push(Group { bytes: range.byte_len(), reclaimable: false, items: vec![item] });
                }
            }
        }
        // While the cache is held no new reader can appear for a file only it holds. The
        // cache's clone and this inventory's are two each.
        for group in &mut groups {
            group.reclaimable = group.items.first().is_some_and(|first| first.range.backing_references() == group.items.len().saturating_mul(2));
        }
        Ok(groups)
    }
    /// Checks every asset in the pack, then has the cache read it there.
    fn bind(&self, plan: Plan, sealed: crate::native_assets::SealedBytes, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<(), Error> {
        let packed = sealed.range()?;
        let mut moved = Vec::new();
        moved.try_reserve_exact(plan.0.len()).map_err(|_| invalid("cannot allocate bounded asset relocation plan"))?;
        let mut offset = 0u64;
        for record in plan.0 {
            let bytes = record.identity.bytes;
            let range = packed.slice(offset, bytes)?;
            offset = offset.checked_add(bytes).ok_or_else(|| invalid("asset pack extent overflow"))?;
            let actual = crate::asset_source::copy_and_hash(&range, &mut std::io::sink(), cancel, metrics)?;
            if actual.hash != record.hash || actual.crc32 != record.crc32 || actual.bytes != bytes {
                return Err(invalid("asset pack does not match verified identities"));
            }
            moved.push((record, range));
        }
        cancel.check()?;
        let mut cache = self.0.cache.lock().map_err(|_| unavailable())?;
        for (record, range) in &moved {
            // The asset may have gone meanwhile, or been verified afresh into another file.
            if let Some(cached) = cache.get_mut(&record.hash)
                && cached.identity.upgrade().is_some_and(|owner| Arc::ptr_eq(&owner, &record.identity))
                && cached.data.range.same_backing(&record.range)
            {
                cached.data.range = range.clone();
            }
        }
        drop(cache);
        // The old files close with `moved`. Never an error from here: the cache reads the pack.
        Ok(())
    }
}
impl Plan {
    fn of(chosen: Vec<Group<Record>>) -> Result<Option<Self>, Error> {
        if chosen.len() < 2 {
            return Ok(None);
        }
        let mut records = Vec::new();
        records.try_reserve_exact(chosen.iter().map(|group| group.items.len()).sum()).map_err(|_| invalid("cannot allocate bounded asset relocation plan"))?;
        records.extend(chosen.into_iter().flat_map(|group| group.items));
        Ok(Some(Self(records)))
    }
    fn ranges(&self) -> Vec<AssetRange> {
        self.0.iter().map(|record| record.range.clone()).collect()
    }
}

#[cfg(test)]
mod tests;
