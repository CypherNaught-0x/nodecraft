use super::*;
use crate::provider_setup::{HostEnv, make};
use crate::secrets::MemoryStore;
use nodecraft_providers::llm::{BEDROCK, BEDROCK_AWS_ACCESS_KEY_ID, BEDROCK_AWS_EXPIRATION, BEDROCK_AWS_SECRET_ACCESS_KEY, BEDROCK_AWS_SESSION_TOKEN};
use nodecraft_providers::{BoxFuture, Http, HttpRequest, HttpResponse, ProviderError};

struct NoHttp;
impl Http for NoHttp {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("building an adapter asks nobody")
    }
}

/// Installation, key store and settings, as an app window has them.
#[derive(Default)]
struct Here {
    marks: KeyMarks,
    keys: MemoryStore,
    settings: ProviderSettings,
}

impl Here {
    fn save(&self, account: &str, key: &str) {
        self.keys.set(&Account::new(account).unwrap(), &Secret::new(key).unwrap()).unwrap();
    }
    fn remove(&self, account: &str) {
        self.keys.delete(&Account::new(account).unwrap()).unwrap();
    }
    fn made(&self, slot: &str) -> Result<Made, Readiness> {
        made(&self.marks, slot, &self.settings, &self.keys)
    }
    fn mark(&self, slot: &str) -> Option<KeyMark> {
        self.made(slot).map_err(|why| format!("{slot}: {why:?}")).unwrap().key
    }
}

fn made(marks: &KeyMarks, slot: &str, settings: &ProviderSettings, keys: &dyn SecretStore) -> Result<Made, Readiness> {
    marks.make(slot, settings, keys, |keys| make(slot, &HostEnv { keys, http: Arc::new(NoHttp), settings, now_ms: Arc::new(|| 0), progress: None }))
}

const FIRST: &str = "first-fixture-key-not-real-0001";
const SECOND: &str = "second-fixture-key-not-real-0002";

#[test]
fn the_same_key_has_the_same_mark_and_one_put_back_is_the_first_again() {
    let here = Here::default();
    here.save("fal", FIRST);
    let first = here.mark("fal");
    here.save("fal", FIRST);
    assert!(first.is_some() && here.mark("fal") == first, "saved again unchanged");
    here.save("fal", SECOND);
    let second = here.mark("fal");
    assert!(second.is_some() && second != first);
    here.save("openai", SECOND);
    assert_eq!(here.mark("fal"), second, "another provider's key says nothing about this one's");
    here.save("fal", FIRST);
    assert_eq!(here.mark("fal"), first, "put back");
    assert_eq!((Whose::of(first, second), Whose::of(second, second)), (Whose::Another, Whose::Same));
    here.remove("fal");
    assert!(matches!(here.made("fal"), Err(Readiness::NeedsKey { .. })));
}

#[test]
fn every_secret_of_a_provider_counts() {
    let here = Here { settings: ProviderSettings { bedrock_region: Some("us-east-1".into()), ..Default::default() }, ..Default::default() };
    let mut seen = Vec::new();
    let mut changed = |what: &str| {
        let mark = here.mark("bedrock");
        assert!(mark.is_some() && !seen.contains(&mark), "{what}");
        seen.push(mark);
    };
    // AWS's published example credentials, never real ones.
    here.save(BEDROCK_AWS_ACCESS_KEY_ID, "AKIDEXAMPLE");
    here.save(BEDROCK_AWS_SECRET_ACCESS_KEY, "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY");
    changed("an access key and its secret");
    here.save(BEDROCK_AWS_ACCESS_KEY_ID, "AKIDEXAMPLE2");
    changed("another access key");
    here.save(BEDROCK_AWS_SECRET_ACCESS_KEY, "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEZ");
    changed("another secret");
    here.save(BEDROCK_AWS_SESSION_TOKEN, "public-fixture-session-token");
    changed("a session token");
    here.save(BEDROCK_AWS_EXPIRATION, "2999-01-01T00:00:00Z");
    changed("its end");
    here.save(BEDROCK, "bedrock-public-fixture-key");
    changed("an API key in place of all these");
    here.save(BEDROCK_AWS_SESSION_TOKEN, "public-fixture-session-token-2");
    assert_eq!(Some(&here.mark("bedrock")), seen.last(), "what isn't used says nothing");
}

#[test]
fn an_address_a_person_set_counts_and_a_key_may_be_missing() {
    let mut here = Here { settings: ProviderSettings { litellm_url: Some("https://proxy.example".into()), ..Default::default() }, ..Default::default() };
    let open = here.mark("litellm");
    assert!(open.is_some(), "a server without a key has a mark as well");
    here.save("litellm", FIRST);
    let keyed = here.mark("litellm");
    assert!(keyed.is_some() && keyed != open);
    here.settings.litellm_url = Some("https://other.example".into());
    assert_ne!(here.mark("litellm"), keyed, "another server doesn't know the request");
    here.settings.litellm_url = Some(" https://proxy.example/ ".into());
    assert_eq!(here.mark("litellm"), keyed, "the same address");

    here.settings.azure_openai_url = Some("https://one.openai.azure.com".into());
    here.save("azure-openai", FIRST);
    let azure = here.mark("azure-openai");
    here.settings.azure_openai_url = Some("https://two.openai.azure.com".into());
    assert!(azure.is_some() && here.mark("azure-openai") != azure);

    here.save("openai", FIRST);
    let own = here.mark("openai");
    here.settings.base_urls.insert("openai".into(), "https://proxy.example/v1".into());
    assert!(own.is_some() && here.mark("openai") != own, "an endpoint in place of the provider's own");
}

/// It keeps its jobs by the ids they were given, so nothing about its token matters. Comfy Cloud, which its
/// cards can run on too, bills an account.
#[test]
fn a_comfyui_server_of_ones_own_knows_its_jobs_whatever_the_token() {
    let here = Here { settings: ProviderSettings::with_comfyui("http://127.0.0.1:8188", "salt"), ..Default::default() };
    let slot = crate::provider_setup::comfy_slot(&here.settings.default_comfy().unwrap().name);
    let bare = here.mark(&slot);
    here.keys.set(&Account::server("comfyui", "http://127.0.0.1:8188").unwrap(), &Secret::new(FIRST).unwrap()).unwrap();
    let token = here.mark(&slot);
    assert_eq!((bare, token), (Some(KeyMark::ANY), Some(KeyMark::ANY)));
    assert!([None, Some(KeyMark::NONE), Some(KeyMark::numbered(1))].into_iter().all(|then| Whose::of(then, token) == Whose::Same));

    let cloud = crate::settings::ComfyServer::cloud(&here.settings.default_comfy().unwrap().name);
    let here = Here { settings: ProviderSettings { comfyui: vec![cloud], ..here.settings }, ..Default::default() };
    here.save("comfy-cloud", FIRST);
    let first = here.mark(&slot);
    here.save("comfy-cloud", SECOND);
    assert!(first.is_some() && first != Some(KeyMark::ANY) && here.mark(&slot) != first);
}

/// A key store that can't be opened.
struct Locked;
impl SecretStore for Locked {
    fn get(&self, _: &Account) -> Result<Option<Secret>, SecretError> {
        Err(SecretError::Denied("locked".into()))
    }
    fn set(&self, _: &Account, _: &Secret) -> Result<(), SecretError> {
        Err(SecretError::Denied("locked".into()))
    }
    fn delete(&self, _: &Account) -> Result<bool, SecretError> {
        Err(SecretError::Denied("locked".into()))
    }
}

/// A server whose key is optional is used without it then, and nobody knows with which key that is.
#[test]
fn a_key_that_cant_be_read_leaves_no_mark_and_an_unknown_one_is_never_the_same() {
    let settings = ProviderSettings { litellm_url: Some("https://proxy.example".into()), ..Default::default() };
    let made = made(&KeyMarks::default(), "litellm", &settings, &Locked).unwrap();
    assert!(made.key.is_none());
    for (then, now) in [(None, None), (None, Some(KeyMark::NONE)), (Some(KeyMark::NONE), None), (None, Some(KeyMark::numbered(1)))] {
        assert_eq!(Whose::of(then, now), Whose::Unknown);
    }
}

#[test]
fn a_mark_says_nothing_of_the_key_and_nothing_to_another_installation() {
    let (here, there) = (Here::default(), Here::default());
    here.save("fal", FIRST);
    there.save("fal", FIRST);
    let (mark, other) = (here.mark("fal").unwrap(), there.mark("fal").unwrap());
    assert!(mark != other, "each installation has a secret of its own");
    let KeyMark(bits) = mark;
    // Not a hash that whoever has the marks could try guesses on.
    for key in [FIRST.to_owned(), format!("fal{FIRST}"), format!("fal:{FIRST}")] {
        let plain = blake3::hash(key.as_bytes());
        assert_ne!(Some(bits.to_le_bytes().as_slice()), plain.as_bytes().get(..8));
    }
    for printed in [format!("{mark:?}"), format!("{:?}", Some(mark)), format!("{:?}", Whose::of(Some(mark), Some(other)))] {
        assert!(!printed.contains(&bits.to_string()) && !printed.contains(FIRST), "{printed}");
    }
    assert_eq!(serde_json::from_str::<KeyMark>(&serde_json::to_string(&mark).unwrap()).unwrap(), mark, "as it is saved");
}

#[test]
fn the_secret_is_kept_beside_the_journal_and_marks_hold_at_the_next_start() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().join("recovery");
    let start = || {
        let here = Here::default();
        here.save("fal", FIRST);
        here.marks.keep_in(&dir).unwrap();
        here.mark("fal").unwrap()
    };
    let first = start();
    assert_eq!(start(), first);
    let file = dir.join(SECRET_FILE);
    let secret = std::fs::read(&file).unwrap();
    assert_eq!(secret.len(), 32);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // One that was cut short is made anew: no old mark is taken for a key in use then.
    for damaged in [&b""[..], &secret[..31], &[&secret[..], b"x"].concat()] {
        std::fs::write(&file, damaged).unwrap();
        let again = start();
        assert!(again != first && start() == again, "{} bytes", damaged.len());
    }
}

/// Without a secret that outlives the program a mark would only look as if the key had changed.
#[test]
fn where_the_secret_cant_be_kept_there_are_no_marks_and_adapters_all_the_same() {
    let folder = tempfile::tempdir().unwrap();
    let in_the_way = folder.path().join("a file");
    std::fs::write(&in_the_way, "in the way").unwrap();
    let here = Here::default();
    here.save("fal", FIRST);
    let error = here.marks.keep_in(&in_the_way).unwrap_err();
    assert!(!error.message.contains("a file"), "no path: {}", error.message);
    assert!(here.made("fal").unwrap().key.is_none());
    // The folder itself where the file should be.
    std::fs::create_dir_all(folder.path().join("taken").join(SECRET_FILE)).unwrap();
    assert!(here.marks.keep_in(&folder.path().join("taken")).is_err() && here.mark("fal").is_none());
}
