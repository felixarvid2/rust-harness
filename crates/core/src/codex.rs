//! Codex, through `codex app-server`: what OpenAI made for programs like this
//! one. It signs in and keeps its tokens by itself.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{process::Command, sync::mpsc};

use crate::{
    accounts::{self, Account},
    bots,
    engine::{Out, Prompt},
    event::{Ask, Choice, Event, Kind, Step, StepStatus, Tool, Usage},
    models::Model,
    permission::Mode,
    rpc::{self, Peer, Said},
    wire::Effort,
    words::tr,
};

const SOON: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Codex {
    line: Option<Line>,
}

struct Line {
    peer: Peer,
    heard: mpsc::UnboundedReceiver<Said>,
    thread: Option<String>,
    turn: Arc<Mutex<Option<String>>>,
}

/// Start it and shake hands.
pub async fn connect() -> Result<(Peer, mpsc::UnboundedReceiver<Said>), String> {
    let mut c = Command::new(accounts::program(Account::Codex)?);
    c.arg("app-server").current_dir(crate::paths::home());
    let (peer, heard) = rpc::start(c)?;
    let info = json!({"name": "loriner", "title": "Loriner", "version": env!("CARGO_PKG_VERSION")});
    peer.ask_soon("initialize", json!({"clientInfo": info}), SOON).await.map_err(|e| format!("codex: {e}"))?;
    peer.tell("initialized", json!({}));
    Ok((peer, heard))
}

/// (when it asks, what it may write to)
fn policy(mode: Mode) -> (&'static str, Value) {
    match mode {
        Mode::Ask => ("untrusted", json!({"type": "workspaceWrite"})),
        Mode::Edits => ("on-request", json!({"type": "workspaceWrite"})),
        Mode::Auto => ("never", json!({"type": "dangerFullAccess"})),
        Mode::Plan => ("on-request", json!({"type": "readOnly"})),
    }
}

impl Codex {
    async fn thread(&mut self, p: &Prompt, out: &Out) -> Result<(&mut Line, String), String> {
        if self.line.as_ref().is_none_or(|l| !l.peer.alive()) {
            let (peer, heard) = connect().await?;
            self.line = Some(Line { peer, heard, thread: None, turn: Arc::default() });
        }
        let line = self.line.as_mut().expect("just made");
        if let Some(t) = &line.thread {
            let t = t.clone();
            return Ok((line, t));
        }
        let account = line.peer.ask_soon("account/read", json!({}), SOON).await?;
        if account["account"].is_null() && account["requiresOpenaiAuth"] != false {
            return Err(tr("du är inte inloggad i Codex: öppna Inställningar → Konton", "you are not signed in to Codex: open Settings → Accounts").into());
        }
        let mut params = json!({"cwd": p.cwd, "approvalPolicy": policy(p.mode).0});
        if !p.choice.model.is_empty() {
            params["model"] = json!(p.choice.model);
        }
        if let Some((command, args)) = p.work.as_ref().and_then(bots::serve::command) {
            // Its own tools: they only touch its own files, so they are not asked about.
            params["config"] = json!({format!("mcp_servers.{}", bots::serve::NAME): {
                "command": command, "args": args, "default_tools_approval_mode": "approve"}});
        }
        let mut started = None;
        if let Some(n) = &p.native {
            params["threadId"] = json!(n);
            match line.peer.ask_soon("thread/resume", params.clone(), SOON).await {
                Ok(r) => started = Some(r),
                Err(e) => out.send(Event::Notice(format!("{}: {e}", tr("Codex minns inte det tidigare samtalet", "Codex does not remember the conversation so far")))),
            }
            params.as_object_mut().expect("an object").remove("threadId");
        }
        let started = match started {
            Some(s) => s,
            None => line.peer.ask_soon("thread/start", params, SOON).await?,
        };
        let id = started["thread"]["id"].as_str().ok_or("codex: no thread")?.to_string();
        out.send(Event::Native(id.clone()));
        line.thread = Some(id.clone());
        Ok((line, id))
    }

    pub async fn prompt(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        let (line, thread) = self.thread(p, out).await?;
        let (approval, sandbox) = policy(p.mode);
        let mut input = vec![json!({"type": "text", "text": p.whole()})];
        if p.mode == Mode::Plan {
            input.push(json!({"type": "text", "text": "Plan mode: change nothing. Look into it and answer with a plan for me to approve."}));
        }
        input.extend(p.images.iter().map(|i| json!({"type": "image", "url": format!("data:{};base64,{}", i.media, i.base64)})));
        let mut params = json!({"threadId": thread, "input": input, "cwd": p.cwd, "approvalPolicy": approval, "sandboxPolicy": sandbox});
        if !p.choice.model.is_empty() {
            params["model"] = json!(p.choice.model);
        }
        if p.choice.effort != Effort::Auto {
            params["effort"] = json!(p.choice.effort.word());
        }
        line.turn(line.peer.clone(), "turn/start", params, out).await
    }

    pub async fn compact(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        let (line, thread) = self.thread(p, out).await?;
        line.turn(line.peer.clone(), "thread/compact/start", json!({"threadId": thread}), out).await
    }

    pub async fn stopped(&mut self) {
        let Some(line) = &mut self.line else { return };
        let turn = line.turn.lock().unwrap().take();
        if let (Some(thread), Some(turn)) = (&line.thread, turn) {
            let _ = line.peer.ask_soon("turn/interrupt", json!({"threadId": thread, "turnId": turn}), Duration::from_secs(5)).await;
        }
    }
}

impl Line {
    async fn turn(&mut self, peer: Peer, method: &str, params: Value, out: &Out) -> Result<(), String> {
        // What an earlier turn still had to say is not for this one.
        while self.heard.try_recv().is_ok() {}
        let mut hears = Hears { out, reasons: 0, changes: HashMap::new() };
        let mut begun = Box::pin(peer.ask_soon(method, params, SOON));
        let mut waiting = true;
        let mut failed = None;
        loop {
            let now = self.turn.lock().unwrap().clone();
            let said = tokio::select! {
                r = &mut begun, if waiting => {
                    waiting = false;
                    if let Some(id) = r?["turn"]["id"].as_str() {
                        *self.turn.lock().unwrap() = Some(id.into());
                    }
                    continue;
                }
                // What the user writes meanwhile goes in to the turn that is running.
                () = out.spoken(), if !waiting && now.is_some() => {
                    out.changed().await;
                    let Some(text) = out.said() else { continue };
                    let params = json!({"threadId": self.thread, "expectedTurnId": now, "input": [{"type": "text", "text": text}]});
                    // Where it is too late for that, it is sent as the next question.
                    if self.peer.ask_soon("turn/steer", params, Duration::from_secs(5)).await.is_ok() {
                        out.send(Event::Heard(text));
                    }
                    continue;
                }
                s = self.heard.recv() => s.ok_or_else(|| format!("codex: {}", self.peer.gone()))?,
            };
            if let Some(id) = said.id {
                match question(&said.method, &said.params) {
                    Some(mut ask) => {
                        if let Some(item) = hears.changes.get(&ask.tool.id) {
                            ask.tool = tool(item).unwrap_or(ask.tool);
                            ask.detail = ask.tool.title.clone();
                            ask.diff = ended(item).2;
                        }
                        let (out, peer) = (out.clone(), self.peer.weak());
                        tokio::spawn(async move {
                            let decision = match out.ask(ask).await {
                                Choice::Once => "accept",
                                Choice::Always => "acceptForSession",
                                Choice::Deny => "decline",
                            };
                            peer.answer(id, json!({"decision": decision}));
                        });
                    }
                    None => self.peer.refuse(id, &said.method),
                }
                continue;
            }
            match said.method.as_str() {
                "turn/started" => *self.turn.lock().unwrap() = said.params["turn"]["id"].as_str().map(str::to_string),
                "turn/completed" => {
                    let turn = &said.params["turn"];
                    let current = self.turn.lock().unwrap().clone();
                    if current.is_some() && current.as_deref() != turn["id"].as_str() {
                        continue;
                    }
                    self.turn.lock().unwrap().take();
                    return match turn["status"].as_str() {
                        Some("failed") => Err(turn["error"]["message"]
                            .as_str()
                            .map(str::to_string)
                            .or(failed)
                            .unwrap_or_else(|| tr("Codex misslyckades", "Codex failed").into())),
                        _ => Ok(()),
                    };
                }
                "error" => {
                    let why = said.params["error"]["message"].as_str().unwrap_or("error").to_string();
                    if said.params["willRetry"] == true {
                        out.send(Event::Notice(format!("{} ({why})", tr("försöker igen", "trying again"))));
                    } else {
                        failed = Some(why);
                    }
                }
                method => hears.note(method, &said.params),
            }
        }
    }
}

struct Hears<'a> {
    out: &'a Out,
    reasons: usize,
    /// Changes to files that have begun: a question about one says only its id.
    changes: HashMap<String, Value>,
}

impl Hears<'_> {
    fn note(&mut self, method: &str, p: &Value) {
        let text = |k: &str| p[k].as_str().unwrap_or_default().to_string();
        match method {
            "item/agentMessage/delta" => self.out.send(Event::Text(text("delta"))),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => self.out.send(Event::Thinking(text("delta"))),
            "item/reasoning/summaryPartAdded" => {
                self.reasons += 1;
                if self.reasons > 1 {
                    self.out.send(Event::Thinking("\n\n".into()));
                }
            }
            "item/commandExecution/outputDelta" => self.out.send(Event::ToolOutput { id: text("itemId"), text: text("delta") }),
            "item/started" => {
                if p["item"]["type"] == "agentMessage" {
                    // The next message is a new paragraph.
                    self.out.send(Event::Text(String::new()));
                }
                if p["item"]["type"] == "fileChange" {
                    self.changes.insert(p["item"]["id"].as_str().unwrap_or_default().into(), p["item"].clone());
                }
                if let Some(t) = tool(&p["item"]) {
                    self.out.send(Event::ToolStart(t));
                }
            }
            "item/completed" => {
                let item = &p["item"];
                if let Some(t) = tool(item) {
                    let (ok, output, diff) = ended(item);
                    self.out.send(Event::ToolEnd { id: t.id, ok, output, diff });
                }
            }
            "turn/plan/updated" => {
                let step = |s: &Value| Step {
                    text: s["step"].as_str().unwrap_or_default().into(),
                    status: match s["status"].as_str() {
                        Some("inProgress") => StepStatus::Doing,
                        Some("completed") => StepStatus::Done,
                        _ => StepStatus::Todo,
                    },
                };
                self.out.send(Event::Plan(p["plan"].as_array().into_iter().flatten().map(step).collect()));
            }
            "thread/tokenUsage/updated" => {
                let last = &p["tokenUsage"]["last"];
                let n = |k: &str| last[k].as_u64().unwrap_or(0);
                let usage = Usage { input: n("inputTokens"), cached: n("cachedInputTokens"), written: 0, output: n("outputTokens") };
                let window = p["tokenUsage"]["modelContextWindow"].as_u64();
                self.out.send(Event::Usage { usage, window, cost: None, side: false });
            }
            "warning" | "deprecationNotice" | "configWarning" => {
                let said = [text("message"), text("summary")].concat();
                if !said.is_empty() {
                    self.out.send(Event::Notice(said));
                }
            }
            _ => {}
        }
    }
}

/// /bin/bash -lc 'cargo test' -> cargo test
fn bare(command: &str) -> String {
    let Some((shell, rest)) = command.split_once(" -lc ").or_else(|| command.split_once(" -c ")) else { return command.into() };
    if !shell.ends_with("sh") {
        return command.into();
    }
    let rest = rest.trim();
    for q in ['\'', '"'] {
        if let Some(inner) = rest.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner.replace("'\\''", "'").replace("\\\"", "\"");
        }
    }
    rest.into()
}

fn first_line(s: &str) -> String {
    s.trim().lines().next().unwrap_or_default().chars().take(300).collect()
}

fn tool(item: &Value) -> Option<Tool> {
    let text = |k: &str| item[k].as_str().unwrap_or_default().to_string();
    let (name, kind, title) = match item["type"].as_str()? {
        "commandExecution" => ("shell".to_string(), Kind::Run, first_line(&bare(&text("command")))),
        "fileChange" => {
            let paths = item["changes"].as_array().into_iter().flatten().filter_map(|c| c["path"].as_str());
            let paths: Vec<String> = paths.map(|p| crate::paths::short(std::path::Path::new(p))).collect();
            ("edit".to_string(), Kind::Edit, paths.join(", "))
        }
        "mcpToolCall" => (format!("{} · {}", text("server"), text("tool")), Kind::Other, first_line(&item["arguments"].to_string())),
        "webSearch" => ("web_search".to_string(), Kind::Web, text("query")),
        "imageView" => ("image".to_string(), Kind::Read, text("path")),
        "collabAgentToolCall" => ("agent".to_string(), Kind::Agent, first_line(&text("prompt"))),
        _ => return None,
    };
    Some(Tool { id: text("id"), name, kind, title })
}

fn ended(item: &Value) -> (bool, String, Option<String>) {
    let ok = !matches!(item["status"].as_str(), Some("failed" | "declined"));
    match item["type"].as_str() {
        Some("commandExecution") => {
            let mut output = item["aggregatedOutput"].as_str().unwrap_or_default().to_string();
            let code = item["exitCode"].as_i64().unwrap_or(0);
            if code != 0 {
                output = format!("{}\n(exit status {code})", output.trim_end());
            }
            (ok && code == 0, output, None)
        }
        Some("fileChange") => {
            let one = |c: &Value| {
                let diff = c["diff"].as_str().unwrap_or_default();
                // New files come as they are, not as a diff.
                let diff = match c["kind"]["type"].as_str() {
                    Some("add") => diff.lines().map(|l| format!("+{l}\n")).collect(),
                    Some("delete") => diff.lines().map(|l| format!("-{l}\n")).collect(),
                    _ => diff.to_string(),
                };
                format!("# {}\n{diff}", crate::paths::short(std::path::Path::new(c["path"].as_str().unwrap_or_default())))
            };
            let diff: Vec<String> = item["changes"].as_array().into_iter().flatten().map(one).collect();
            (ok, String::new(), Some(diff.join("\n")))
        }
        Some("mcpToolCall") => {
            let content = item["result"]["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str());
            let text = content.collect::<Vec<_>>().join("\n");
            let error = item["error"]["message"].as_str().unwrap_or_default();
            (ok, if text.is_empty() { error.into() } else { text }, None)
        }
        _ => (ok, String::new(), None),
    }
}

fn question(method: &str, p: &Value) -> Option<Ask> {
    let id = p["approvalId"].as_str().or(p["itemId"].as_str())?.to_string();
    let reason = p["reason"].as_str().unwrap_or_default();
    let whole = |what: String| if reason.is_empty() { what } else { format!("{what}\n\n{reason}") };
    let (tool, detail) = match method {
        "item/commandExecution/requestApproval" => {
            let command = bare(p["command"].as_str().unwrap_or_default());
            let tool = Tool { id: id.clone(), name: "shell".into(), kind: Kind::Run, title: first_line(&command) };
            (tool, whole(command))
        }
        "item/fileChange/requestApproval" => {
            let title = p["grantRoot"].as_str().unwrap_or(tr("ändra filer", "change files")).to_string();
            (Tool { id: id.clone(), name: "edit".into(), kind: Kind::Edit, title: title.clone() }, whole(title))
        }
        _ => return None,
    };
    Some(Ask { id, tool, detail, diff: None, always: Some(tr("det här samtalet", "this conversation").into()), rule: None })
}

pub async fn models() -> Result<Vec<Model>, String> {
    let (peer, _heard) = connect().await?;
    let list = peer.ask_soon("model/list", json!({}), SOON).await?;
    Ok(listed(&list))
}

fn listed(list: &Value) -> Vec<Model> {
    let one = |m: &Value| {
        let id = m["model"].as_str().or(m["id"].as_str())?;
        Some(Model { id: id.into(), name: m["displayName"].as_str().unwrap_or(id).into(), images: true, ..Default::default() })
    };
    list["data"].as_array().into_iter().flatten().filter(|m| m["hidden"] != true).filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_without_their_shell() {
        assert_eq!(bare("/bin/bash -lc 'cargo test'"), "cargo test");
        assert_eq!(bare(r#"bash -lc "echo \"a\"""#), "echo \"a\"");
        assert_eq!(bare("ls -c x"), "ls -c x");
    }

    #[test]
    fn items() {
        let run = json!({"type": "commandExecution", "id": "i", "command": "bash -lc ls", "aggregatedOutput": "a\n", "exitCode": 1, "status": "failed"});
        assert_eq!(tool(&run).unwrap().title, "ls");
        assert_eq!(ended(&run), (false, "a\n(exit status 1)".into(), None));
        let add = json!({"type": "fileChange", "id": "i", "status": "completed", "changes": [{"path": "/x/a", "kind": {"type": "add"}, "diff": "rad\n"}]});
        assert_eq!(ended(&add).2.unwrap(), "# /x/a\n+rad\n");
        assert!(tool(&json!({"type": "agentMessage", "id": "i"})).is_none());
    }

    #[test]
    fn a_question() {
        let a = question("item/commandExecution/requestApproval", &json!({"itemId": "i", "command": "bash -lc 'rm x'", "reason": "vill"})).unwrap();
        assert_eq!((a.id.as_str(), a.detail.as_str()), ("i", "rm x\n\nvill"));
        assert!(question("item/tool/requestUserInput", &json!({"itemId": "i"})).is_none());
    }
}
