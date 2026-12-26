//! What people call each provider. Adapter ids (`openai-images`, `comfyui`) are for settings,
//! commands and logs; a notice or a panel names the service.

/// The service `adapter` (a catalog provider id) reaches, or the id itself for one NodeCraft
/// doesn't ship, such as a plugin's.
pub fn provider_name(adapter: &str) -> &str {
    match adapter {
        "anthropic" => "Anthropic",
        "azure-openai" => "Azure OpenAI",
        "bedrock" => "Amazon Bedrock",
        "bfl" => "Black Forest Labs",
        "cohere" => "Cohere",
        "comfy-cloud" => "Comfy Cloud",
        "comfyui" => "ComfyUI",
        "deepgram" => "Deepgram",
        "deepseek" => "DeepSeek",
        "elevenlabs" => "ElevenLabs",
        "fal" => "fal",
        // `gemini` and `google-cloud` are what their keys are kept under.
        "gemini" | "gemini-images" | "gemini-llm" | "gemini-video" => "Gemini",
        "google-cloud" | "google-gemini-images" | "google-gemini-llm" | "google-tts" | "google-veo" => "Google Cloud",
        "groq" => "Groq",
        "higgsfield" => "Higgsfield",
        "huggingface" => "Hugging Face",
        "hyperbolic" => "Hyperbolic",
        "kling" => "Kling",
        "litellm" | "litellm-images" => "LiteLLM",
        "lmstudio" => "LM Studio",
        "magnific" => "Magnific",
        "meshy" => "Meshy",
        "minimax" => "MiniMax",
        "mira" => "Mira",
        "mistral" => "Mistral",
        "moonshot" => "Moonshot AI",
        "ollama" => "Ollama",
        "openai" | "openai-audio" | "openai-images" => "OpenAI",
        "openrouter" => "OpenRouter",
        "perplexity" => "Perplexity",
        "replicate" => "Replicate",
        "runway" => "Runway",
        "seedance" | "seedream" => "BytePlus ModelArk",
        "stability" => "Stability AI",
        "together" => "Together AI",
        "tripo" => "Tripo",
        "xai" => "xAI",
        "zai" => "Z.ai",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::provider_name;

    /// A provider added to the catalog gets a name here too, so no notice shows its id.
    #[test]
    fn every_catalog_provider_has_a_name() {
        let catalog = nodecraft_catalog::Catalog::builtin().unwrap();
        // fal writes its own name in lower case.
        let unnamed: Vec<&str> = catalog.models().map(|model| model.provider.as_str()).filter(|id| provider_name(id) == *id && *id != "fal").collect();
        assert!(unnamed.is_empty(), "{unnamed:?}");
        let accounts = catalog.models().filter_map(|model| crate::provider_setup::key_account(&model.provider));
        let unnamed: Vec<&str> = accounts.filter(|id| provider_name(id) == *id && *id != "fal").collect();
        assert!(unnamed.is_empty(), "the accounts of keys: {unnamed:?}");
        assert_eq!((provider_name("comfyui"), provider_name("plugin:studio")), ("ComfyUI", "plugin:studio"));
    }
}
