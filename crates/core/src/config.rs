//! What the user has chosen (~/.config/loriner/config.toml), and the keys
//! (~/.local/share/loriner/keys.json, readable by the user only).

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    engine::Choice,
    paths,
    permission::Mode,
    providers::{self, Provider, Wire},
    words::Language,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Custom {
    pub name: String,
    pub base: String,
    #[serde(default)]
    pub wire: Wire,
    /// For services that do not list their models.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpServer {
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Config {
    pub language: Language,
    /// What answers in a new conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice: Option<Choice>,
    pub mode: Mode,
    /// Chosen lately, the latest first.
    pub recent: Vec<Choice>,
    /// Folders worked in, the latest first.
    pub folders: Vec<PathBuf>,
    /// The system's own tools (read only) in every conversation, where the
    /// LFS build's agent is installed.
    pub system_tools: bool,
    /// Standing agents that work at the same time. 0: as many as is usual.
    pub together: usize,
    /// The program that the agents browse with, "off" for none. Empty: the
    /// first that is found.
    pub browser: String,
    /// What the agents search the web with: a service that there is a key for,
    /// or the address of a SearXNG. Empty: the first that there is a key for.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub search: String,
    /// Text after the built-in instructions.
    pub instructions: String,
    #[serde(rename = "provider")]
    pub providers: BTreeMap<String, Custom>,
    pub mcp: BTreeMap<String, McpServer>,
    /// Mailboxes that the agents may be let in to, by address.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub mail: BTreeMap<String, crate::mail::Mailbox>,
}

impl Config {
    pub fn path() -> PathBuf {
        paths::config().join("config.toml")
    }

    pub fn load() -> Result<Self, String> {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e.message())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        paths::write_private(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn chose(&mut self, choice: Choice) {
        self.recent.retain(|c| (&c.engine, &c.model) != (&choice.engine, &choice.model));
        self.recent.insert(0, choice.clone());
        self.recent.truncate(6);
        self.choice = Some(choice);
    }

    pub fn worked_in(&mut self, folder: PathBuf) {
        self.folders.retain(|f| *f != folder);
        self.folders.insert(0, folder);
        self.folders.truncate(12);
    }

    /// Every provider there is: the known ones, the local model of the LFS
    /// build if there is one, and the user's own.
    pub fn providers(&self) -> Vec<Provider> {
        let mut all = known_here();
        for (id, c) in &self.providers {
            let own = Provider {
                id: id.clone(),
                name: c.name.clone(),
                wire: c.wire,
                base: c.base.trim_end_matches('/').to_string(),
                env: Vec::new(),
                key_page: None,
                local: reqwest::Url::parse(&c.base)
                    .ok()
                    .and_then(|u| u.host_str().map(providers::is_near))
                    .unwrap_or(false),
                custom: true,
            };
            match all.iter_mut().find(|p| p.id == *id) {
                Some(p) => *p = own,
                None => all.push(own),
            }
        }
        all
    }

    pub fn provider(&self, id: &str) -> Option<Provider> {
        self.providers().into_iter().find(|p| p.id == id)
    }
}

fn known_here() -> Vec<Provider> {
    let mut all = providers::known();
    if let Some(port) = crate::system::local_port() {
        all.insert(0, providers::local_model(port));
    }
    all
}

/// An id for a provider of the user's own: "Mitt företag" -> "mitt-foretag".
pub fn id_from(name: &str) -> String {
    let mut id = String::new();
    for c in name.to_lowercase().chars() {
        match c {
            'å' | 'ä' | 'á' | 'à' => id.push('a'),
            'ö' | 'ø' | 'ó' => id.push('o'),
            'é' | 'è' => id.push('e'),
            c if c.is_ascii_alphanumeric() => id.push(c),
            _ if !id.is_empty() && !id.ends_with('-') => id.push('-'),
            _ => {}
        }
    }
    id.trim_end_matches('-').to_string()
}

// --- keys -------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq)]
pub struct Keys(BTreeMap<String, String>);

/// Never shows a key, so that none ends up in a log.
impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFrom {
    Saved,
    Environment,
    /// None is needed.
    Local,
    Missing,
}

impl Keys {
    pub fn path() -> PathBuf {
        paths::data().join("keys.json")
    }

    pub fn load() -> Result<Self, String> {
        let path = Self::path();
        match fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).map(Self).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn save(&self) -> Result<(), String> {
        let path = Self::path();
        let text = serde_json::to_vec_pretty(&self.0).map_err(|e| e.to_string())?;
        paths::write_private(&path, &text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn set(&mut self, provider: &str, key: &str) -> Result<(), String> {
        let key = key.trim();
        if key.is_empty() || key.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("that does not look like a key".into());
        }
        self.0.insert(provider.into(), key.into());
        self.save()
    }

    pub fn remove(&mut self, provider: &str) -> Result<(), String> {
        self.0.remove(provider);
        self.save()
    }

    pub fn get(&self, p: &Provider) -> Option<String> {
        self.0.get(&p.id).cloned().or_else(|| {
            p.env.iter().find_map(|k| env::var(k).ok()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
        })
    }

    /// One that is not for a provider.
    pub fn named(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn source(&self, p: &Provider) -> KeyFrom {
        if self.0.contains_key(&p.id) {
            KeyFrom::Saved
        } else if self.get(p).is_some() {
            KeyFrom::Environment
        } else if p.local {
            KeyFrom::Local
        } else {
            KeyFrom::Missing
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_survives_being_written() {
        let mut c = Config { mode: Mode::Edits, system_tools: true, ..Default::default() };
        c.chose(Choice::new("deepseek", "deepseek-v4-pro"));
        c.chose(Choice::new("claude", ""));
        c.chose(Choice::new("deepseek", "deepseek-v4-pro"));
        assert_eq!(c.recent.len(), 2);
        c.providers.insert(
            "mitt".into(),
            Custom { name: "Mitt".into(), base: "https://x.se/v1/".into(), wire: Wire::Anthropic, models: vec!["a".into()] },
        );
        c.mcp.insert("s".into(), McpServer { command: "s".into(), args: vec![], env: BTreeMap::new(), on: false });
        let text = toml::to_string_pretty(&c).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), c, "{text}");
        let p = c.provider("mitt").unwrap();
        assert_eq!((p.base.as_str(), p.custom, p.local), ("https://x.se/v1", true, false));
    }

    #[test]
    fn an_old_or_empty_config_is_fine() {
        assert_eq!(toml::from_str::<Config>("").unwrap(), Config::default());
        assert!(toml::from_str::<Config>("[mcp.a]\ncommand = \"x\"").unwrap().mcp["a"].on);
    }

    #[test]
    fn keys_are_not_shown() {
        let keys = Keys(BTreeMap::from([("deepseek".to_string(), "sk-hemlig".to_string())]));
        assert_eq!(format!("{keys:?}"), "{\"deepseek\"}");
    }

    #[test]
    fn ids() {
        assert_eq!(id_from("Mitt Företag (2)"), "mitt-foretag-2");
        assert_eq!(id_from("!!"), "");
    }
}
