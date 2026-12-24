//! The owner's share links (#121): each lets whoever holds it into the room in one role, until
//! it expires or is taken back. The key is shown once, when it is made; afterwards a link is
//! known by its id, the hash the relay keeps, so a list of links never holds a working one.
//!
//! [`Links`] keeps them apart from the rest of [`Collab`], so a host that settles away from the
//! session (#714) can still answer `share.links` at once.
use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use nodecraft_sync::{Frame, Grant, LinkKey, MAX_LINKS, Role};
use nodecraft_types::{Error, ErrorKind};

use super::Collab;

/// The host service the `share.link_*` commands ask: a host sharing a session registers it
/// and passes each request to [`Collab::links_request`].
pub const LINKS_SERVICE: &str = "share.links";

/// The most revoked links each connection takes back again: every link a project may have can be
/// revoked at once while the relay is away.
const MAX_REVOKED: usize = MAX_LINKS;

/// How long after a link runs out by this computer's clock its owner also takes it back
/// ([`Links::expire`]), in seconds: the relay, whose clock decides, has then said so itself
/// unless that clock is behind.
const LAPSED_FOR: u64 = 5;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List,
    Create {
        role: Role,
        name: String,
        #[serde(default)]
        expires: Option<u64>,
    },
    Update {
        id: String,
        role: Role,
        name: String,
        #[serde(default)]
        expires: Option<u64>,
    },
    Revoke {
        id: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    links: Vec<KeptLink>,
    revoked: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptLink {
    id: String,
    role: Role,
    name: String,
    #[serde(default)]
    expires: Option<u64>,
}

/// The owner's share links, by hash, and those taken back. The relay keeps links only while the
/// room is open, so each connection sends them again ([`Links::again`]).
#[derive(Default)]
pub struct Links {
    links: BTreeMap<[u8; 32], Grant>,
    revoked: Vec<[u8; 32]>,
    /// Frames for the relay since the last [`Links::take`].
    outbox: Vec<Frame>,
}

impl Collab {
    /// Carries out one `share.links` request at `now` (seconds since 1970); the frames it
    /// needs go out at the next publish.
    pub fn links_request(&mut self, request: &Value, now: u64) -> Result<Value, Error> {
        let answer = self.links.request(self.role, request, now)?;
        self.outbox.extend(self.links.take());
        Ok(answer)
    }
}

impl Links {
    /// Carries out one `share.links` request at `now` (seconds since 1970) for a session in
    /// `role`; the frames it needs wait for [`Links::take`].
    pub fn request(&mut self, role: Option<Role>, request: &Value, now: u64) -> Result<Value, Error> {
        if role != Some(Role::Owner) {
            return Err(Error::new(ErrorKind::Forbidden, "only who shared the project manages its share links"));
        }
        let request: Request =
            serde_json::from_value(request.clone()).map_err(|_| Error::new(ErrorKind::InvalidInput, "a share link request isn't readable"))?;
        match request {
            Request::List => {
                // The relay forgets a link once it runs out, and so does its owner.
                let links: Vec<Value> = self.live(now).map(|(hash, grant)| entry(hash, grant)).collect();
                Ok(json!({"links": links, "max": MAX_LINKS}))
            }
            Request::Create { role, name, expires } => {
                let grant = terms(role, name, expires, now)?;
                if self.live(now).count() >= MAX_LINKS {
                    return Err(Error::new(ErrorKind::Overflow, "the project has as many share links as it may"));
                }
                let mut bytes = [0u8; 32];
                getrandom::fill(&mut bytes).map_err(|_| Error::new(ErrorKind::Internal, "share link entropy is unavailable"))?;
                let key = LinkKey::from_bytes(bytes);
                let hash = key.hash();
                self.put(hash, grant.clone());
                let mut out = entry(&hash, &grant);
                if let Value::Object(fields) = &mut out {
                    fields.insert("key".into(), Value::String(key.as_str().to_owned()));
                }
                Ok(out)
            }
            Request::Update { id, role, name, expires } => {
                let hash = self.known(&id, now)?;
                let grant = terms(role, name, expires, now)?;
                self.put(hash, grant.clone());
                Ok(entry(&hash, &grant))
            }
            Request::Revoke { id } => {
                let hash = self.known(&id, now)?;
                self.links.remove(&hash);
                // Another device of the owner's may still hold the link, so each connection
                // takes it back again; only the latest revokes are kept for that.
                self.remember_revoked(hash);
                self.outbox.push(Frame::LinkRevoke(hash));
                Ok(json!({"id": id, "revoked": true}))
            }
        }
    }

    fn live(&self, now: u64) -> impl Iterator<Item = (&[u8; 32], &Grant)> {
        self.links.iter().filter(move |(_, grant)| grant.live(now))
    }

    fn known(&self, id: &str, now: u64) -> Result<[u8; 32], Error> {
        self.live(now)
            .find(|(hash, _)| hex(hash) == id)
            .map(|(hash, _)| *hash)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no share link has that id; it may have expired or been revoked"))
    }

    /// Lets go of the links that ran out by `now` (seconds since 1970), taking each back too, so
    /// a relay whose clock is behind this computer's doesn't let people in for longer than was
    /// asked for. Their terms, for the person to be told. A host calls it every so often.
    pub fn expire(&mut self, now: u64) -> Vec<Grant> {
        let lapsed: Vec<[u8; 32]> = self.links.iter().filter(|(_, grant)| !grant.live(now.saturating_sub(LAPSED_FOR))).map(|(hash, _)| *hash).collect();
        lapsed
            .into_iter()
            .filter_map(|hash| {
                self.outbox.push(Frame::LinkRevoke(hash));
                self.links.remove(&hash)
            })
            .collect()
    }

    /// The links that let people in at `now` (seconds since 1970), by id, with their terms.
    pub fn list(&self, now: u64) -> Vec<(String, Grant)> {
        self.live(now).map(|(hash, grant)| (hex(hash), grant.clone())).collect()
    }

    /// The frames for the relay since the last call.
    pub fn take(&mut self) -> Vec<Frame> {
        std::mem::take(&mut self.outbox)
    }

    /// What a new connection is told: the links taken back, then those that still let people in.
    /// Frames not yet taken are dropped; these hold what they said.
    pub fn again(&mut self) -> Vec<Frame> {
        self.outbox.clear();
        let mut frames: Vec<Frame> = self.revoked.iter().map(|hash| Frame::LinkRevoke(*hash)).collect();
        frames.extend(self.links.iter().map(|(hash, grant)| Frame::LinkPut { hash: *hash, grant: grant.clone() }));
        frames
    }

    /// The links and those taken back, to keep across a restart ([`Links::restore`]): their
    /// hashes and terms, never a key.
    pub fn kept(&self) -> Value {
        let links: Vec<Value> = self.links.iter().map(|(hash, grant)| entry(hash, grant)).collect();
        json!({"links": links, "revoked": self.revoked.iter().map(hex).collect::<Vec<_>>()})
    }

    /// The links [`Links::kept`] made `kept` of. One that isn't readable, or more than a room may
    /// have, is an error: a link lost without a word could no longer be taken back.
    pub fn restore(kept: &Value) -> Result<Self, Error> {
        let unreadable = || Error::new(ErrorKind::InvalidInput, "the share links kept for this project aren't readable");
        let kept: Kept = serde_json::from_value(kept.clone()).map_err(|_| unreadable())?;
        if kept.links.len() > MAX_LINKS || kept.revoked.len() > MAX_REVOKED {
            return Err(unreadable());
        }
        let mut links = Self::default();
        for KeptLink { id, role, name, expires } in kept.links {
            let grant = Grant { role, name, expires };
            grant.validate()?;
            links.links.insert(unhex(&id).ok_or_else(unreadable)?, grant);
        }
        for id in &kept.revoked {
            links.revoked.push(unhex(id).ok_or_else(unreadable)?);
        }
        Ok(links)
    }

    /// Takes over what another window did about the links of the same room, as it was `kept`: what
    /// it revoked is revoked, and if that was `later` than anything done here, its terms count.
    pub fn learn(&mut self, kept: Links, later: bool) {
        for (hash, grant) in kept.links {
            let known = self.links.contains_key(&hash);
            if !self.revoked.contains(&hash) && (known && later || !known && self.links.len() < MAX_LINKS) {
                self.links.insert(hash, grant);
            }
        }
        for hash in kept.revoked {
            self.links.remove(&hash);
            self.remember_revoked(hash);
        }
    }

    /// Notes `hash` as taken back, as the latest; past [`MAX_REVOKED`] the oldest is forgotten.
    fn remember_revoked(&mut self, hash: [u8; 32]) {
        self.revoked.retain(|old| *old != hash);
        if self.revoked.len() >= MAX_REVOKED {
            self.revoked.remove(0);
        }
        self.revoked.push(hash);
    }

    fn put(&mut self, hash: [u8; 32], grant: Grant) {
        self.revoked.retain(|old| *old != hash);
        self.links.insert(hash, grant.clone());
        self.outbox.push(Frame::LinkPut { hash, grant });
    }
}

fn terms(role: Role, name: String, expires: Option<u64>, now: u64) -> Result<Grant, Error> {
    let grant = Grant { role, name, expires };
    grant.validate()?;
    if !grant.live(now) {
        return Err(Error::new(ErrorKind::InvalidInput, "a share link's expiry must be in the future"));
    }
    Ok(grant)
}

fn entry(hash: &[u8; 32], grant: &Grant) -> Value {
    json!({"id": hex(hash), "role": grant.role.as_str(), "name": grant.name, "expires": grant.expires})
}

pub(super) fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        let at = index.checked_mul(2)?;
        *byte = u8::from_str_radix(text.get(at..at.checked_add(2)?)?, 16).ok()?;
    }
    Some(out)
}

pub(super) fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
