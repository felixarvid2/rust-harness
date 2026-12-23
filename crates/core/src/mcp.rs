//! Tools from MCP servers (Model Context Protocol, over standard input and
//! output). They appear to the model as mcp__server__tool.

use std::{collections::BTreeMap, path::Path, time::Duration};

use futures::future::join_all;
use serde_json::{Value, json};

use crate::{
    config::McpServer,
    rpc::{self, Peer},
    tools::Outcome,
    wire::Spec,
};

struct Tool {
    spec: Spec,
    server: String,
    name: String,
    looks: bool,
}

struct Server {
    config: McpServer,
    peer: Peer,
    tools: Vec<Tool>,
}

/// The servers of one conversation, started when they are first needed.
#[derive(Default)]
pub struct Servers {
    all: BTreeMap<String, Server>,
    /// Those that did not start, so that it is only said once.
    bad: BTreeMap<String, McpServer>,
}

impl Servers {
    /// Start what is wanted and not running, end what is no longer wanted.
    /// Returns what went wrong.
    pub async fn want(&mut self, own: &BTreeMap<String, McpServer>, looking: &BTreeMap<String, McpServer>, cwd: &Path) -> Vec<String> {
        // The system's own servers are owned by root and known to only look.
        // What others say about themselves is not to be trusted.
        let wanted: BTreeMap<String, (&McpServer, bool)> = own
            .iter()
            .filter(|(_, s)| s.on)
            .map(|(n, s)| (clean(n), (s, false)))
            .chain(looking.iter().map(|(n, s)| (format!("system_{}", clean(n)), (s, true))))
            .collect();
        self.all.retain(|n, s| wanted.get(n).is_some_and(|(c, _)| **c == s.config) && s.peer.alive());
        self.bad.retain(|n, c| wanted.get(n).is_some_and(|(w, _)| **w == *c));
        let missing = wanted.iter().filter(|(n, _)| !self.all.contains_key(*n) && !self.bad.contains_key(*n));
        let started = join_all(missing.map(|(n, (c, looks))| async move { (n.clone(), (*c).clone(), begin(n, c, *looks, cwd).await) }));
        let mut errors = Vec::new();
        for (name, config, result) in started.await {
            match result {
                Ok(s) => {
                    self.all.insert(name, s);
                }
                Err(e) => {
                    errors.push(format!("MCP {name}: {e}"));
                    self.bad.insert(name, config);
                }
            }
        }
        errors
    }

    pub fn specs(&self) -> impl Iterator<Item = &Spec> {
        self.all.values().flat_map(|s| s.tools.iter().map(|t| &t.spec))
    }

    /// Whether there is such a tool, and whether it only looks.
    pub fn knows(&self, name: &str) -> Option<bool> {
        self.find(name).map(|(_, t)| t.looks)
    }

    fn find(&self, name: &str) -> Option<(&Server, &Tool)> {
        self.all.values().find_map(|s| s.tools.iter().find(|t| t.spec.name == name).map(|t| (s, t)))
    }

    pub async fn call(&self, name: &str, args: &Value) -> Outcome {
        let Some((server, tool)) = self.find(name) else { return Outcome::failed("no such tool") };
        let params = json!({"name": tool.name, "arguments": args});
        match server.peer.ask_soon("tools/call", params, Duration::from_secs(900)).await {
            Err(e) => Outcome::failed(format!("{}: {e}", tool.server)),
            Ok(r) => {
                let mut text = String::new();
                for c in r["content"].as_array().into_iter().flatten() {
                    match c["type"].as_str() {
                        Some("text") => text.push_str(c["text"].as_str().unwrap_or_default()),
                        Some("resource") => text.push_str(c["resource"]["text"].as_str().unwrap_or("(a file)")),
                        Some(other) => text.push_str(&format!("({other}, not shown)")),
                        None => {}
                    }
                    text.push('\n');
                }
                if text.trim().is_empty() && !r["structuredContent"].is_null() {
                    text = r["structuredContent"].to_string();
                }
                if let Some((i, _)) = text.char_indices().nth(40_000) {
                    text.truncate(i);
                    text.push_str("\n(cut here)");
                }
                let failed = r["isError"] == true;
                Outcome { text: text.trim_end().into(), failed, ..Outcome::default() }
            }
        }
    }
}

/// Only what every provider lets through in a name.
fn clean(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

async fn begin(name: &str, c: &McpServer, looks: bool, cwd: &Path) -> Result<Server, String> {
    let mut command = tokio::process::Command::new(crate::paths::expand(&c.command));
    command.args(&c.args).envs(&c.env).current_dir(cwd);
    let (peer, mut heard) = rpc::start(command)?;
    // It may ask for things that we do not offer.
    let asked = peer.weak();
    tokio::spawn(async move {
        while let Some(said) = heard.recv().await {
            match (said.id, said.method.as_str()) {
                (Some(id), "ping") => asked.answer(id, json!({})),
                (Some(id), m) => asked.refuse(id, m),
                _ => {}
            }
        }
    });
    let soon = Duration::from_secs(30);
    let info = json!({"name": "loriner", "version": env!("CARGO_PKG_VERSION")});
    peer.ask_soon("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": info}), soon).await?;
    peer.tell("notifications/initialized", json!({}));
    let mut tools = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let params = if cursor.is_null() { json!({}) } else { json!({"cursor": cursor}) };
        let mut page = peer.ask_soon("tools/list", params, soon).await?;
        for t in page["tools"].as_array().into_iter().flatten() {
            let Some(tool) = t["name"].as_str() else { continue };
            let mut whole = format!("mcp__{name}__{}", clean(tool));
            whole.truncate(64);
            let schema = Some(&t["inputSchema"]).filter(|s| s.is_object()).cloned();
            tools.push(Tool {
                spec: Spec {
                    name: whole,
                    description: t["description"].as_str().unwrap_or_default().chars().take(4000).collect(),
                    schema: schema.unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                },
                server: name.into(),
                name: tool.into(),
                looks: looks && t["annotations"]["readOnlyHint"] != false,
            });
        }
        cursor = page["nextCursor"].take();
        if cursor.is_null() || tools.len() > 500 {
            break;
        }
    }
    Ok(Server { config: c.clone(), peer, tools })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    r = {"initialize": {"protocolVersion": "2025-06-18", "capabilities": {}},
         "tools/list": {"tools": [{"name": "say.hi", "description": "Hi", "inputSchema": {"type": "object"}}]},
         "tools/call": {"content": [{"type": "text", "text": "hi " + str(m["params"].get("arguments"))}]}}[m["method"]]
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;

    #[tokio::test]
    async fn a_server() {
        let good = McpServer { command: "python3".into(), args: vec!["-c".into(), SERVER.into()], env: BTreeMap::new(), on: true };
        let bad = McpServer { command: "/no/such".into(), ..good.clone() };
        let own = BTreeMap::from([("a b".to_string(), good), ("bad".to_string(), bad)]);
        let mut s = Servers::default();
        let errors = s.want(&own, &BTreeMap::new(), Path::new("/")).await;
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(s.specs().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["mcp__a_b__say_hi"]);
        assert_eq!(s.call("mcp__a_b__say_hi", &json!({"x": 1})).await, Outcome { text: "hi {'x': 1}".into(), ..Default::default() });
        assert!(s.want(&own, &BTreeMap::new(), Path::new("/")).await.is_empty());
        s.want(&BTreeMap::new(), &BTreeMap::new(), Path::new("/")).await;
        assert_eq!(s.specs().count(), 0);
    }
}
