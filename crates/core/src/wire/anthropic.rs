//! Anthropic's messages. Thoughts go back exactly as they came, and what is
//! read again is taken from the cache.

use std::collections::BTreeMap;

use super::*;

pub fn body(r: &Request<'_>) -> Value {
    let keep = json!({"type": "ephemeral"});
    let mut messages: Vec<Value> = Vec::new();
    for m in r.msgs {
        let content: Vec<Value> = m.parts.iter().filter_map(|p| part(r, m, p)).collect();
        if content.is_empty() {
            continue;
        }
        let role = if m.role == Role::User { "user" } else { "assistant" };
        // Two in a row from the same side are one message here.
        match messages.last_mut() {
            Some(last) if last["role"] == role => {
                last["content"].as_array_mut().expect("a list").extend(content);
            }
            _ => messages.push(json!({"role": role, "content": content})),
        }
    }
    // The end of this question and of the one before it.
    for m in messages.iter_mut().rev().filter(|m| m["role"] == "user").take(2) {
        if let Some(last) = m["content"].as_array_mut().and_then(|c| c.last_mut()) {
            last["cache_control"] = keep.clone();
        }
    }
    let mut body = object([
        ("model", json!(r.model)),
        ("max_tokens", json!(r.output.unwrap_or(32_000).min(64_000))),
        ("stream", json!(true)),
        ("system", json!([{"type": "text", "text": r.system, "cache_control": keep}])),
        ("messages", json!(messages)),
    ]);
    if !r.tools.is_empty() {
        let tool = |t: &Spec| json!({"name": t.name, "description": t.description, "input_schema": t.schema});
        body.insert("tools".into(), r.tools.iter().map(tool).collect());
    }
    if adapts(r.model) {
        body.insert("thinking".into(), json!({"type": "adaptive", "display": "summarized"}));
        if let Some(e) = r.effort.word() {
            body.insert("output_config".into(), json!({"effort": e}));
        }
    }
    Value::Object(body)
}

/// Claude 4.6 and later decide themselves how much to think. Earlier ones and
/// other makers' models get no such setting.
fn adapts(model: &str) -> bool {
    let name = model.rsplit('/').next().unwrap_or(model);
    let Some(rest) = name.strip_prefix("claude-") else { return false };
    let numbers: Vec<u32> = rest.split(['-', '.']).filter_map(|p| p.parse().ok()).collect();
    match numbers[..] {
        [major, minor, ..] if minor < 100 => (major, minor) >= (4, 6),
        [major, ..] => major >= 5 && major < 100,
        [] => false,
    }
}

/// Only letters, digits, - and _ are let through.
fn clean(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

fn part(r: &Request<'_>, m: &Msg, p: &Part) -> Option<Value> {
    Some(match p {
        Part::Text(t) if t.trim().is_empty() => return None,
        Part::Text(t) => json!({"type": "text", "text": t}),
        Part::Image(i) => json!({"type": "image",
            "source": {"type": "base64", "media_type": i.media, "data": i.base64}}),
        Part::Thinking { text, signature: Some(s), .. } if r.own(m) => {
            json!({"type": "thinking", "thinking": text, "signature": s})
        }
        Part::Raw(v) if r.own(m) => v.clone(),
        Part::Thinking { .. } | Part::Raw(_) => return None,
        Part::Call { id, name, args, .. } => {
            json!({"type": "tool_use", "id": clean(id), "name": name, "input": args})
        }
        Part::Result { id, text, failed, .. } => {
            json!({"type": "tool_result", "tool_use_id": clean(id), "content": text, "is_error": failed})
        }
    })
}

enum Block {
    Text(String),
    Thinking { text: String, signature: String },
    Call { id: String, name: String, args: String },
    Raw(Value),
}

#[derive(Default)]
pub struct Reader {
    blocks: BTreeMap<u64, Block>,
    usage: Usage,
    stop: Option<Stop>,
}

impl Reader {
    fn count(&mut self, u: &Value) {
        let (read, written) = (num(u, "/cache_read_input_tokens"), num(u, "/cache_creation_input_tokens"));
        let input = num(u, "/input_tokens") + read + written;
        // The last event may repeat the input, or leave it out.
        if input > 0 {
            self.usage = Usage { input, cached: read, written, ..self.usage };
        }
        self.usage.output = self.usage.output.max(num(u, "/output_tokens"));
    }
}

impl Read for Reader {
    fn event(&mut self, e: &Value, on: &mut On<'_>) -> Result<(), String> {
        let index = num(e, "/index");
        match text_of(e, "type") {
            "message_start" => self.count(&e["message"]["usage"]),
            "content_block_start" => {
                let b = &e["content_block"];
                let block = match text_of(b, "type") {
                    "text" => Block::Text(text_of(b, "text").into()),
                    "thinking" => Block::Thinking {
                        text: text_of(b, "thinking").into(),
                        signature: text_of(b, "signature").into(),
                    },
                    "tool_use" => {
                        on(Delta::Call(text_of(b, "name").into()));
                        let whole = b.get("input").filter(|i| i.as_object().is_some_and(|o| !o.is_empty()));
                        Block::Call {
                            id: text_of(b, "id").into(),
                            name: text_of(b, "name").into(),
                            args: whole.map(Value::to_string).unwrap_or_default(),
                        }
                    }
                    _ => Block::Raw(b.clone()),
                };
                self.blocks.insert(index, block);
            }
            "content_block_delta" => {
                let d = &e["delta"];
                match (text_of(d, "type"), self.blocks.get_mut(&index)) {
                    ("text_delta", Some(Block::Text(t))) => {
                        t.push_str(text_of(d, "text"));
                        on(Delta::Text(text_of(d, "text").into()));
                    }
                    ("thinking_delta", Some(Block::Thinking { text, .. })) => {
                        text.push_str(text_of(d, "thinking"));
                        on(Delta::Thinking(text_of(d, "thinking").into()));
                    }
                    ("signature_delta", Some(Block::Thinking { signature, .. })) => {
                        signature.push_str(text_of(d, "signature"));
                    }
                    ("input_json_delta", Some(Block::Call { args, .. })) => {
                        args.push_str(text_of(d, "partial_json"));
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                self.count(&e["usage"]);
                self.stop = Some(match e.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    Some("tool_use") => Stop::Tools,
                    Some("max_tokens" | "model_context_window_exceeded") => Stop::Length,
                    Some("refusal") => Stop::Refused(
                        e.pointer("/delta/stop_details/explanation").and_then(Value::as_str).unwrap_or_default().into(),
                    ),
                    _ => Stop::End,
                });
            }
            "error" => return Err(error_in(e).unwrap_or_else(|| trouble().into())),
            _ => {}
        }
        Ok(())
    }

    fn end(self: Box<Self>) -> Option<(Vec<Part>, Usage, Stop)> {
        let stop = self.stop?;
        let parts = self.blocks.into_values().map(|b| match b {
            Block::Text(t) => Part::Text(t),
            Block::Thinking { text, signature } => {
                Part::Thinking { text, signature: Some(signature), field: None }
            }
            Block::Call { id, name, args } => Part::Call { id, name, args: arguments(&args), signature: None },
            Block::Raw(v) => Part::Raw(v),
        });
        Some((parts.collect(), self.usage, stop))
    }
}

#[cfg(test)]
mod tests {
    use super::adapts;

    #[test]
    fn who_decides_how_much_to_think() {
        for yes in ["claude-opus-5-6", "claude-sonnet-4-6", "claude-opus-4-8", "claude-fable-5", "anthropic/claude-opus-5.6"] {
            assert!(adapts(yes), "{yes}");
        }
        for no in ["claude-haiku-4-5", "claude-haiku-4-5-20251001", "claude-opus-4-20250514", "claude-3-5-haiku-20241022", "MiniMax-M4"] {
            assert!(!adapts(no), "{no}");
        }
    }
}
