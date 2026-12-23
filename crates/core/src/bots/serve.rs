//! The same tools for the agents that are not ours (Claude Code, Codex,
//! Antigravity): an MCP server on standard input and output, which they start
//! themselves as `loriner agent-tools ID HOPS [ISSUE]`.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use super::{Home, Work, tools};
use crate::{
    browser::{
        self,
        steps::{self, Browser},
    },
    permission::{Rule, Rules, Verdict},
};

/// The name the server has with them.
pub const NAME: &str = "loriner";

/// The program and its arguments.
pub fn command(w: &Work) -> Option<(String, Vec<String>)> {
    let program = std::env::current_exe().ok()?.to_string_lossy().into_owned();
    let args = ["agent-tools".into(), w.id.clone(), w.hops.to_string()].into_iter().chain(w.on.clone());
    Some((program, args.collect()))
}

pub fn run(id: &str, hops: &str, on: Option<&str>) -> Result<(), String> {
    let home = Home::default();
    home.load(id)?;
    let hops = hops.parse().map_err(|_| "hops")?;
    let w = Work { home, id: id.into(), brief: String::new(), allow: Vec::new(), hops, on: on.map(str::to_string) };
    let mut web = Web::default();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if let Some(reply) = serde_json::from_str(&line).ok().and_then(|m| answer(&w, &m, &mut web)) {
            writeln!(out, "{reply}").and_then(|()| out.flush()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// The agent's browser, from the first time it is used.
#[derive(Default)]
struct Web(Option<(tokio::runtime::Runtime, Browser)>);

impl Web {
    /// These agents are not asked for each of our tools, so the browser is only
    /// for those that have been given it.
    fn is_for(w: &Work) -> bool {
        w.home.load(&w.id).is_ok_and(|b| b.allow.contains(&Rule::Browser)) && browser::program().is_some()
    }

    fn call(&mut self, w: &Work, args: &Value) -> Result<crate::tools::Outcome, String> {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let steps = steps::parse(args, &cwd)?;
        let bot = w.home.load(&w.id)?;
        let rules: Rules = bot.allow.into_iter().collect();
        if rules.judge(crate::permission::Mode::Ask, &cwd, &crate::permission::Access::Browser(steps::hosts(&steps))) != Verdict::Allow {
            return Err("the user has not allowed this agent to go there with the browser".into());
        }
        if self.0.as_ref().is_none_or(|(_, b)| !b.is_open()) {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().map_err(|e| e.to_string())?;
            let who = w.on.as_deref().unwrap_or("agent");
            let b = runtime.block_on(Browser::open(&w.home.browser(&w.id), who))?;
            self.0 = Some((runtime, b));
        }
        let (runtime, b) = self.0.as_mut().expect("just opened");
        Ok(runtime.block_on(b.run(&steps, true)))
    }
}

fn answer(w: &Work, m: &Value, web: &mut Web) -> Option<Value> {
    let id = m.get("id")?;
    let result = match m["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": m["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": NAME, "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => {
            let mut all = tools::specs(&w.home, &w.id);
            if Web::is_for(w) {
                all.push(steps::spec());
            }
            json!({"tools": all.iter().map(|s| json!({"name": s.name, "description": s.description, "inputSchema": s.schema})).collect::<Vec<_>>()})
        }
        "tools/call" => {
            let (name, args) = (m["params"]["name"].as_str().unwrap_or_default(), &m["params"]["arguments"]);
            let done = if name == steps::NAME {
                web.call(w, args).unwrap_or_else(crate::tools::Outcome::failed)
            } else {
                tools::call(w, name, args)
            };
            let picture = done.image.map(|i| json!({"type": "image", "data": i.base64, "mimeType": i.media}));
            let content: Vec<Value> = [json!({"type": "text", "text": done.text})].into_iter().chain(picture).collect();
            json!({"content": content, "isError": done.failed})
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
        let w = Work { home: home.clone(), id: "a".into(), brief: String::new(), allow: vec![], hops: 0, on: None };
        let say = |m: Value| answer(&w, &m, &mut Web::default());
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
