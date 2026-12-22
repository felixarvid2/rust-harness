//! OpenAI's chat completions, with what DeepSeek and others have added.

use std::collections::BTreeMap;

use super::*;

pub fn body(r: &Request<'_>) -> Value {
    let mut messages = vec![json!({"role": "system", "content": r.system})];
    for m in r.msgs {
        match m.role {
            Role::User => user(r, m, &mut messages),
            Role::Assistant => messages.push(assistant(r, m)),
        }
    }
    let mut body = object([
        ("model", json!(r.model)),
        ("messages", json!(messages)),
        ("stream", json!(true)),
        ("stream_options", json!({"include_usage": true})),
    ]);
    if !r.tools.is_empty() {
        let tool = |t: &Spec| {
            json!({"type": "function", "function": {
                "name": t.name, "description": t.description, "parameters": t.schema}})
        };
        body.insert("tools".into(), r.tools.iter().map(tool).collect());
    }
    if let Some(e) = r.effort.word() {
        body.insert("reasoning_effort".into(), json!(e));
    }
    Value::Object(body)
}

/// Mistral takes only ids like its own.
fn id_for(r: &Request<'_>, id: &str) -> String {
    if r.provider.id != "mistral" || (id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return id.to_string();
    }
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    format!("{:016x}", h.finish())[..9].to_string()
}

fn user(r: &Request<'_>, m: &Msg, out: &mut Vec<Value>) {
    let mut content = Vec::new();
    for p in &m.parts {
        match p {
            Part::Result { id, text, .. } => {
                out.push(json!({"role": "tool", "tool_call_id": id_for(r, id), "content": text}));
            }
            Part::Text(t) => content.push(json!({"type": "text", "text": t})),
            Part::Image(i) => content.push(json!({"type": "image_url", "image_url": {"url": data_url(i)}})),
            _ => {}
        }
    }
    let only_text = content.iter().all(|c| c["type"] == "text");
    if !content.is_empty() {
        // Text alone as text: small servers know nothing else.
        let content = if only_text { json!(m.text()) } else { json!(content) };
        // Some templates want the two sides to take turns.
        if let Some(last) = out.last_mut().filter(|l| l["role"] == "user")
            && let (Some(a), Some(b)) = (last["content"].as_str(), content.as_str())
        {
            last["content"] = json!(format!("{a}\n\n{b}"));
            return;
        }
        out.push(json!({"role": "user", "content": content}));
    }
}

fn wants_thoughts(r: &Request<'_>) -> bool {
    let name = r.model.to_lowercase();
    ["deepseek", "moonshot"].contains(&r.provider.id.as_str()) || name.contains("deepseek") || name.contains("kimi")
}

fn assistant(r: &Request<'_>, m: &Msg) -> Value {
    let text = m.text();
    let mut msg = object([("role", json!("assistant"))]);
    msg.insert("content".into(), if text.is_empty() { Value::Null } else { json!(text) });
    let mut calls = Vec::new();
    for p in &m.parts {
        match p {
            Part::Call { id, name, args, signature } => {
                let mut call = json!({"id": id_for(r, id), "type": "function",
                    "function": {"name": name, "arguments": args.to_string()}});
                // Gemini behind this protocol.
                if let Some(s) = signature.as_ref().filter(|_| r.own(m)) {
                    call["extra_content"] = json!({"google": {"thought_signature": s}});
                }
                calls.push(call);
            }
            Part::Thinking { text, field: Some(f), .. } if r.own(m) => {
                msg.insert(f.clone(), json!(text));
            }
            _ => {}
        }
    }
    // DeepSeek and Kimi refuse a call without the thoughts before it, also where
    // another model made it and had none to show.
    if !calls.is_empty() && wants_thoughts(r) && !msg.contains_key("reasoning_content") && !msg.contains_key("reasoning") {
        msg.insert("reasoning_content".into(), json!(if text.is_empty() { "(no thoughts)" } else { &text }));
    }
    if !calls.is_empty() {
        msg.insert("tool_calls".into(), json!(calls));
    } else if text.is_empty() {
        msg.insert("content".into(), json!(""));
    }
    Value::Object(msg)
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    args: String,
    signature: Option<String>,
}

#[derive(Default)]
pub struct Reader {
    text: String,
    thinking: String,
    field: Option<&'static str>,
    calls: BTreeMap<u64, Call>,
    usage: Usage,
    stop: Option<Stop>,
}

impl Read for Reader {
    fn event(&mut self, e: &Value, on: &mut On<'_>) -> Result<(), String> {
        if let Some(why) = error_in(e) {
            return Err(why);
        }
        if let Some(u) = e.get("usage").or_else(|| e.pointer("/x_groq/usage")).filter(|u| u.is_object()) {
            self.usage = Usage {
                input: num(u, "/prompt_tokens"),
                cached: num(u, "/prompt_tokens_details/cached_tokens").max(num(u, "/prompt_cache_hit_tokens")),
                written: 0,
                output: num(u, "/completion_tokens"),
            };
        }
        let Some(choice) = e.pointer("/choices/0") else { return Ok(()) };
        let delta = choice.get("delta").unwrap_or(&Value::Null);
        for field in ["reasoning_content", "reasoning"] {
            let t = text_of(delta, field);
            if !t.is_empty() && self.field.is_none_or(|f| f == field) {
                self.field = Some(field);
                self.thinking.push_str(t);
                on(Delta::Thinking(t.into()));
            }
        }
        // Mistral writes its thoughts as parts of the content.
        for part in delta.get("content").and_then(Value::as_array).into_iter().flatten() {
            let t = text_of(part, "text");
            if !t.is_empty() {
                self.text.push_str(t);
                on(Delta::Text(t.into()));
            }
            for t in part.get("thinking").and_then(Value::as_array).into_iter().flatten().map(|t| text_of(t, "text")) {
                on(Delta::Thinking(t.into()));
            }
        }
        let t = text_of(delta, "content");
        if !t.is_empty() {
            self.text.push_str(t);
            on(Delta::Text(t.into()));
        }
        for (n, c) in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let index = c.get("index").and_then(Value::as_u64).unwrap_or(n as u64);
            let call = self.calls.entry(index).or_default();
            let f = c.get("function").unwrap_or(&Value::Null);
            let (id, name) = (text_of(c, "id"), text_of(f, "name"));
            if !id.is_empty() {
                call.id = id.into();
            }
            if !name.is_empty() && call.name.is_empty() {
                call.name = name.into();
                on(Delta::Call(name.into()));
            }
            match f.get("arguments") {
                Some(Value::String(s)) => call.args.push_str(s),
                // Whole at once, and not as text.
                Some(v @ Value::Object(_)) => call.args = v.to_string(),
                _ => {}
            }
            if let Some(s) = c.pointer("/extra_content/google/thought_signature").and_then(Value::as_str) {
                call.signature = Some(s.into());
            }
        }
        match choice.get("finish_reason").and_then(Value::as_str) {
            None | Some("") => {}
            Some("length") => self.stop = Some(Stop::Length),
            Some("content_filter") => self.stop = Some(Stop::Refused(String::new())),
            Some("error") => return Err(trouble().into()),
            Some(_) => self.stop = Some(Stop::End),
        }
        Ok(())
    }

    fn end(self: Box<Self>) -> Option<(Vec<Part>, Usage, Stop)> {
        let stop = self.stop?;
        let mut parts = Vec::new();
        if let Some(f) = self.field {
            parts.push(Part::Thinking { text: self.thinking, signature: None, field: Some(f.into()) });
        }
        if !self.text.is_empty() {
            parts.push(Part::Text(self.text));
        }
        let called = !self.calls.is_empty();
        parts.extend(self.calls.into_values().filter(|c| !c.name.is_empty()).map(|c| Part::Call {
            id: if c.id.is_empty() { new_id() } else { c.id },
            args: arguments(&c.args),
            name: c.name,
            signature: c.signature,
        }));
        // Not everyone says "tool_calls" when that is why it stopped.
        let stop = if called && stop == Stop::End { Stop::Tools } else { stop };
        Some((parts, self.usage, stop))
    }
}
