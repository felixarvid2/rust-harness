//! The services that sell models, or run them on this computer.

use serde::{Deserialize, Serialize};

/// The language an address speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Wire {
    /// OpenAI's chat completions, which nearly everyone copies.
    #[default]
    Chat,
    /// OpenAI's own newer one.
    Responses,
    /// Anthropic's messages.
    Anthropic,
    /// Google's generateContent.
    Gemini,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub wire: Wire,
    pub base: String,
    /// Environment variables that may hold the key.
    pub env: Vec<String>,
    /// Where a key is made.
    pub key_page: Option<String>,
    /// On this computer or this network: works without a key.
    pub local: bool,
    /// Added by the user.
    pub custom: bool,
}

struct Known(&'static str, &'static str, Wire, &'static str, &'static [&'static str], &'static str);

use Wire::{Anthropic, Chat, Gemini, Responses};

/// Checked 2026-12-22: every address answered.
const KNOWN: &[Known] = &[
    Known("deepseek", "DeepSeek", Chat, "https://api.deepseek.com", &["DEEPSEEK_API_KEY"], "https://platform.deepseek.com/api_keys"),
    Known("opencode", "OpenCode Zen", Chat, "https://opencode.ai/inference/openai/v1", &["OPENCODE_API_KEY"], "https://opencode.ai/auth"),
    Known("opencode-go", "OpenCode Go", Chat, "https://opencode.ai/inference/go/openai/v1", &["OPENCODE_API_KEY"], "https://opencode.ai/auth"),
    Known("openscale", "OpenScale", Chat, "https://api.openscale.so/v1", &["OPENSCALE_API_KEY"], "https://openscale.so"),
    Known("openrouter", "OpenRouter", Chat, "https://openrouter.ai/api/v1", &["OPENROUTER_API_KEY"], "https://openrouter.ai/keys"),
    Known("anthropic", "Anthropic (API)", Anthropic, "https://api.anthropic.com/v1", &["ANTHROPIC_API_KEY"], "https://platform.claude.com/settings/keys"),
    Known("openai", "OpenAI (API)", Responses, "https://api.openai.com/v1", &["OPENAI_API_KEY"], "https://platform.openai.com/api-keys"),
    Known("google", "Google Gemini (API)", Gemini, "https://generativelanguage.googleapis.com/v1beta", &["GEMINI_API_KEY", "GOOGLE_API_KEY"], "https://aistudio.google.com/apikey"),
    Known("xai", "xAI Grok", Chat, "https://api.x.ai/v1", &["XAI_API_KEY"], "https://console.x.ai"),
    Known("mistral", "Mistral", Chat, "https://api.mistral.ai/v1", &["MISTRAL_API_KEY"], "https://console.mistral.ai/api-keys"),
    Known("moonshot", "Moonshot Kimi", Chat, "https://api.moonshot.ai/v1", &["MOONSHOT_API_KEY"], "https://platform.kimi.ai/console/api-keys"),
    Known("zai", "Z.ai GLM", Chat, "https://api.z.ai/api/paas/v4", &["ZAI_API_KEY", "ZHIPU_API_KEY"], "https://z.ai/manage-apikey/apikey-list"),
    Known("zai-coding", "Z.ai Coding Plan", Chat, "https://api.z.ai/api/coding/paas/v4", &["ZAI_CODING_API_KEY"], "https://z.ai/manage-apikey/apikey-list"),
    Known("qwen", "Alibaba Qwen", Chat, "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", &["DASHSCOPE_API_KEY"], "https://modelstudio.console.alibabacloud.com"),
    Known("minimax", "MiniMax", Anthropic, "https://api.minimax.io/anthropic/v1", &["MINIMAX_API_KEY"], "https://platform.minimax.io"),
    Known("groq", "Groq", Chat, "https://api.groq.com/openai/v1", &["GROQ_API_KEY"], "https://console.groq.com/keys"),
    Known("cerebras", "Cerebras", Chat, "https://api.cerebras.ai/v1", &["CEREBRAS_API_KEY"], "https://cloud.cerebras.ai"),
    Known("together", "Together AI", Chat, "https://api.together.xyz/v1", &["TOGETHER_API_KEY"], "https://api.together.ai/settings/api-keys"),
    Known("fireworks", "Fireworks", Chat, "https://api.fireworks.ai/inference/v1", &["FIREWORKS_API_KEY"], "https://app.fireworks.ai/settings/users/api-keys"),
    Known("deepinfra", "DeepInfra", Chat, "https://api.deepinfra.com/v1/openai", &["DEEPINFRA_API_KEY"], "https://deepinfra.com/dash/api_keys"),
    Known("huggingface", "Hugging Face", Chat, "https://router.huggingface.co/v1", &["HF_TOKEN"], "https://huggingface.co/settings/tokens"),
    Known("nvidia", "NVIDIA NIM", Chat, "https://integrate.api.nvidia.com/v1", &["NVIDIA_API_KEY"], "https://build.nvidia.com/settings/api-keys"),
    Known("vercel", "Vercel AI Gateway", Chat, "https://ai-gateway.vercel.sh/v1", &["AI_GATEWAY_API_KEY"], "https://vercel.com/ai-gateway"),
    Known("siliconflow", "SiliconFlow", Chat, "https://api.siliconflow.com/v1", &["SILICONFLOW_API_KEY"], "https://cloud.siliconflow.com/account/ak"),
    Known("novita", "Novita AI", Chat, "https://api.novita.ai/openai", &["NOVITA_API_KEY"], "https://novita.ai/settings/key-management"),
    Known("nebius", "Nebius", Chat, "https://api.tokenfactory.nebius.com/v1", &["NEBIUS_API_KEY"], "https://tokenfactory.nebius.com"),
    Known("chutes", "Chutes", Chat, "https://llm.chutes.ai/v1", &["CHUTES_API_KEY"], "https://chutes.ai"),
    Known("requesty", "Requesty", Chat, "https://router.requesty.ai/v1", &["REQUESTY_API_KEY"], "https://app.requesty.ai/api-keys"),
    Known("cohere", "Cohere", Chat, "https://api.cohere.ai/compatibility/v1", &["COHERE_API_KEY"], "https://dashboard.cohere.com/api-keys"),
    Known("ollama-cloud", "Ollama Cloud", Chat, "https://ollama.com/v1", &["OLLAMA_API_KEY"], "https://ollama.com/settings/keys"),
    Known("ollama", "Ollama", Chat, "http://127.0.0.1:11434/v1", &[], ""),
    Known("lmstudio", "LM Studio", Chat, "http://127.0.0.1:1234/v1", &[], ""),
];

/// The local model of the LFS build (ai-llm.service).
pub const LOCAL: &str = "lfs-local";

pub fn known() -> Vec<Provider> {
    let own = |k: &Known| Provider {
        id: k.0.into(),
        name: k.1.into(),
        wire: k.2,
        base: k.3.into(),
        env: k.4.iter().map(|s| s.to_string()).collect(),
        key_page: (!k.5.is_empty()).then(|| k.5.into()),
        local: k.4.is_empty(),
        custom: false,
    };
    KNOWN.iter().map(own).collect()
}

/// llama-server on the port in [local] of /etc/ai/agent.toml.
pub fn local_model(port: u16) -> Provider {
    Provider {
        id: LOCAL.into(),
        name: "Lokal modell (ai-local)".into(),
        wire: Chat,
        base: format!("http://127.0.0.1:{port}/v1"),
        env: Vec::new(),
        key_page: None,
        local: true,
        custom: false,
    }
}

impl Provider {
    /// The key may only travel encrypted, except to this computer.
    pub fn check(&self) -> Result<(), String> {
        let url = reqwest::Url::parse(&self.base).map_err(|e| format!("{}: {e}", self.base))?;
        match (url.scheme(), url.host_str()) {
            ("https", Some(_)) => Ok(()),
            ("http", Some(host)) if self.local || is_near(host) => Ok(()),
            ("http", _) => Err(format!("{}: only https, except on your own network", self.base)),
            _ => Err(format!("{}: not a web address", self.base)),
        }
    }
}

/// This computer, or an address that only exists on a home or office network.
pub fn is_near(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => a.is_loopback() || a.is_private() || a.is_link_local(),
        Ok(std::net::IpAddr::V6(a)) => a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00,
        Err(_) => host == "localhost" || host.ends_with(".local") || host.ends_with(".localhost"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_ones_are_sound() {
        let all = known();
        let mut ids: Vec<_> = all.iter().map(|p| p.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        for p in &all {
            p.check().unwrap();
            assert!(!p.base.ends_with('/'), "{}", p.id);
            assert_eq!(p.local, p.key_page.is_none(), "{}", p.id);
        }
    }

    #[test]
    fn keys_are_never_sent_in_the_clear() {
        let mut p = local_model(8080);
        assert!(p.check().is_ok());
        p.local = false;
        assert!(p.check().is_ok());
        p.base = "http://192.168.1.4:8000/v1".into();
        assert!(p.check().is_ok());
        p.base = "http://api.example.com/v1".into();
        assert!(p.check().is_err());
        p.base = "file:///etc/passwd".into();
        assert!(p.check().is_err());
    }
}
