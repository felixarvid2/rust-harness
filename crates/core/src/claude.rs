//! Claude Code, as Anthropic ships it, run as a program of its own for each
//! prompt. It signs in by itself: Loriner never sees its tokens. What is spoken
//! is its documented stream of JSON lines.

use std::{collections::HashMap, process::Stdio};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
};

use crate::{
    accounts::{self, Account},
    bots,
    engine::{Out, Prompt},
    event::{Ask, Choice, Event, Kind, Step, StepStatus, Tool, Usage},
    models::Model,
    permission::Mode,
    tools::Family,
    words::tr,
};

pub struct Claude;

/// The program, set to speak JSON.
fn command(cwd: &std::path::Path) -> Result<Command, String> {
    let mut c = Command::new(accounts::program(Account::Claude)?);
    c.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    // Signed in with an account: a key left in the environment would be
    // charged instead of it.
    if accounts::claude_signed_in() {
        c.env_remove("ANTHROPIC_API_KEY").env_remove("ANTHROPIC_AUTH_TOKEN");
    }
    Ok(c)
}

impl Claude {
    pub async fn prompt(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        let mut c = command(&p.cwd)?;
        c.args(["--include-partial-messages", "--permission-prompt-tool", "stdio", "--permission-mode"]).arg(match p.mode {
            Mode::Ask => "default",
            Mode::Edits => "acceptEdits",
            Mode::Auto => "bypassPermissions",
            Mode::Plan => "plan",
        });
        // Questions with choices have no place in our window: it asks in words.
        c.args(["--disallowedTools", "AskUserQuestion"]);
        if !p.choice.model.is_empty() {
            c.args(["--model", &p.choice.model]);
        }
        if let Some(e) = p.choice.effort.word() {
            c.args(["--effort", e]);
        }
        if let Some(n) = &p.native {
            c.args(["--resume", n]);
        }
        if let Some((command, args)) = p.work.as_ref().and_then(bots::serve::command) {
            let name = bots::serve::NAME;
            let servers = json!({"mcpServers": {name: {"command": command, "args": args}}});
            // Its own tools: they only touch its own files, so they are not asked about.
            c.args(["--mcp-config", &servers.to_string(), "--allowedTools", &format!("mcp__{name}")]);
        }
        let mut child = c.spawn().map_err(|e| format!("claude: {e}"))?;
        let _family = child.id().map(|id| Family(id as i32));
        let mut stdin = child.stdin.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let errors = tokio::spawn(async move {
            let mut text = Vec::new();
            let _ = (&mut stderr).take(64 << 10).read_to_end(&mut text).await;
            String::from_utf8_lossy(&text).into_owned()
        });

        let mut content: Vec<Value> = p
            .images
            .iter()
            .map(|i| json!({"type": "image", "source": {"type": "base64", "media_type": i.media, "data": i.base64}}))
            .collect();
        content.push(json!({"type": "text", "text": p.whole()}));
        post(&mut stdin, &json!({"type": "user", "message": {"role": "user", "content": content}})).await?;

        let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        let mut hears = Hears { out, tools: HashMap::new(), todos: Vec::new(), input: Usage::default(), pays: false };
        let (answers, mut answered) = tokio::sync::mpsc::unbounded_channel::<Value>();
        loop {
            tokio::select! {
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
                    let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                    if v["type"] == "control_request" {
                        // The answer may take its time, and there may be several.
                        let (out, answers, ask) = (out.clone(), answers.clone(), hears.question(&v));
                        tokio::spawn(async move {
                            let _ = answers.send(reply(&out, &v, ask).await);
                        });
                    } else if v["type"] == "control_cancel_request" {
                        out.forget(v["request_id"].as_str().unwrap_or_default());
                    } else if let Some(end) = hears.line(&v) {
                        // Closing its input lets it put things in order.
                        drop(stdin);
                        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await;
                        return end;
                    }
                }
                Some(a) = answered.recv() => post(&mut stdin, &a).await?,
            }
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        let errors = errors.await.unwrap_or_default();
        let why = errors.trim().lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        Err(if why.is_empty() { format!("claude: {status}") } else { why })
    }
}

async fn post(stdin: &mut ChildStdin, v: &Value) -> Result<(), String> {
    let gone = |_| tr("Claude Code avslutades", "Claude Code ended").to_string();
    stdin.write_all(format!("{v}\n").as_bytes()).await.map_err(gone)?;
    stdin.flush().await.map_err(gone)
}

/// Ask the user, and put the answer the way Claude Code wants it.
async fn reply(out: &Out, v: &Value, ask: Ask) -> Value {
    let request = &v["request"];
    let answer = if request["subtype"] != "can_use_tool" {
        return json!({"type": "control_response", "response": {"subtype": "error", "request_id": v["request_id"], "error": "not supported"}});
    } else {
        match out.ask(ask).await {
            Choice::Once => json!({"behavior": "allow", "updatedInput": request["input"]}),
            Choice::Always => json!({"behavior": "allow", "updatedInput": request["input"],
                "updatedPermissions": for_now(&request["permission_suggestions"])}),
            Choice::Deny => json!({"behavior": "deny", "message": "The user said no to this. Ask what they want instead."}),
        }
    };
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": v["request_id"], "response": answer}})
}

/// The suggested rules, for this conversation only.
fn for_now(suggestions: &Value) -> Value {
    let mut s = suggestions.as_array().cloned().unwrap_or_default();
    for one in &mut s {
        one["destination"] = json!("session");
    }
    json!(s)
}

struct Hears<'a> {
    out: &'a Out,
    tools: HashMap<String, String>,
    todos: Vec<Step>,
    input: Usage,
    /// Pays by the token, not by the month.
    pays: bool,
}

impl Hears<'_> {
    /// Some: it is over.
    fn line(&mut self, v: &Value) -> Option<Result<(), String>> {
        // What a helper does is seen on the call that started it.
        let helper = v["parent_tool_use_id"].as_str();
        match v["type"].as_str()? {
            "system" => match v["subtype"].as_str() {
                Some("init") => {
                    self.pays = !matches!(v["apiKeySource"].as_str(), None | Some("none"));
                    self.out.send(Event::Native(v["session_id"].as_str()?.into()));
                }
                Some("api_retry") => {
                    let why = v["error"].as_str().unwrap_or("api");
                    self.out.send(Event::Notice(format!("{} ({why})", tr("försöker igen", "trying again"))));
                }
                Some("compact_boundary") => {
                    self.out.send(Event::Notice(tr("samtalet sammanfattades", "the conversation was summed up").into()));
                }
                _ => {}
            },
            "stream_event" if helper.is_none() => self.stream(&v["event"]),
            "assistant" => {
                for c in v["message"]["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "tool_use") {
                    let tool = tool(c["id"].as_str().unwrap_or_default(), c["name"].as_str().unwrap_or_default(), &c["input"]);
                    match helper {
                        Some(h) => self.out.send(Event::ToolOutput { id: h.into(), text: format!("{}  {}\n", tool.name, tool.title) }),
                        None => self.call(tool, &c["input"]),
                    }
                }
            }
            "user" if helper.is_none() => {
                for c in v["message"]["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "tool_result") {
                    let id = c["tool_use_id"].as_str().unwrap_or_default();
                    if self.tools.remove(id).is_some() {
                        self.out.send(Event::ToolEnd {
                            id: id.into(),
                            ok: c["is_error"] != true,
                            output: words(&c["content"]),
                            diff: patch(&v["tool_use_result"]),
                        });
                    }
                }
            }
            "result" => {
                let window = v["modelUsage"].as_object().and_then(|m| m.values().filter_map(|u| u["contextWindow"].as_u64()).max());
                let cost = v["total_cost_usd"].as_f64().filter(|_| self.pays);
                self.out.send(Event::Usage { usage: Usage::default(), window, cost, side: true });
                if v["is_error"] != true {
                    return Some(Ok(()));
                }
                let said = v["result"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
                let said = said.or_else(|| Some(v["errors"].as_array()?.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")));
                return Some(Err(said.filter(|s| !s.is_empty()).unwrap_or_else(|| v["subtype"].as_str().unwrap_or("error").into())));
            }
            _ => {}
        }
        None
    }

    fn stream(&mut self, e: &Value) {
        let count = |u: &Value, k: &str| u[k].as_u64().unwrap_or(0);
        match (e["type"].as_str(), e["delta"]["type"].as_str()) {
            (Some("message_start"), _) => {
                let u = &e["message"]["usage"];
                let (cached, written) = (count(u, "cache_read_input_tokens"), count(u, "cache_creation_input_tokens"));
                self.input = Usage { input: count(u, "input_tokens") + cached + written, cached, written, output: 0 };
            }
            (Some("message_delta"), _) => {
                let usage = Usage { output: count(&e["usage"], "output_tokens"), ..self.input };
                self.out.send(Event::Usage { usage, window: None, cost: None, side: false });
            }
            (Some("content_block_start"), _) if e["content_block"]["type"] == "tool_use" => {
                self.out.send(Event::Preparing(e["content_block"]["name"].as_str().unwrap_or_default().into()));
            }
            (_, Some("text_delta")) => self.out.send(Event::Text(e["delta"]["text"].as_str().unwrap_or_default().into())),
            (_, Some("thinking_delta")) => {
                self.out.send(Event::Thinking(e["delta"]["thinking"].as_str().unwrap_or_default().into()));
            }
            _ => {}
        }
    }

    fn call(&mut self, tool: Tool, input: &Value) {
        let status = |v: &Value| match v["status"].as_str() {
            Some("in_progress") => StepStatus::Doing,
            Some("completed") => StepStatus::Done,
            _ => StepStatus::Todo,
        };
        match tool.name.as_str() {
            "TodoWrite" => {
                let steps = input["todos"].as_array().into_iter().flatten();
                self.todos = steps.map(|t| Step { text: words(&t["content"]), status: status(t) }).collect();
            }
            // Numbered from one, in the order they are made.
            "TaskCreate" => self.todos.push(Step { text: words(&input["subject"]), status: StepStatus::Todo }),
            "TaskUpdate" => {
                let n = input["taskId"].as_str().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
                if let Some(s) = n.checked_sub(1).and_then(|n| self.todos.get_mut(n)) {
                    s.status = status(input);
                }
            }
            _ => {
                self.tools.insert(tool.id.clone(), tool.name.clone());
                return self.out.send(Event::ToolStart(tool));
            }
        }
        self.out.send(Event::Plan(self.todos.clone()));
    }

    fn question(&self, v: &Value) -> Ask {
        let r = &v["request"];
        let name = r["tool_name"].as_str().unwrap_or_default();
        let input = &r["input"];
        let tool = tool(r["tool_use_id"].as_str().unwrap_or_default(), name, input);
        let change = match name {
            "Edit" => Some((words(&input["old_string"]), words(&input["new_string"]))),
            "Write" => Some((String::new(), words(&input["content"]))),
            _ => None,
        };
        let detail = match name {
            "Bash" => words(&input["command"]),
            "ExitPlanMode" => words(&input["plan"]),
            _ if change.is_some() => tool.title.clone(),
            _ => serde_json::to_string_pretty(input).unwrap_or_default(),
        };
        let suggested = r["permission_suggestions"].as_array().filter(|s| !s.is_empty());
        Ask {
            id: v["request_id"].as_str().unwrap_or_default().into(),
            tool,
            detail,
            diff: change.map(|(before, after)| {
                crate::tools::diff(&crate::event::Change { path: String::new(), before: Some(before), after, gone: false })
            }),
            always: suggested.map(|s| meant(s)),
            rule: None,
        }
    }
}

/// What the suggested rules would let through.
fn meant(suggestions: &[Value]) -> String {
    let one = |s: &Value| match s["type"].as_str() {
        Some("setMode") => tr("ändringar i mappen", "edits in the folder").to_string(),
        Some("addDirectories") => words(&s["directories"]),
        _ => {
            let rule = |r: &Value| words(&r["ruleContent"]).trim().to_string();
            let rules = s["rules"].as_array().into_iter().flatten();
            rules.map(|r| if rule(r).is_empty() { words(&r["toolName"]) } else { rule(r) }).collect::<Vec<_>>().join(", ")
        }
    };
    suggestions.iter().map(one).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
}

fn tool(id: &str, name: &str, input: &Value) -> Tool {
    let (kind, key) = match name {
        "Bash" | "BashOutput" | "KillShell" => (Kind::Run, "command"),
        "Read" | "NotebookRead" => (Kind::Read, "file_path"),
        "Edit" | "Write" | "MultiEdit" => (Kind::Edit, "file_path"),
        "NotebookEdit" => (Kind::Edit, "notebook_path"),
        "Grep" | "Glob" => (Kind::Search, "pattern"),
        "WebFetch" => (Kind::Web, "url"),
        "WebSearch" => (Kind::Web, "query"),
        "Task" | "Agent" => (Kind::Agent, "description"),
        _ => (Kind::Other, ""),
    };
    let title = input[key].as_str().map(str::to_string).unwrap_or_else(|| {
        let values = input.as_object().into_iter().flat_map(|o| o.values());
        values.filter_map(Value::as_str).collect::<Vec<_>>().join("  ")
    });
    let mut title = title.trim().lines().next().unwrap_or_default().to_string();
    if kind == Kind::Read || kind == Kind::Edit {
        title = crate::paths::short(std::path::Path::new(&title));
    }
    if let Some((i, _)) = title.char_indices().nth(300) {
        title.truncate(i);
    }
    Tool { id: id.into(), name: name.into(), kind, title }
}

/// Text that may be a string, a list of strings or a list of blocks.
fn words(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            let one = |v: &Value| v.as_str().or_else(|| v["text"].as_str()).map(str::to_string);
            a.iter().filter_map(one).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

/// The change that Claude Code made to a file, as a unified diff.
fn patch(result: &Value) -> Option<String> {
    let mut out = String::new();
    for h in result["structuredPatch"].as_array()? {
        out.push_str(&format!("@@ -{},{} +{},{} @@\n", h["oldStart"], h["oldLines"], h["newStart"], h["newLines"]));
        for l in h["lines"].as_array()?.iter().filter_map(Value::as_str) {
            out.push_str(l);
            out.push('\n');
        }
    }
    if out.is_empty() {
        // A new file has no patch.
        let content = result["content"].as_str().filter(|_| result["type"] == "create")?;
        return Some(crate::tools::diff(&crate::event::Change { path: String::new(), before: None, after: content.into(), gone: false }));
    }
    Some(out)
}

/// Which models this account may use, by Claude Code's own word.
pub async fn models() -> Result<Vec<Model>, String> {
    let mut child = command(&crate::paths::home())?.spawn().map_err(|e| format!("claude: {e}"))?;
    let _family = child.id().map(|id| Family(id as i32));
    let mut stdin = child.stdin.take().expect("piped");
    post(&mut stdin, &json!({"type": "control_request", "request_id": "m", "request": {"subtype": "initialize"}})).await?;
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let look = async {
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if v["type"] == "control_response" {
                return listed(&v["response"]["response"]["models"]);
            }
        }
        Vec::new()
    };
    let models = tokio::time::timeout(std::time::Duration::from_secs(30), look).await.unwrap_or_default();
    if models.is_empty() { Err(tr("Claude Code gav ingen modellista", "Claude Code gave no list of models").into()) } else { Ok(models) }
}

fn listed(models: &Value) -> Vec<Model> {
    let one = |m: &Value| {
        let id = m["value"].as_str()?;
        // "Opus 5.6 · For complex work"
        let name = m["description"].as_str().and_then(|d| d.split(" · ").next()).filter(|n| n.len() < 40);
        let name = name.or(m["displayName"].as_str()).unwrap_or(id);
        Some(Model { id: id.into(), name: name.into(), images: true, ..Default::default() })
    };
    // "default" is what an empty choice means already.
    models.as_array().into_iter().flatten().filter(|m| m["value"] != "default").filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    fn hear(lines: &[Value]) -> (Vec<Event>, Option<Result<(), String>>) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = Out::new(tx);
        let mut h = Hears { out: &out, tools: HashMap::new(), todos: vec![], input: Usage::default(), pays: false };
        let end = lines.iter().filter_map(|l| h.line(l)).next();
        let mut got = Vec::new();
        while let Ok(e) = rx.try_recv() {
            got.push(e);
        }
        (got, end)
    }

    #[test]
    fn a_whole_turn() {
        let (got, end) = hear(&[
            json!({"type": "system", "subtype": "init", "session_id": "s1", "apiKeySource": "none"}),
            json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "Hej"}}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": "ls\npwd"}}]}}),
            json!({"type": "assistant", "parent_tool_use_id": "t", "message": {"content": [{"type": "tool_use", "id": "u", "name": "Read", "input": {"file_path": "/x"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": [{"type": "text", "text": "a"}]}]}}),
            json!({"type": "result", "is_error": false, "total_cost_usd": 1.0, "modelUsage": {"m": {"contextWindow": 1000}}}),
        ]);
        assert_eq!(end, Some(Ok(())));
        assert_eq!(got[..2], [Event::Native("s1".into()), Event::Text("Hej".into())]);
        assert!(matches!(&got[2], Event::ToolStart(t) if t.title == "ls" && t.kind == Kind::Run));
        assert_eq!(got[3], Event::ToolOutput { id: "t".into(), text: "Read  /x\n".into() });
        assert_eq!(got[4], Event::ToolEnd { id: "t".into(), ok: true, output: "a".into(), diff: None });
        assert!(matches!(got[5], Event::Usage { window: Some(1000), cost: None, .. }));
    }

    #[test]
    fn errors_and_plans() {
        let (_, end) = hear(&[json!({"type": "result", "is_error": true, "result": "Invalid API key"})]);
        assert_eq!(end, Some(Err("Invalid API key".into())));
        let call = |name: &str, input: Value| json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t", "name": name, "input": input}]}});
        let (got, _) = hear(&[call("TaskCreate", json!({"subject": "A"})), call("TaskUpdate", json!({"taskId": "1", "status": "completed"}))]);
        assert_eq!(got[1], Event::Plan(vec![Step { text: "A".into(), status: StepStatus::Done }]));
    }

    #[test]
    fn always_is_for_this_conversation() {
        let s = json!([{"type": "addRules", "destination": "localSettings", "rules": [{"toolName": "Bash", "ruleContent": "ls:*"}]}]);
        assert_eq!(for_now(&s)[0]["destination"], "session");
        assert_eq!(meant(s.as_array().unwrap()), "ls:*");
    }

    #[test]
    fn a_change_to_a_file() {
        let r = json!({"structuredPatch": [{"oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1, "lines": ["-a", "+b"]}]});
        assert_eq!(patch(&r).unwrap(), "@@ -1,1 +1,1 @@\n-a\n+b\n");
        assert_eq!(patch(&json!({"stdout": "x"})), None);
    }
}
