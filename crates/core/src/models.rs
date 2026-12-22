//! Which models a provider has. Asked for with the user's key, and kept for a
//! day (~/.cache/loriner/models).

use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    paths,
    providers::{Provider, Wire},
    wire,
};

const FRESH: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// Tokens the model can hold.
    #[serde(default)]
    pub window: Option<u64>,
    /// Tokens it can write in one answer.
    #[serde(default)]
    pub output: Option<u64>,
    #[serde(default)]
    pub price: Option<Price>,
    #[serde(default)]
    pub images: bool,
    /// When it is spoken to in another way than the provider's other models.
    #[serde(default)]
    pub wire: Option<(Wire, String)>,
}

/// Dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cached: f64,
}

impl Price {
    pub fn of(&self, u: &crate::event::Usage) -> f64 {
        let fresh = u.input.saturating_sub(u.cached + u.written) as f64;
        // Anthropic takes a quarter more for what is put in the cache.
        (fresh * self.input + u.written as f64 * self.input * 1.25 + u.cached as f64 * self.cached
            + u.output as f64 * self.output)
            / 1e6
    }
}

fn cache_file(p: &Provider) -> PathBuf {
    paths::cache().join("models").join(format!("{}.json", p.id))
}

/// What was fetched last, and whether it is still fresh.
pub fn cached(p: &Provider) -> Option<(Vec<Model>, bool)> {
    let path = cache_file(p);
    let age = fs::metadata(&path).ok()?.modified().ok().and_then(|t| SystemTime::now().duration_since(t).ok());
    let models = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    Some((models, age.is_some_and(|a| a < FRESH)))
}

/// Whether the list was waited for in vain not long ago.
pub fn is_slow(p: &Provider) -> bool {
    let time = fs::metadata(cache_file(p).with_extension("slow")).and_then(|m| m.modified()).ok();
    time.and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|a| a < FRESH)
}

pub fn mark_slow(p: &Provider) {
    let _ = crate::paths::write_private(&cache_file(p).with_extension("slow"), b"");
}

pub fn forget(p: &Provider) {
    let _ = fs::remove_file(cache_file(p));
    let _ = fs::remove_file(cache_file(p).with_extension("slow"));
}

pub async fn fetch(p: &Provider, key: Option<&str>) -> Result<Vec<Model>, String> {
    p.check()?;
    let url = match p.wire {
        Wire::Gemini | Wire::Anthropic => format!("{}/models?{}=1000", p.base,
            if p.wire == Wire::Gemini { "pageSize" } else { "limit" }),
        _ => format!("{}/models", p.base),
    };
    let request = wire::signed(wire::client(p).get(&url), p.wire, &p.base, key).timeout(Duration::from_secs(30));
    let reply = request.send().await.map_err(|e| wire::explain(&e))?;
    let status = reply.status();
    let body = reply.bytes().await.map_err(|e| wire::explain(&e))?;
    if !status.is_success() {
        return Err(wire::refusal(status.as_u16(), &body));
    }
    let json: Value = serde_json::from_slice(&body).map_err(|_| "the list of models could not be read".to_string())?;
    let models = parse(&p.id, &json);
    if models.is_empty() {
        return Err("the list of models is empty".into());
    }
    if let Ok(text) = serde_json::to_vec(&models) {
        let _ = paths::write_private(&cache_file(p), &text);
    }
    Ok(models)
}

/// A number written as a number or as text.
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|n| *n >= 0.0)
}

fn first<'a>(v: &'a Value, paths: &[&str]) -> Option<&'a Value> {
    paths.iter().filter_map(|p| v.pointer(p)).find(|v| !v.is_null())
}

fn count(v: &Value, paths: &[&str]) -> Option<u64> {
    first(v, paths).and_then(number).filter(|n| *n > 0.0).map(|n| n as u64)
}

/// The lists have the same outline, and as many ways to write the rest as
/// there are providers.
pub fn parse(provider: &str, json: &Value) -> Vec<Model> {
    let list = json
        .get("data")
        .or_else(|| json.get("models"))
        .unwrap_or(json)
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut models: Vec<Model> = list.iter().filter_map(|m| one(provider, m)).collect();
    let mut seen = std::collections::HashSet::new();
    models.retain(|m| seen.insert(m.id.clone()));
    models
}

fn one(provider: &str, m: &Value) -> Option<Model> {
    let id = first(m, &["/id", "/name", "/model"])?.as_str()?;
    let id = id.strip_prefix("models/").unwrap_or(id);
    if !talks(id, m) {
        return None;
    }
    let name = first(m, &["/display_name", "/displayName", "/name"])
        .and_then(Value::as_str)
        .map(|n| n.strip_prefix("models/").unwrap_or(n))
        .unwrap_or(id);
    let hint = hints().get(format!("{}/{id}", hint_name(provider)).as_str());
    let window = count(m, &[
        "/context_length", "/context_window", "/max_context_length", "/max_input_tokens", "/inputTokenLimit",
        "/limit/context", "/metadata/context_length", "/max_model_len", "/meta/n_ctx",
        "/input_modalities/0/supported_inputs/max_context_length/value", "/providers/0/context_length",
    ])
    .or(hint.map(|h| h.window));
    let output = count(m, &[
        "/max_completion_tokens", "/top_provider/max_completion_tokens", "/limit/output", "/outputTokenLimit",
        "/metadata/max_tokens", "/providers/0/max_completion_tokens",
    ])
    // Anthropic's and Vercel's is what the model writes; elsewhere it may be the window.
    .or_else(|| matches!(provider, "anthropic" | "vercel").then(|| count(m, &["/max_tokens"])).flatten())
    .or(hint.map(|h| h.output))
    .filter(|o| *o > 0);
    let images = ["/architecture/input_modalities", "/modalities/input", "/input_modalities"]
        .iter()
        .filter_map(|p| m.pointer(p)?.as_array())
        .flatten()
        .any(|v| v.as_str().or_else(|| v["type"].as_str()).is_some_and(|s| s.starts_with("image")))
        || m.pointer("/capabilities/vision").and_then(Value::as_bool) == Some(true)
        || m.pointer("/capabilities/image_input/supported").and_then(Value::as_bool) == Some(true)
        || provider == "google"
        || hint.is_some_and(|h| h.images);
    Some(Model {
        id: id.into(),
        name: name.into(),
        window,
        output,
        price: price(m).or(hint.and_then(|h| h.price)),
        images,
        wire: other_wire(m),
    })
}

/// False for models that make pictures, speech or numbers.
fn talks(id: &str, m: &Value) -> bool {
    if let Some(methods) = m.get("supportedGenerationMethods").and_then(Value::as_array)
        && !methods.iter().any(|x| x == "generateContent")
    {
        return false;
    }
    if let Some(t) = m.get("type").and_then(Value::as_str)
        && !matches!(t, "chat" | "language" | "model" | "text" | "llm" | "code")
    {
        return false;
    }
    if let Some(out) = first(m, &["/architecture/output_modalities", "/modalities/output"]).and_then(Value::as_array)
        && !out.iter().any(|v| v == "text")
    {
        return false;
    }
    if m.pointer("/capabilities/completion_chat").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    const OTHER: [&str; 24] = [
        "embed", "whisper", "tts", "-image", "image-", "dall-e", "moderation", "rerank", "transcribe", "realtime",
        "audio", "imagen", "veo-", "sora", "-live", "bge-", "stable-diffusion", "flux", "lyria", "speech", "davinci",
        "babbage", "voxtral", "aqa",
    ];
    let low = id.to_lowercase();
    !OTHER.iter().any(|w| low.contains(w))
}

fn price(m: &Value) -> Option<Price> {
    // Per token: OpenRouter, OpenScale, Vercel and more.
    let each = |p: &[&str]| first(m, p).and_then(number).map(|n| n * 1e6);
    let kind = |list: &str, kind: &str| {
        m.pointer(list)?.as_array()?.iter().find(|p| p["type"] == kind).and_then(|p| number(&p["cost_usd"])).map(|n| n * 1e6)
    };
    // Per million tokens: OpenCode and DeepInfra.
    let million = |p: &[&str]| first(m, p).and_then(number);
    let input = each(&["/pricing/prompt", "/pricing/input"])
        .or_else(|| kind("/input_modalities/0/pricing", "prompt"))
        .or_else(|| million(&["/cost/text/input/price", "/metadata/pricing/input_tokens"]))?;
    let output = each(&["/pricing/completion", "/pricing/output"])
        .or_else(|| kind("/output_modalities/0/pricing", "completion"))
        .or_else(|| million(&["/cost/text/output/price", "/metadata/pricing/output_tokens"]))?;
    // A price for each token that is more than a tenth of a dollar is one for
    // a million (Together and a few more use the same names for that).
    let scale = if input > 1e5 || output > 1e5 { 1e-6 } else { 1.0 };
    let cached = each(&["/pricing/input_cache_read", "/pricing/cached_input"])
        .or_else(|| kind("/input_modalities/0/pricing", "cached_prompt"))
        .map(|c| c * scale)
        .or_else(|| million(&["/cost/text/input/cache/read", "/metadata/pricing/cache_read_tokens"]))
        .unwrap_or(input * scale);
    Some(Price { input: input * scale, output: output * scale, cached })
}

/// OpenCode has Claude, GPT and Gemini behind the makers' own protocols.
fn other_wire(m: &Value) -> Option<(Wire, String)> {
    let api = m.get("api")?.as_object()?;
    let base = |k: &str| Some(api.get(k)?.get("base_url")?.as_str()?.trim_end_matches('/').to_string());
    if api.contains_key("chat-completions") {
        return None;
    }
    base("messages")
        .map(|b| (Wire::Anthropic, b))
        .or_else(|| base("responses").map(|b| (Wire::Responses, b)))
        .or_else(|| base("generate-content").map(|b| (Wire::Gemini, b)))
}

// --- what the lists leave out ---------------------------------------------------------

struct Hint {
    window: u64,
    output: u64,
    price: Option<Price>,
    images: bool,
}

fn hint_name(provider: &str) -> &str {
    match provider {
        "moonshot" => "moonshotai",
        "zai-coding" => "zai",
        "qwen" => "alibaba",
        p => p,
    }
}

fn hints() -> &'static HashMap<&'static str, Hint> {
    static HINTS: OnceLock<HashMap<&str, Hint>> = OnceLock::new();
    HINTS.get_or_init(|| {
        include_str!("../data/models.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let [name, window, output, input, out, cached, images] = f[..] else { return None };
                let price = input.parse().ok().zip(out.parse().ok()).map(|(input, output)| Price {
                    input,
                    output,
                    cached: cached.parse().unwrap_or(input),
                });
                Some((name, Hint { window: window.parse().ok()?, output: output.parse().ok()?, price, images: images == "i" }))
            })
            .collect()
    })
}

/// What is known of a model that no list was fetched for.
pub fn guess(provider: &str, id: &str) -> Model {
    one(provider, &serde_json::json!({ "id": id })).unwrap_or(Model { id: id.into(), name: id.into(), ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openai_leaves_out_everything() {
        let models = parse("openai", &json!({"data": [
            {"id": "gpt-6.3-astra", "object": "model"}, {"id": "text-embedding-3-small"}, {"id": "gpt-image-2"}]}));
        assert_eq!(models.len(), 1);
        assert!(models[0].window.is_some() && models[0].price.is_some());
    }

    #[test]
    fn openrouter() {
        let m = &parse("openrouter", &json!({"data": [{
            "id": "x/y", "name": "X: Y", "context_length": 1050000,
            "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]},
            "pricing": {"prompt": "0.000004", "completion": "0.00002", "input_cache_read": "0.0000002"},
            "top_provider": {"max_completion_tokens": 128000}}]}))[0];
        assert_eq!((m.name.as_str(), m.window, m.output, m.images), ("X: Y", Some(1050000), Some(128000), true));
        let p = m.price.unwrap();
        assert!((p.input - 4.0).abs() < 1e-9 && (p.output - 20.0).abs() < 1e-9 && (p.cached - 0.2).abs() < 1e-9);
    }

    #[test]
    fn openscale() {
        let m = &parse("openscale", &json!({"data": [{
            "id": "deepseek/deepseek-v4.1-flash", "name": "DeepSeek: DeepSeek V4.1 Flash",
            "input_modalities": [{"type": "text", "supported_inputs": {"max_context_length": {"value": 1048568}},
                "pricing": [{"type": "prompt", "cost_usd": "0.00000006"}, {"type": "cached_prompt", "cost_usd": "0.000000003"}]}],
            "output_modalities": [{"type": "text", "pricing": [{"type": "completion", "cost_usd": "0.00000024"}]}]}]}))[0];
        assert_eq!(m.window, Some(1048568));
        let p = m.price.unwrap();
        assert!((p.input - 0.06).abs() < 1e-9 && (p.output - 0.24).abs() < 1e-9 && (p.cached - 0.003).abs() < 1e-9);
    }

    #[test]
    fn opencode_has_several_protocols() {
        let list = parse("opencode", &json!({"data": [
            {"id": "claude-opus-5-6", "type": "chat", "limit": {"context": 1000000, "output": 128000},
             "cost": {"text": {"input": {"price": 4, "cache": {"read": 0.2}}, "output": {"price": 20}}},
             "api": {"messages": {"base_url": "https://opencode.ai/inference/anthropic/v1"}}},
            {"id": "glm-5.3", "type": "chat", "api": {"chat-completions": {"base_url": "https://x"}}},
            {"id": "veo-3.1", "type": "video"}]}));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].wire, Some((Wire::Anthropic, "https://opencode.ai/inference/anthropic/v1".into())));
        assert_eq!(list[0].price.unwrap().input, 4.0);
        assert_eq!(list[1].wire, None);
    }

    #[test]
    fn google_and_anthropic() {
        let g = parse("google", &json!({"models": [
            {"name": "models/gemini-4-neon", "displayName": "Gemini 4 Neon", "inputTokenLimit": 1048576,
             "outputTokenLimit": 65536, "supportedGenerationMethods": ["generateContent"]},
            {"name": "models/embedding-001", "supportedGenerationMethods": ["embedContent"]}]}));
        assert_eq!((g.len(), g[0].id.as_str(), g[0].window), (1, "gemini-4-neon", Some(1048576)));
        let a = parse("anthropic", &json!({"data": [{"id": "claude-opus-5-6", "type": "model",
            "display_name": "Claude Opus 5.6", "max_input_tokens": 1000000, "max_tokens": 128000}]}));
        assert_eq!((a[0].name.as_str(), a[0].output), ("Claude Opus 5.6", Some(128000)));
    }

    #[test]
    fn the_cost_of_an_answer() {
        let p = Price { input: 4.0, output: 20.0, cached: 0.2 };
        let u = crate::event::Usage { input: 1_000_000, cached: 500_000, written: 0, output: 100_000 };
        assert!((p.of(&u) - (2.0 + 0.1 + 2.0)).abs() < 1e-9);
    }
}
