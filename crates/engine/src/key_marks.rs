//! Which key a request was sent with (#1264): what is saved with it, so that whoever asks for it again
//! knows whether the key in use is still the one it went out with, however and wherever that key was
//! changed. Under another account's key its idempotency key means nothing, and it would be bought twice.
//!
//! A [`KeyMark`] is 64 bits of a BLAKE3 hash that is keyed with a random secret of this installation. No key
//! can be read from it, and without that secret no guess at one can be tried on it. Marks of two
//! installations say nothing about each other. A mark is written into the run journal on this computer and
//! nowhere else, and prints as nothing.
use crate::provider_setup::{Readiness, slot_adapter};
use crate::secrets::{Account, Secret, SecretError, SecretStore};
use crate::settings::ProviderSettings;
use nodecraft_providers::Provider;
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_types::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, PoisonError};

/// See the module docs.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyMark(u64);

impl std::fmt::Debug for KeyMark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyMark(…)")
    }
}

impl KeyMark {
    /// Of an adapter that whoever built it knows no key of.
    pub const NONE: Self = Self(0);
    /// Of a server that knows its jobs whatever key it is asked with.
    const ANY: Self = Self(1);

    /// A mark that stands for the key called `number`, where no key is read: for tests.
    pub const fn numbered(number: u32) -> Self {
        // Beside those that mean something else, and far from it.
        Self((number as u64).saturating_add(2))
    }
}

/// Whether the account that is asked now is the one a request was sent to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Whose {
    Same,
    /// Its provider's key or address is another one now, perhaps another account's.
    Another,
    /// Nobody here knows: it was saved by an earlier NodeCraft, or one of the keys couldn't be read.
    Unknown,
}

impl Whose {
    /// Of a request without a handle, sent with the key `sent_with`, where `now` is in use.
    pub(crate) fn of(sent_with: Option<KeyMark>, now: Option<KeyMark>) -> Self {
        match (sent_with, now) {
            (_, Some(KeyMark::ANY)) => Self::Same,
            (Some(then), Some(now)) if then == now => Self::Same,
            (Some(_), Some(_)) => Self::Another,
            _ => Self::Unknown,
        }
    }
}

/// An adapter, and the mark of the key it was built with: none where that couldn't be made out.
#[derive(Clone)]
pub struct Made {
    pub(crate) provider: Arc<dyn Provider>,
    pub(crate) key: Option<KeyMark>,
}

impl Made {
    pub fn new(provider: Arc<dyn Provider>, key: Option<KeyMark>) -> Self {
        // A ComfyUI server of one's own keeps its jobs by the ids they were given. Comfy Cloud runs its
        // workflows as jobs of an account.
        let any = provider.id() == "comfyui" && !provider.metered_comfy_workflows();
        Self { key: if any { Some(KeyMark::ANY) } else { key }, provider }
    }
    pub fn provider(&self) -> &Arc<dyn Provider> {
        &self.provider
    }
}

/// For whoever builds adapters without a key to change, such as a program that ends with its run.
impl From<Arc<dyn Provider>> for Made {
    fn from(provider: Arc<dyn Provider>) -> Self {
        Self::new(provider, Some(KeyMark::NONE))
    }
}

/// The name of the file the secret is kept in.
pub const SECRET_FILE: &str = "key-marks.secret";

#[derive(Clone, Copy, Default)]
enum Keeping {
    /// For as long as this program runs, where no journal is kept either.
    #[default]
    Unmade,
    Made([u8; 32]),
    /// It is to be kept in a file and can't be: no mark would hold at the next start.
    Lost,
}

/// Makes the marks of one installation.
#[derive(Clone, Default)]
pub struct KeyMarks(Arc<Mutex<Keeping>>);

impl KeyMarks {
    fn lock(&self) -> std::sync::MutexGuard<'_, Keeping> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps the secret in the folder `dir` of the app's own files, readable for this account alone, beside
    /// the journal its marks are in. Call before the first adapter is made. Where that fails there are no
    /// marks: a request is then said to be from a key nobody knows, and is never sent by itself.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn keep_in(&self, dir: &std::path::Path) -> Result<(), Error> {
        let kept = secret_in(dir);
        *self.lock() = kept.as_ref().map_or(Keeping::Lost, |secret| Keeping::Made(*secret));
        kept.map(drop)
    }

    fn secret(&self) -> Option<[u8; 32]> {
        let mut keeping = self.lock();
        if matches!(*keeping, Keeping::Unmade) {
            *keeping = crate::execution_identity::nonce().map_or(Keeping::Lost, Keeping::Made);
        }
        match *keeping {
            Keeping::Made(secret) => Some(secret),
            Keeping::Unmade | Keeping::Lost => None,
        }
    }

    /// The adapter that `make` builds for setup key `slot` with `settings`, reading its keys from what it is
    /// given in place of `keys`, with the mark of all it read: a provider may have several secrets, an
    /// optional one or none. The address it is sent to counts where a person sets it.
    pub fn make(
        &self,
        slot: &str,
        settings: &ProviderSettings,
        keys: &dyn SecretStore,
        make: impl FnOnce(&dyn SecretStore) -> Result<Arc<dyn Provider>, Readiness>,
    ) -> Result<Made, Readiness> {
        let hash = self.secret().map(|secret| {
            let mut hash = blake3::Hasher::new_keyed(&secret);
            part(&mut hash, Some("nodecraft.key-mark.v1"));
            let adapter = slot_adapter(slot);
            part(&mut hash, Some(adapter));
            // With a named key, that key's address. Without it nothing is built.
            let settings = crate::named_keys::settings_for(slot, settings).unwrap_or(std::borrow::Cow::Borrowed(settings));
            part(&mut hash, address(adapter, &settings));
            hash
        });
        let read = Reading { keys, hash: Mutex::new(hash) };
        let provider = make(&read)?;
        let hash = read.hash.into_inner().unwrap_or_else(PoisonError::into_inner);
        let mark = hash.and_then(|hash| hash.finalize().as_bytes().first_chunk::<8>().map(|bytes| KeyMark(u64::from_le_bytes(*bytes).max(2))));
        Ok(Made::new(provider, mark))
    }
}

/// Feeds `text`, or that there is none, so that no two lists of parts look alike.
fn part(hash: &mut blake3::Hasher, text: Option<&str>) {
    match text {
        Some(text) => {
            hash.update(&[1]).update(&u64::try_from(text.len()).unwrap_or(u64::MAX).to_le_bytes()).update(text.as_bytes());
        }
        None => {
            hash.update(&[0]);
        }
    }
}

/// Where `adapter`'s requests go, if a person set it: another server doesn't know what this one was sent.
pub fn address<'a>(adapter: &str, settings: &'a ProviderSettings) -> Option<&'a str> {
    let set = match adapter {
        "litellm" | "litellm-images" => settings.litellm_url.as_deref(),
        "azure-openai" => settings.azure_openai_url.as_deref(),
        "bedrock" => settings.bedrock_region.as_deref(),
        _ if adapter.starts_with("google-") => settings.google_cloud_location.as_deref(),
        _ => settings.base_urls.get(adapter).and_then(|entry| entry.text()),
    };
    set.map(|address| address.trim().trim_end_matches('/')).filter(|address| !address.is_empty())
}

/// The key store, noting what is read. What was put in no hash is forgotten here: keys aren't kept.
struct Reading<'a> {
    keys: &'a dyn SecretStore,
    /// `None` once something couldn't be read.
    hash: Mutex<Option<blake3::Hasher>>,
}

impl SecretStore for Reading<'_> {
    fn get(&self, account: &Account) -> Result<Option<Secret>, SecretError> {
        let found = self.keys.get(account);
        let mut hash = self.hash.lock().unwrap_or_else(PoisonError::into_inner);
        match (&found, hash.as_mut()) {
            (Ok(key), Some(hash)) => {
                part(hash, Some(account.as_str()));
                part(hash, key.as_ref().map(Secret::expose));
            }
            (Err(_), _) => *hash = None,
            (Ok(_), None) => {}
        }
        found
    }
    fn set(&self, account: &Account, secret: &Secret) -> Result<(), SecretError> {
        self.keys.set(account, secret)
    }
    fn delete(&self, account: &Account) -> Result<bool, SecretError> {
        self.keys.delete(account)
    }
}

/// The secret kept in `dir`, made when there is none, or none that can be used.
#[cfg(not(target_arch = "wasm32"))]
fn secret_in(dir: &std::path::Path) -> Result<[u8; 32], Error> {
    use std::io::{ErrorKind as Io, Read};
    // Never what the file holds.
    let failed = |what: &str, error: &std::io::Error| Error::new(ErrorKind::Internal, format!("{what}: {}", error.kind()));
    let path = dir.join(SECRET_FILE);
    match std::fs::File::open(&path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(33).read_to_end(&mut bytes).map_err(|error| failed("the secret of the key marks can't be read", &error))?;
            if let Ok(secret) = <[u8; 32]>::try_from(bytes) {
                return Ok(secret);
            }
            // Whoever could read or write that one isn't to have the next.
            let _ = std::fs::remove_file(&path);
        }
        Err(error) if error.kind() == Io::NotFound => {}
        Err(error) => return Err(failed("the secret of the key marks can't be read", &error)),
    }
    let secret = crate::execution_identity::nonce()?;
    std::fs::create_dir_all(dir).map_err(|error| failed("the folder of the key marks can't be made", &error))?;
    craft_atomic::WriteOptions::default()
        .with_new_file_permissions(craft_atomic::NewFilePermissions::Private)
        .atomic_write(&path, &secret)
        .map_err(|error| Error::new(ErrorKind::Internal, format!("the secret of the key marks can't be kept: {error}")))?;
    Ok(secret)
}

#[cfg(test)]
#[path = "key_marks/tests.rs"]
mod tests;
