//! What the LFS build (ai-native-lfs) has installed: its agent, its local
//! model and its tools. Nothing of this exists on other systems, and then
//! nothing of it is shown.

use std::{collections::BTreeMap, env, fs, path::Path, path::PathBuf};

use serde::Deserialize;

use crate::{config::McpServer, words::tr};

const SECRET: &str = "/etc/ai/client/goose-secret";
const VENV: &str = "/opt/ai/venv/bin";
/// The servers that only look. Those that change things (actions, changes) are
/// left to the system agent, which has the approvals for them.
const LOOKING: [&str; 4] = ["systemd", "packages", "network", "hardware"];

fn config_path() -> PathBuf {
    env::var_os("AI_AGENT_CONFIG").map_or_else(|| "/etc/ai/agent.toml".into(), PathBuf::from)
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct Agent {
    provider: ProviderPart,
    goose: Goose,
    local: Local,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ProviderPart {
    r#type: String,
    model: String,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct Goose {
    host: String,
    port: u16,
}

impl Default for Goose {
    fn default() -> Self {
        Self { host: "127.0.0.1".into(), port: 3284 }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct Local {
    model: String,
    port: u16,
}

impl Default for Local {
    fn default() -> Self {
        Self { model: String::new(), port: 8080 }
    }
}

fn read() -> Option<Agent> {
    toml::from_str(&fs::read_to_string(config_path()).ok()?).ok()
}

/// Whether this is the LFS build, with its agent.
pub fn present() -> bool {
    config_path().exists()
}

/// Where the local model listens.
pub fn local_port() -> Option<u16> {
    read().map(|a| a.local.port)
}

/// What answers behind the system agent: "anthropic claude-…".
pub fn agent_model() -> Option<String> {
    let a = read()?;
    Some(if a.provider.r#type == "local" { a.local.model } else { a.provider.model }).filter(|m| !m.is_empty())
}

pub struct Goosed {
    pub url: String,
    pub secret: String,
}

/// Where the system agent listens (goose, ACP over a WebSocket).
pub fn agent() -> Result<Goosed, String> {
    let a = read().ok_or_else(|| {
        format!("{} ({})", tr("systemagenten är inte installerad", "the system agent is not installed"), config_path().display())
    })?;
    // The secret goes along unencrypted, so only ever to this computer.
    if !matches!(a.goose.host.as_str(), "127.0.0.1" | "::1" | "localhost") {
        return Err(tr("systemagenten lyssnar inte på den här datorn", "the system agent is not on this computer").into());
    }
    let secret = match env::var("AI_ACP_SECRET") {
        Ok(s) if !s.trim().is_empty() => s,
        _ => fs::read_to_string(SECRET).map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => tr(
                "du är inte med i gruppen ai-users: kör `sudo usermod -aG ai-users $USER` och logga in igen",
                "you are not in the group ai-users: run `sudo usermod -aG ai-users $USER` and log in again",
            )
            .to_string(),
            _ => format!("{SECRET}: {e}"),
        })?,
    };
    let host = if a.goose.host.contains(':') { format!("[{}]", a.goose.host) } else { a.goose.host };
    Ok(Goosed { url: format!("ws://{host}:{}/acp", a.goose.port), secret: secret.trim().into() })
}

/// The system's own tools, those that only look.
pub fn looking_tools() -> BTreeMap<String, McpServer> {
    let env = BTreeMap::from([
        ("AI_AGENT_CONFIG".to_string(), config_path().display().to_string()),
        ("LPKG_RECIPES".to_string(), "/usr/src/ai-native-lfs/recipes".to_string()),
    ]);
    LOOKING
        .iter()
        .map(|n| (n, format!("{VENV}/ai-mcp-{n}")))
        .filter(|(_, c)| Path::new(c).exists())
        .map(|(n, command)| (n.to_string(), McpServer { command, args: vec![], env: env.clone(), on: true }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builds_own_file() {
        let a: Agent = toml::from_str("[provider]\ntype = \"local\"\n[goose]\nmode = \"approve\"\nport = 9\n[local]\nmodel = \"q\"\nport = 8081\n[changes]\nx = 1").unwrap();
        assert_eq!((a.goose.host.as_str(), a.goose.port, a.local.port), ("127.0.0.1", 9, 8081));
    }
}
