//! From "deepseek/deepseek-v4-pro" or a click to what the engine needs.

use std::time::Duration;

use crate::{
    accounts::{self, Account, Status},
    config::{Config, KeyFrom, Keys},
    engine::{self, Choice, Secret, Source},
    models::{self, Model},
    providers::{Provider, Wire},
    words::tr,
};

/// What our own loop needs for this choice. None for the other agents.
pub fn source(choice: &Choice, config: &Config, keys: &Keys) -> Result<Option<Source>, String> {
    if choice.is_agent() {
        return Ok(None);
    }
    let mut provider = config
        .provider(&choice.engine)
        .ok_or_else(|| format!("{}: {}", choice.engine, tr("leverantören finns inte", "there is no such provider")))?;
    let key = keys.get(&provider);
    if key.is_none() && keys.source(&provider) == KeyFrom::Missing {
        return Err(format!("{}: {}", provider.name, tr("ingen API-nyckel: lägg till en i Inställningar → API-nycklar", "no API key: add one in Settings → API keys")));
    }
    if choice.model.is_empty() {
        return Err(tr("ingen modell är vald", "no model is chosen").into());
    }
    let list = models::cached(&provider).map(|(l, _)| l).unwrap_or_default();
    let model = list.into_iter().find(|m| m.id == choice.model).unwrap_or_else(|| models::guess(&provider.id, &choice.model));
    if let Some((wire, base)) = &model.wire {
        // The key only follows to an address on the same site.
        if same_site(&provider.base, base) {
            provider.wire = *wire;
            provider.base.clone_from(base);
        }
    }
    Ok(Some(Source { provider, key: key.map(Secret), model }))
}

fn same_site(a: &str, b: &str) -> bool {
    let host = |u: &str| reqwest::Url::parse(u).ok().and_then(|u| Some((u.scheme().to_string(), u.host_str()?.to_string())));
    host(a).is_some() && host(a) == host(b)
}

/// The models of a provider: as fetched today, or fetched now.
pub async fn models_of(provider: &Provider, config: &Config, key: Option<String>, again: bool) -> Result<Vec<Model>, String> {
    if let (Some((list, true)), false) = (models::cached(provider), again) {
        return Ok(list);
    }
    let named = config.providers.get(&provider.id).map(|c| c.models.clone()).unwrap_or_default();
    match models::fetch(provider, key.as_deref()).await {
        Ok(mut list) => {
            for id in named {
                if !list.iter().any(|m| m.id == id) {
                    list.push(models::guess(&provider.id, &id));
                }
            }
            Ok(list)
        }
        Err(_) if !named.is_empty() => Ok(named.iter().map(|id| models::guess(&provider.id, id)).collect()),
        Err(e) => Err(e),
    }
}

/// So long is waited for a list of models that was never fetched before.
const PATIENCE: Duration = Duration::from_millis(1500);

/// See to it that the size and the price of the models are known, without
/// having the question wait: an old list is used while a new one is fetched.
pub async fn know(provider: &Provider, config: &Config, key: Option<String>) {
    let cached = models::cached(provider);
    if matches!(cached, Some((_, true))) {
        return;
    }
    let (p, c) = (provider.clone(), config.clone());
    let fetching = tokio::spawn(async move { models_of(&p, &c, key, false).await });
    // It goes on by itself, for the next time.
    if cached.is_none() && !models::is_slow(provider) && !matches!(tokio::time::timeout(PATIENCE, fetching).await, Ok(Ok(Ok(_)))) {
        models::mark_slow(provider);
    }
}

/// The models that an agent's account may use.
pub async fn models_of_agent(engine: &str) -> Result<Vec<Model>, String> {
    match engine {
        engine::CLAUDE => crate::claude::models().await,
        engine::CODEX => crate::codex::models().await,
        engine::GOOGLE => crate::acp::models(crate::acp::Who::Antigravity).await,
        _ => Ok(Vec::new()),
    }
}

/// Something to begin with: what was chosen last, or the first that works.
pub async fn first(config: &Config, keys: &Keys) -> Option<Choice> {
    if let Some(c) = &config.choice {
        return Some(c.clone());
    }
    for a in Account::ALL {
        if accounts::find(a).is_some() && matches!(accounts::status(a).await, Status::SignedIn(_)) {
            return Some(Choice::new(a.engine(), ""));
        }
    }
    for p in config.providers().iter().filter(|p| matches!(keys.source(p), KeyFrom::Saved | KeyFrom::Environment)) {
        if let Ok(list) = models_of(p, config, keys.get(p), false).await
            && let Some(m) = good(&list)
        {
            return Some(Choice::new(&p.id, &m.id));
        }
    }
    crate::system::present().then(|| Choice::new(engine::SYSTEM, ""))
}

/// The first choice out of a long list, until the user makes their own: a
/// strong model, since that is what the engine is made for.
pub fn good(list: &[Model]) -> Option<&Model> {
    const SMALL: &[&str] = &["flash", "mini", "nano", "lite", "haiku", "small", "air", "abliterated"];
    ["claude-opus", "gpt-6", "gpt-5", "claude-sonnet", "gemini", "kimi", "deepseek-v4", "glm-5", "qwen"]
        .iter()
        .find_map(|w| list.iter().find(|m| m.id.contains(w) && !SMALL.iter().any(|s| m.id.contains(s))))
        .or_else(|| list.iter().find(|m| m.id.contains("deepseek-v4")))
        .or(list.first())
}

/// "deepseek/deepseek-v4-pro", "openrouter/x/y", "claude" or "claude/opus".
pub fn parse(text: &str, config: &Config) -> Result<Choice, String> {
    let (first, model) = text.split_once('/').unwrap_or((text, ""));
    let first = if first == "google-antigravity" || first == "agy" { engine::GOOGLE } else { first };
    if engine::is_agent(first) || config.provider(first).is_some() {
        Ok(Choice::new(first, model))
    } else {
        Err(format!("{first}: {}", tr("okänd leverantör (se `loriner models`)", "unknown provider (see `loriner models`)")))
    }
}

/// How the wire is named to people.
pub fn wire_name(w: Wire) -> &'static str {
    match w {
        Wire::Chat => "OpenAI Chat Completions",
        Wire::Responses => "OpenAI Responses",
        Wire::Anthropic => "Anthropic Messages",
        Wire::Gemini => "Gemini",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let c = Config::default();
        assert_eq!(parse("openrouter/x/y", &c).unwrap(), Choice::new("openrouter", "x/y"));
        assert_eq!(parse("claude", &c).unwrap(), Choice::new("claude", ""));
        assert!(parse("nowhere/x", &c).is_err());
    }

    #[test]
    fn the_key_stays_on_the_site() {
        assert!(same_site("https://opencode.ai/a", "https://opencode.ai/b/v1"));
        assert!(!same_site("https://opencode.ai/a", "https://opencode.ai.evil.com/b"));
        assert!(!same_site("https://opencode.ai/a", "http://opencode.ai/b"));
    }

    #[test]
    fn a_strong_one_first() {
        let first = |ids: &[&str]| {
            let list: Vec<Model> = ids.iter().map(|i| models::guess("x", i)).collect();
            good(&list).map(|m| m.id.clone())
        };
        assert_eq!(first(&["a", "gpt-6-mini", "gpt-6"]).as_deref(), Some("gpt-6"));
        assert_eq!(first(&["deepseek-v4-flash", "deepseek-v4-pro"]).as_deref(), Some("deepseek-v4-pro"));
        assert_eq!(first(&["a", "deepseek-v4.1-flash"]).as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(first(&["a", "b"]).as_deref(), Some("a"));
        assert_eq!(first(&[]), None);
    }
}
