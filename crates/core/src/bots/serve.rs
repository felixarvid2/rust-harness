//! The same tools for the agents that are not ours (Claude Code, Codex,
//! Antigravity): an MCP server on standard input and output, which they start
//! themselves as `loriner agent-tools ID HOPS`.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use super::{Home, Work, tools};

/// The name the server has with them.
pub const NAME: &str = "loriner";

/// The program and its arguments.
pub fn command(w: &Work) -> Option<(String, Vec<String>)> {
    let program = std::env::current_exe().ok()?.to_string_lossy().into_owned();
    Some((program, vec!["agent-tools".into(), w.id.clone(), w.hops.to_string()]))
}

pub fn run(id: &str, hops: &str) -> Result<(), String> {
    let home = Home::default();
    let talks = home.load(id)?.talks;
    let w = Work { home, id: id.into(), brief: String::new(), allow: Vec::new(), hops: hops.parse().map_err(|_| "hops")? };
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if let Some(reply) = serde_json::from_str(&line).ok().and_then(|m| answer(&w, talks, &m)) {
            writeln!(out, "{reply}").and_then(|()| out.flush()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn answer(w: &Work, talks: bool, m: &Value) -> Option<Value> {
    let id = m.get("id")?;
    let result = match m["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": m["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": NAME, "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => {
            let all = tools::specs(talks);
            json!({"tools": all.iter().map(|s| json!({"name": s.name, "description": s.description, "inputSchema": s.schema})).collect::<Vec<_>>()})
        }
        "tools/call" => {
            let done = tools::call(w, m["params"]["name"].as_str().unwrap_or_default(), &m["params"]["arguments"]);
            json!({"content": [{"type": "text", "text": done.text}], "isError": done.failed})
        }
        _ => return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no such method"}})),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::tests::{bot, home};

    #[test]
    fn a_whole_talk() {
        let (_dir, home) = home();
        home.create(bot("A")).unwrap();
        let w = Work { home: home.clone(), id: "a".into(), brief: String::new(), allow: vec![], hops: 0 };
        let say = |m: Value| answer(&w, false, &m);
        assert_eq!(say(json!({"method": "notifications/initialized"})), None);
        assert_eq!(say(json!({"id": 1, "method": "initialize", "params": {}})).unwrap()["result"]["serverInfo"]["name"], NAME);
        assert_eq!(say(json!({"id": 2, "method": "tools/list"})).unwrap()["result"]["tools"].as_array().unwrap().len(), 5);
        let call = |name: &str| say(json!({"id": 3, "method": "tools/call", "params": {"name": name, "arguments": {"text": "x"}}})).unwrap();
        assert_eq!(call("remember")["result"]["isError"], false);
        assert_eq!(home.memory("a"), "- x");
        assert_eq!(call("bash")["result"]["isError"], true);
        assert!(say(json!({"id": 4, "method": "x"})).unwrap()["error"].is_object());
    }
}
