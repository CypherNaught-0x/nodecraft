//! What a person has to do before a provider can run their cards: where its key is made, how many
//! models that key opens, and whether it looks set up. Nothing here reads a key or asks a server:
//! it goes by the names of the accounts and the addresses in the settings.
use crate::custom_endpoints;
use crate::provider_setup::key_account;
use crate::settings::{KeySettings, ProviderSettings};
use nodecraft_catalog::Catalog;
use nodecraft_providers::{ErrorKind, ProviderError};

/// The provider's own page where a key for the keychain account `account` is made.
///
/// Each address stands in the provider's documentation (the page named beside it) and was opened on
/// 2026-12-24. An account without one (Mira, Azure OpenAI, whose keys are on the resource's own page,
/// and servers of one's own) has no link: a guess could lead somebody to type a password into the
/// wrong site.
pub fn key_page(account: &str) -> Option<&'static str> {
    Some(match account {
        // developers.openai.com/api/docs/quickstart
        "openai" => "https://platform.openai.com/api-keys",
        // platform.claude.com/docs/en/get-api-key
        "anthropic" => "https://platform.claude.com/keys/api-keys",
        // api-docs.deepseek.com
        "deepseek" => "https://platform.deepseek.com/api_keys",
        // docs.mistral.ai/getting-started/quickstarts/studio/activate-and-generate-api-key
        "mistral" => "https://console.mistral.ai/api-keys",
        // console.groq.com/docs/quickstart
        "groq" => "https://console.groq.com/keys",
        // docs.x.ai/docs/tutorial
        "xai" => "https://console.x.ai/team/default/api-keys",
        // docs.together.ai/docs/quickstart
        "together" => "https://api.together.ai/settings/projects/~current/api-keys",
        // platform.kimi.ai/docs/guide/start-using-kimi-api
        "moonshot" => "https://platform.kimi.ai/console/api-keys",
        // docs.z.ai/guides/overview/quick-start
        "zai" => "https://z.ai/manage-apikey/apikey-list",
        // platform.minimax.io/docs/guides/quickstart-preparation
        "minimax" => "https://platform.minimax.io/user-center/basic-information/interface-key",
        // docs.perplexity.ai/getting-started/quickstart
        "perplexity" => "https://console.perplexity.ai/project/keys",
        // hyperbolic.ai/docs/inference/quickstart
        "hyperbolic" => "https://app.hyperbolic.ai/settings/api-keys",
        // docs.cohere.com/docs/rate-limits
        "cohere" => "https://dashboard.cohere.com/api-keys",
        // openrouter.ai/docs/api-reference/authentication
        "openrouter" => "https://openrouter.ai/keys",
        // docs.aws.amazon.com/bedrock/latest/userguide/api-keys-generate.html
        "bedrock" => "https://console.aws.amazon.com/bedrock",
        // fal.ai/docs/documentation/setting-up/authentication
        "fal" => "https://fal.ai/dashboard/keys",
        // docs.magnific.com/quickstart
        "magnific" => "https://www.magnific.com/user/organization/api-keys",
        // docs.stability.ai/getting-started
        "stability" => "https://platform.stability.ai/dashboard/api-keys",
        // replicate.com/docs/topics/security/api-tokens
        "replicate" => "https://replicate.com/account/api-tokens",
        // docs.dev.runwayml.com/guides/setup
        "runway" => "https://dev.runway.com/",
        // ai.byteplus.com/ark/region:ap-southeast-1/docs/quick-start
        "seedream" => "https://ai.byteplus.com/ark/region:ap-southeast-1/apikey",
        // developers.tripo3d.ai/en/docs/quick-start
        "tripo" => "https://developers.tripo3d.ai/en/keys",
        // docs.meshy.ai/en/api/quick-start
        "meshy" => "https://www.meshy.ai/developers/keys",
        // docs.higgsfield.ai
        "higgsfield" => "https://console.higgsfield.ai",
        // kling.ai/document-api/guides/get-started/quick-start, step 3 (only a browser shows its text)
        "kling" => "https://kling.ai/dev/api-key",
        // elevenlabs.io/docs/eleven-api/quickstart
        "elevenlabs" => "https://elevenlabs.io/app/api/api-keys",
        // developers.deepgram.com/docs/create-additional-api-keys
        "deepgram" => "https://console.deepgram.com",
        // docs.bfl.ai/quick_start/get_started
        "bfl" => "https://dashboard.bfl.ai/get-started",
        // aistudio.google.com/docs/api-key
        "gemini" => "https://aistudio.google.com/api-keys",
        // docs.cloud.google.com/iam/docs/keys-create-delete
        "google-cloud" => "https://console.cloud.google.com/iam-admin/serviceaccounts",
        // huggingface.co/docs/hub/security-tokens
        "huggingface" => "https://huggingface.co/settings/tokens",
        // docs.comfy.org/development/api-development/getting-an-api-key
        "comfy-cloud" => "https://platform.comfy.org/login",
        _ => return None,
    })
}

/// How many models of `catalog` a card can run with the key kept under `account`.
pub fn models_opened(catalog: &Catalog, account: &str) -> usize {
    catalog.card_models().filter(|model| key_account(&model.provider) == Some(account)).count()
}

/// Whether `adapter` (a catalog provider id) looks set up: the key it needs is on the list of
/// accounts, or its server's address in the settings. What the key opens, and whether the server
/// runs, only a run tells.
pub fn looks_ready(adapter: &str, keys: &KeySettings, settings: &ProviderSettings) -> bool {
    needs(adapter, keys, settings).is_none()
}

/// What is missing before a provider can be used, for a mark beside its models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    Key,
    Server,
    /// Something else in the settings: a region, a resource, or an address that conflicts.
    Setup,
}

/// What `adapter` still needs, as far as the list of accounts and the settings tell; see
/// [`looks_ready`].
pub fn needs(adapter: &str, keys: &KeySettings, settings: &ProviderSettings) -> Option<Needs> {
    let given = |text: &Option<String>| text.as_deref().is_some_and(|text| !text.trim().is_empty());
    let has = |name: &str| keys.accounts().iter().any(|account| account.as_str() == name);
    let unless = |ready: bool, needs: Needs| (!ready).then_some(needs);
    match adapter {
        // Comfy Cloud runs workflows, not the catalog's models.
        "comfyui" => unless(settings.default_comfy().is_some_and(|server| !server.is_cloud()), Needs::Server),
        // Its main key is optional, and a named one is as good: a card runs on whichever offers its model.
        "litellm" | "litellm-images" => unless(crate::model_catalogs::is_set_up(settings), Needs::Server),
        "azure-openai" => unless(given(&settings.azure_openai_url), Needs::Setup).or_else(|| unless(has("azure-openai"), Needs::Key)),
        "bedrock" => {
            let key = has("bedrock") || has("bedrock:aws-access-key-id") && has("bedrock:aws-secret-access-key");
            unless(given(&settings.bedrock_region), Needs::Setup).or_else(|| unless(key, Needs::Key))
        }
        _ => match key_account(adapter) {
            None => Some(Needs::Setup),
            // A key given for another server isn't one for the provider's own API.
            Some(account) => {
                unless(has(account), Needs::Key).or_else(|| unless(custom_endpoints::shared_key_conflict(settings, adapter).is_none(), Needs::Setup))
            }
        },
    }
}

/// Where ComfyUI listens on the computer it runs on, unless it was started with another port.
pub const LOCAL_COMFY: &str = "http://127.0.0.1:8188";

/// Why the nodes of the ComfyUI server at `url` couldn't be read, with what to do: it isn't running,
/// something else answers there, or it is at another port. Without a `url` it isn't a server of one's own.
pub fn comfy_unread(url: Option<&str>, error: &ProviderError) -> String {
    let unread = || format!("ComfyUI's node list couldn't be read: {}", error.message);
    let Some(url) = url else { return unread() };
    // docs.comfy.org/interface/settings/server-config: the desktop app starts at 8000.
    const PORT: &str = "ComfyUI uses port 8188 and its desktop app 8000, unless another was set";
    match error.kind {
        ErrorKind::Network if cfg!(target_arch = "wasm32") => {
            format!("this page gets no answer from {url}. Start ComfyUI and allow this page's origin in its CORS settings, or change the address: {PORT}.")
        }
        ErrorKind::Network => format!("nothing answers at {url}. Start ComfyUI, then check again, or change the address: {PORT}."),
        ErrorKind::Timeout => format!("{url} didn't answer in time. ComfyUI may still be starting: wait a little, then check again."),
        // Another program's page, or its "not found".
        ErrorKind::NotFound | ErrorKind::Malformed => format!("what answers at {url} isn't ComfyUI. Change the address: {PORT}."),
        _ => unread(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::Account;
    use crate::settings::ComfyServer;
    use std::collections::BTreeSet;

    fn accounts() -> BTreeSet<&'static str> {
        Catalog::builtin().unwrap().models().filter_map(|model| key_account(&model.provider)).collect()
    }

    #[test]
    fn a_key_page_is_an_address_of_the_provider_and_nothing_else() {
        for account in accounts().into_iter().chain(["openrouter", "comfy-cloud"]) {
            let Some(page) = key_page(account) else {
                assert!(["mira", "azure-openai", "litellm"].contains(&account), "{account}: look its key page up, or name it here");
                continue;
            };
            let rest = page.strip_prefix("https://").unwrap_or_else(|| panic!("{account}: {page}"));
            let host = rest.split('/').next().unwrap();
            assert!(host.contains('.') && !host.contains(['@', ':']) && !page.contains(['?', '#', ' ']), "{page}");
        }
        for other in ["", "nobody", "litellm", "comfyui", "https://example.com"] {
            assert_eq!(key_page(other), None);
        }
    }

    #[test]
    fn a_comfyui_that_isnt_there_is_told_from_something_else_that_answers() {
        let said = |kind, message: &str| comfy_unread(Some(LOCAL_COMFY), &ProviderError::new(kind, message));
        let off = said(ErrorKind::Network, "can't reach 127.0.0.1");
        assert!(off.starts_with("nothing answers at http://127.0.0.1:8188. Start ComfyUI") && off.contains("8000"), "{off}");
        for other in [said(ErrorKind::NotFound, "HTTP 404: <html>"), said(ErrorKind::Malformed, "expected value at line 1")] {
            assert!(other.starts_with("what answers at http://127.0.0.1:8188 isn't ComfyUI.") && !other.contains("html"), "{other}");
        }
        assert!(said(ErrorKind::Timeout, "").contains("still be starting"));
        assert_eq!(said(ErrorKind::Server, "HTTP 503: busy"), "ComfyUI's node list couldn't be read: HTTP 503: busy");
        let cloud = comfy_unread(None, &ProviderError::new(ErrorKind::Network, "can't reach the host"));
        assert_eq!(cloud, "ComfyUI's node list couldn't be read: can't reach the host");
    }

    #[test]
    fn a_key_says_how_many_models_it_opens() {
        let catalog = Catalog::builtin().unwrap();
        for account in accounts() {
            assert!(models_opened(&catalog, account) > 0, "{account}");
        }
        assert_eq!(models_opened(&catalog, "nobody"), 0);
        let runway = catalog.card_models().filter(|model| model.provider == "runway").count();
        assert_eq!(models_opened(&catalog, "runway"), runway);
        // One key for two adapters.
        let ark = catalog.card_models().filter(|model| ["seedream", "seedance"].contains(&model.provider.as_str())).count();
        assert_eq!(models_opened(&catalog, "seedream"), ark);
    }

    #[test]
    fn a_provider_looks_ready_by_its_account_or_its_address() {
        let (mut keys, mut settings) = (KeySettings::default(), ProviderSettings::default());
        let ready = |adapter: &str, keys: &KeySettings, settings: &ProviderSettings| looks_ready(adapter, keys, settings);
        for adapter in ["runway", "comfyui", "litellm", "azure-openai", "bedrock", "seedance", "nobody"] {
            assert!(!ready(adapter, &keys, &settings), "{adapter}");
        }
        for account in ["runway", "seedream", "bedrock:aws-access-key-id", "azure-openai"] {
            keys.remember(&Account::new(account).unwrap());
        }
        assert!(ready("runway", &keys, &settings) && ready("seedance", &keys, &settings));
        settings.bedrock_region = Some("us-east-1".into());
        assert!(!ready("bedrock", &keys, &settings) && !ready("azure-openai", &keys, &settings), "half of what they need");
        keys.remember(&Account::new("bedrock:aws-secret-access-key").unwrap());
        settings.azure_openai_url = Some("https://studio.openai.azure.com".into());
        settings.litellm_url = Some("http://127.0.0.1:4000".into());
        settings.comfyui.push(ComfyServer::new("Local", "http://127.0.0.1:8188"));
        for adapter in ["bedrock", "azure-openai", "litellm", "comfyui"] {
            assert!(ready(adapter, &keys, &settings), "{adapter}");
        }
        assert!(!ready("nobody", &keys, &settings));
    }

    /// #1282: a server of its own is enough; a named key with none, where there is no main one, isn't.
    #[test]
    fn a_named_litellm_key_is_as_good_as_the_main_server() {
        let named = |url: Option<&str>| ProviderSettings {
            keys: vec![crate::named_keys::NamedKey { provider: "litellm".into(), name: "studio".into(), url: url.map(Into::into) }],
            ..Default::default()
        };
        for adapter in ["litellm", "litellm-images"] {
            assert!(looks_ready(adapter, &KeySettings::default(), &named(Some("https://studio.example"))), "{adapter}");
            assert_eq!(needs(adapter, &KeySettings::default(), &named(None)), Some(Needs::Server), "{adapter}");
        }
    }

    #[test]
    fn what_a_provider_needs_is_named() {
        let (mut keys, mut settings) = (KeySettings::default(), ProviderSettings::default());
        for (adapter, wants) in
            [("runway", Needs::Key), ("comfyui", Needs::Server), ("litellm", Needs::Server), ("bedrock", Needs::Setup), ("nobody", Needs::Setup)]
        {
            assert_eq!(needs(adapter, &keys, &settings), Some(wants), "{adapter}");
        }
        settings.bedrock_region = Some("us-east-1".into());
        assert_eq!(needs("bedrock", &keys, &settings), Some(Needs::Key));
        keys.remember(&Account::new("bedrock").unwrap());
        assert_eq!(needs("bedrock", &keys, &settings), None);
        settings.comfyui.push(ComfyServer::cloud("Cloud"));
        assert_eq!(needs("comfyui", &keys, &settings), Some(Needs::Server), "Comfy Cloud doesn't run the catalog's models");
    }
}
