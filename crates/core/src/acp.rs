//! Agents that speak ACP (Agent Client Protocol): the system agent of the LFS
//! build (goose, over a WebSocket on this computer) and Google's Antigravity
//! (`agy acp`, a program of its own that signs in by itself).

use std::{collections::HashMap, time::Duration};

use serde_json::{Value, json};
use tokio::{process::Command, sync::mpsc};

use crate::{
    accounts::{self, Account},
    bots,
    engine::{Out, Prompt},
    event::{Ask, Choice, Event, Kind, Step, StepStatus, Tool, Usage},
    models::Model,
    permission::Mode,
    rpc::{self, Peer, Said, Weak},
    words::tr,
};

const SOON: Duration = Duration::from_secs(60);
/// The system agent's own folder: it cannot see the user's.
const SYSTEM_CWD: &str = "/var/lib/ai";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    System,
    Antigravity,
}

pub struct Agent {
    who: Who,
    line: Option<Line>,
}

struct Line {
    peer: Peer,
    heard: mpsc::UnboundedReceiver<Said>,
    loads: bool,
    session: Option<Session>,
    asking: bool,
}

struct Session {
    id: String,
    model: String,
    mode: String,
    /// How it lets the model be chosen.
    models: Vec<Model>,
    modes: Vec<String>,
}

async fn connect(who: Who) -> Result<Line, String> {
    let (peer, heard) = match who {
        Who::System => {
            let a = crate::system::agent()?;
            rpc::connect(&a.url, "X-Secret-Key", &a.secret).await.map_err(|e| {
                format!("{} ({e})", tr("systemagenten svarar inte: kör ai-goose.service?", "the system agent does not answer: is ai-goose.service running?"))
            })?
        }
        Who::Antigravity => {
            let mut c = Command::new(accounts::program(Account::Google)?);
            c.arg("acp").current_dir(crate::paths::home());
            rpc::start(c)?
        }
    };
    let hello = json!({
        "protocolVersion": 1,
        // It reads files and runs commands by itself, not through us.
        "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
        "clientInfo": {"name": "loriner", "title": "Loriner", "version": env!("CARGO_PKG_VERSION")},
    });
    let r = peer.ask_soon("initialize", hello, SOON).await?;
    let loads = r["agentCapabilities"]["loadSession"] == true;
    Ok(Line { peer, heard, loads, session: None, asking: false })
}

/// ACP agents say this when no one is signed in.
fn sign_in(e: String) -> String {
    if e.contains("Authentication required") || e.contains("auth_required") {
        tr("du är inte inloggad: öppna Inställningar → Konton", "you are not signed in: open Settings → Accounts").into()
    } else {
        e
    }
}

impl Session {
    fn new(id: String, r: &Value) -> Self {
        let words = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let model = |m: &Value, id: &str| Model {
            id: words(m, id),
            name: m["name"].as_str().map_or_else(|| words(m, id), str::to_string),
            images: true,
            ..Default::default()
        };
        let models = &r["models"];
        let mut list: Vec<Model> = models["availableModels"].as_array().into_iter().flatten().map(|m| model(m, "modelId")).collect();
        let mut current = words(models, "currentModelId");
        if list.is_empty() {
            // The newer way: a setting whose category is "model".
            let mut options = r["configOptions"].as_array().into_iter().flatten();
            if let Some(o) = options.find(|o| o["category"] == "model") {
                list = o["options"].as_array().into_iter().flatten().map(|m| model(m, "value")).collect();
                current = words(o, "currentValue");
            }
        }
        let modes = r["modes"]["availableModes"].as_array().into_iter().flatten().map(|m| words(m, "id")).collect();
        Self { id, model: current, mode: words(&r["modes"], "currentModeId"), models: list, modes }
    }
}

impl Agent {
    pub fn new(who: Who) -> Self {
        Self { who, line: None }
    }

    fn cwd(&self, p: &Prompt) -> Value {
        match self.who {
            Who::System => json!(SYSTEM_CWD),
            Who::Antigravity => json!(p.cwd),
        }
    }

    async fn ready(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        if self.line.as_ref().is_none_or(|l| !l.peer.alive()) {
            self.line = Some(connect(self.who).await?);
        }
        let cwd = self.cwd(p);
        let line = self.line.as_mut().expect("just made");
        if line.session.is_none() {
            // The system's agent is another user, and cannot start our program.
            let own = p.work.as_ref().filter(|_| self.who == Who::Antigravity).and_then(bots::serve::command);
            let servers: Vec<Value> = own
                .map(|(command, args)| json!({"name": bots::serve::NAME, "command": command, "args": args, "env": []}))
                .into_iter()
                .collect();
            let params = json!({"cwd": cwd, "mcpServers": servers});
            let mut session = None;
            if let Some(old) = p.native.as_ref().filter(|_| line.loads) {
                let mut with = params.clone();
                with["sessionId"] = json!(old);
                match line.peer.ask_soon("session/load", with, SOON).await {
                    Ok(r) => session = Some(Session::new(old.clone(), &r)),
                    Err(e) => out.send(Event::Notice(format!("{}: {}",
                        tr("agenten minns inte det tidigare samtalet", "the agent does not remember the conversation so far"), sign_in(e)))),
                }
                // All of it is told again. We have it.
                while line.heard.try_recv().is_ok() {}
            }
            let session = match session {
                Some(s) => s,
                None => {
                    let r = line.peer.ask_soon("session/new", params, SOON).await.map_err(sign_in)?;
                    Session::new(r["sessionId"].as_str().ok_or("no session id")?.into(), &r)
                }
            };
            out.send(Event::Native(session.id.clone()));
            line.session = Some(session);
        }
        let s = line.session.as_mut().expect("just made");
        let want = &p.choice.model;
        if !want.is_empty() && *want != s.model && !s.models.is_empty() {
            line.peer.ask_soon("session/set_model", json!({"sessionId": s.id, "modelId": want}), SOON).await?;
            s.model = want.clone();
        }
        // Modes have the agent's own names: only the plain ones are known.
        let wanted: &[&str] = match p.mode {
            Mode::Plan => &["plan"],
            Mode::Edits => &["accept-edits", "acceptEdits", "auto_edit", "autoEdit"],
            Mode::Ask | Mode::Auto => &["default", "ask", "request-review", "review"],
        };
        if self.who == Who::Antigravity
            && let Some(m) = s.modes.iter().find(|m| wanted.contains(&m.as_str())).cloned()
            && m != s.mode
        {
            line.peer.ask_soon("session/set_mode", json!({"sessionId": s.id, "modeId": m}), SOON).await?;
            s.mode = m;
        }
        Ok(())
    }

    pub async fn prompt(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        self.ready(p, out).await?;
        // For the user's own agent, "ask nothing" is theirs to choose. What the
        // system agent may do is decided by the system, and always asked.
        let free = p.mode == Mode::Auto && self.who == Who::Antigravity;
        let line = self.line.as_mut().expect("ready");
        let id = line.session.as_ref().expect("ready").id.clone();
        let mut prompt: Vec<Value> =
            p.images.iter().map(|i| json!({"type": "image", "mimeType": i.media, "data": i.base64})).collect();
        prompt.push(json!({"type": "text", "text": p.whole()}));
        while line.heard.try_recv().is_ok() {}
        line.asking = true;
        let peer = line.peer.clone();
        let mut ended = Box::pin(peer.ask("session/prompt", json!({"sessionId": id, "prompt": prompt})));
        let mut hears = Hears { out, tools: HashMap::new(), free };
        let r = loop {
            tokio::select! {
                // What was said before the end comes before the end.
                biased;
                Some(said) = line.heard.recv() => hears.said(said, &line.peer.weak()),
                r = &mut ended => break r,
            }
        };
        line.asking = false;
        let r = r.map_err(sign_in)?;
        match r["stopReason"].as_str() {
            Some("refusal") => Err(tr("modellen ville inte svara på det här", "the model declined to answer this").into()),
            Some("max_tokens" | "max_turn_requests") => {
                out.send(Event::Notice(tr("svaret blev för långt och kapades", "the answer was too long and was cut").into()));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub async fn stopped(&mut self) {
        let Some(line) = &mut self.line else { return };
        if let (Some(s), true) = (&line.session, line.asking) {
            line.peer.tell("session/cancel", json!({"sessionId": s.id}));
            line.asking = false;
            // Questions it still has are to be answered with a cancel.
            let settle = tokio::time::sleep(Duration::from_millis(700));
            tokio::pin!(settle);
            loop {
                tokio::select! {
                    () = &mut settle => break,
                    said = line.heard.recv() => match said {
                        Some(Said { id: Some(id), .. }) => line.peer.answer(id, json!({"outcome": {"outcome": "cancelled"}})),
                        Some(_) => {}
                        None => break,
                    },
                }
            }
        }
    }
}

struct Hears<'a> {
    out: &'a Out,
    tools: HashMap<String, Tool>,
    free: bool,
}

impl Hears<'_> {
    fn said(&mut self, said: Said, peer: &Weak) {
        match (said.id, said.method.as_str()) {
            (Some(id), "session/request_permission") => {
                let (ask, options) = self.question(&id, &said.params);
                if self.free && options.once.is_some() {
                    peer.answer(id, options.answer(Choice::Once));
                    return;
                }
                let out = self.out.clone();
                let tx = peer.clone();
                tokio::spawn(async move {
                    let choice = out.ask(ask).await;
                    tx.answer(id, options.answer(choice));
                });
            }
            (Some(id), m) => peer.refuse(id, m),
            (None, "session/update") => self.update(&said.params["update"]),
            _ => {}
        }
    }

    fn update(&mut self, u: &Value) {
        let text = |v: &Value| v["text"].as_str().unwrap_or_default().to_string();
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => self.out.send(Event::Text(text(&u["content"]))),
            "agent_thought_chunk" => self.out.send(Event::Thinking(text(&u["content"]))),
            "tool_call" => {
                let t = tool(u);
                self.tools.insert(t.id.clone(), t.clone());
                self.out.send(Event::ToolStart(t));
                self.progress(u);
            }
            "tool_call_update" => self.progress(u),
            "plan" => {
                let step = |s: &Value| Step {
                    text: s["content"].as_str().unwrap_or_default().into(),
                    status: match s["status"].as_str() {
                        Some("in_progress") => StepStatus::Doing,
                        Some("completed") => StepStatus::Done,
                        _ => StepStatus::Todo,
                    },
                };
                self.out.send(Event::Plan(u["entries"].as_array().into_iter().flatten().map(step).collect()));
            }
            "usage_update" => {
                let usage = Usage { input: u["used"].as_u64().unwrap_or(0), ..Default::default() };
                self.out.send(Event::Usage { usage, window: u["size"].as_u64(), cost: None, side: false });
            }
            _ => {}
        }
    }

    fn progress(&mut self, u: &Value) {
        let id = u["toolCallId"].as_str().unwrap_or_default();
        let ok = match u["status"].as_str() {
            Some("completed") => true,
            Some("failed") => false,
            _ => return,
        };
        if self.tools.remove(id).is_some() {
            let (output, diff) = content(&u["content"]);
            self.out.send(Event::ToolEnd { id: id.into(), ok, output, diff });
        }
    }

    fn question(&self, id: &Value, p: &Value) -> (Ask, Options) {
        let call = &p["toolCall"];
        let known = call["toolCallId"].as_str().and_then(|i| self.tools.get(i));
        let mut t = tool(call);
        if let (Some(k), true) = (known, call["title"].is_null()) {
            t = k.clone();
        }
        let detail = match &call["rawInput"] {
            Value::Null => t.title.clone(),
            Value::Object(o) if o.is_empty() => t.title.clone(),
            Value::Object(o) if o.len() == 1 && o.contains_key("command") => o["command"].as_str().unwrap_or(&t.title).into(),
            v => serde_json::to_string_pretty(v).unwrap_or_default(),
        };
        let option = |kind: &str| {
            let mut all = p["options"].as_array().into_iter().flatten();
            all.find(|o| o["kind"] == kind).and_then(|o| Some((o["optionId"].as_str()?.to_string(), o["name"].as_str().unwrap_or_default().to_string())))
        };
        let always = option("allow_always");
        let ask = Ask {
            id: id.to_string(),
            detail,
            diff: content(&call["content"]).1,
            always: always.as_ref().map(|_| t.name.clone()),
            tool: t,
            rule: None,
        };
        let options = Options {
            once: option("allow_once").map(|o| o.0),
            always: always.map(|o| o.0),
            no: option("reject_once").map(|o| o.0),
        };
        (ask, options)
    }
}

struct Options {
    once: Option<String>,
    always: Option<String>,
    no: Option<String>,
}

impl Options {
    fn answer(&self, c: Choice) -> Value {
        let id = match c {
            Choice::Once => &self.once,
            Choice::Always => &self.always,
            Choice::Deny => &self.no,
        };
        match id {
            Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
            None => json!({"outcome": {"outcome": "cancelled"}}),
        }
    }
}

fn tool(u: &Value) -> Tool {
    let kind = match u["kind"].as_str() {
        Some("read") => Kind::Read,
        Some("edit" | "delete" | "move") => Kind::Edit,
        Some("execute") => Kind::Run,
        Some("search") => Kind::Search,
        Some("fetch") => Kind::Web,
        _ => Kind::Other,
    };
    let whole = u["title"].as_str().unwrap_or("tool").lines().next().unwrap_or_default();
    // goose: "systemd: unit status · cups.service"
    let (name, title) = match whole.split_once(": ").filter(|(n, _)| !n.contains(' ')) {
        Some((n, t)) => (n, t),
        None => ("", whole),
    };
    Tool { id: u["toolCallId"].as_str().unwrap_or_default().into(), name: name.into(), kind, title: title.into() }
}

fn content(v: &Value) -> (String, Option<String>) {
    let mut text = Vec::new();
    let mut diffs = Vec::new();
    for c in v.as_array().into_iter().flatten() {
        match c["type"].as_str() {
            Some("content") => text.extend(c["content"]["text"].as_str().map(str::to_string)),
            Some("diff") => {
                let change = crate::event::Change {
                    path: String::new(),
                    before: c["oldText"].as_str().map(str::to_string),
                    after: c["newText"].as_str().unwrap_or_default().into(),
                    gone: false,
                };
                let name = crate::paths::short(std::path::Path::new(c["path"].as_str().unwrap_or_default()));
                diffs.push(format!("# {name}\n{}", crate::tools::diff(&change)));
            }
            _ => {}
        }
    }
    (text.join("\n"), (!diffs.is_empty()).then(|| diffs.join("\n")))
}

/// Which models the account has, by the agent's own word.
pub async fn models(who: Who) -> Result<Vec<Model>, String> {
    let line = connect(who).await?;
    let cwd = if who == Who::System { SYSTEM_CWD.into() } else { crate::paths::home() };
    let r = line.peer.ask_soon("session/new", json!({"cwd": cwd, "mcpServers": []}), SOON).await.map_err(sign_in)?;
    Ok(Session::new(String::new(), &r).models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    #[test]
    fn updates() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = Out::new(tx);
        let mut h = Hears { out: &out, tools: HashMap::new(), free: false };
        for u in [
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hej"}}),
            json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "systemd: unit status · cups", "kind": "read", "status": "pending"}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "in_progress"}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "completed", "content": [
                {"type": "content", "content": {"type": "text", "text": "igång"}}, {"type": "diff", "path": "/a", "oldText": "x\n", "newText": "y\n"}]}),
        ] {
            h.update(&u);
        }
        assert_eq!(rx.try_recv(), Ok(Event::Text("Hej".into())));
        let t = Tool { id: "t".into(), name: "systemd".into(), kind: Kind::Read, title: "unit status · cups".into() };
        assert_eq!(rx.try_recv(), Ok(Event::ToolStart(t)));
        let diff = Some("# /a\n@@ -1 +1 @@\n-x\n+y\n".to_string());
        assert_eq!(rx.try_recv(), Ok(Event::ToolEnd { id: "t".into(), ok: true, output: "igång".into(), diff }));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_question_and_its_answers() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = Out::new(tx);
        let h = Hears { out: &out, tools: HashMap::new(), free: false };
        let (ask, options) = h.question(&json!(7), &json!({"toolCall": {"toolCallId": "t", "title": "shell", "rawInput": {"command": "ls"}},
            "options": [{"optionId": "a", "kind": "allow_once", "name": "Yes"}, {"optionId": "n", "kind": "reject_once", "name": "No"}]}));
        assert_eq!((ask.id.as_str(), ask.detail.as_str(), ask.always), ("7", "ls", None));
        assert_eq!(options.answer(Choice::Once)["outcome"]["optionId"], "a");
        assert_eq!(options.answer(Choice::Always)["outcome"]["outcome"], "cancelled");
    }

    #[test]
    fn models_in_both_ways() {
        let old = Session::new("s".into(), &json!({"models": {"currentModelId": "a", "availableModels": [{"modelId": "a", "name": "A"}]}}));
        let new = Session::new("s".into(), &json!({"configOptions": [{"category": "model", "currentValue": "a", "options": [{"value": "a", "name": "A"}]}]}));
        assert_eq!((old.models, old.model), (new.models, new.model));
    }
}
