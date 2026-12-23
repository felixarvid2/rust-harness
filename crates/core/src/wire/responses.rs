//! OpenAI's responses. Nothing is stored at OpenAI: the model's thoughts come
//! back sealed and are sent along the next time.

use super::*;

pub fn body(r: &Request<'_>) -> Value {
    let mut input = Vec::new();
    for m in r.msgs {
        let mut content = Vec::new();
        let mut phase = None;
        for p in &m.parts {
            let user = m.role == Role::User;
            match p {
                Part::Text(t) => {
                    content.push(json!({"type": if user { "input_text" } else { "output_text" }, "text": t}));
                }
                Part::Image(i) => content.push(json!({"type": "input_image", "image_url": data_url(i)})),
                // Whether the words after it were said on the way or at the end.
                Part::Raw(v) if r.own(m) && v["type"] == PHASE => {
                    flush(&mut input, m.role, &mut content, &mut phase);
                    phase = Some(v["phase"].clone());
                }
                Part::Raw(v) if r.own(m) => {
                    flush(&mut input, m.role, &mut content, &mut phase);
                    input.push(v.clone());
                }
                Part::Raw(_) | Part::Thinking { .. } => {}
                Part::Call { id, name, args, .. } => {
                    flush(&mut input, m.role, &mut content, &mut phase);
                    input.push(json!({"type": "function_call", "call_id": id, "name": name,
                        "arguments": args.to_string()}));
                }
                Part::Result { id, text, .. } => {
                    input.push(json!({"type": "function_call_output", "call_id": id, "output": text}));
                }
            }
        }
        flush(&mut input, m.role, &mut content, &mut phase);
    }
    let mut body = object([
        ("model", json!(r.model)),
        ("instructions", json!(r.system)),
        ("input", json!(input)),
        ("stream", json!(true)),
        ("store", json!(false)),
    ]);
    if !r.tools.is_empty() {
        let tool = |t: &Spec| {
            json!({"type": "function", "name": t.name, "description": t.description,
                "parameters": t.schema, "strict": false})
        };
        body.insert("tools".into(), r.tools.iter().map(tool).collect());
    }
    if thinks(r.model) {
        let mut reasoning = json!({"summary": "auto"});
        if let Some(e) = r.effort.word() {
            reasoning["effort"] = json!(e);
        }
        body.insert("reasoning".into(), reasoning);
        body.insert("include".into(), json!(["reasoning.encrypted_content"]));
    }
    Value::Object(body)
}

/// Our own mark, before the words that it is about.
const PHASE: &str = "loriner_phase";

fn flush(input: &mut Vec<Value>, role: Role, content: &mut Vec<Value>, phase: &mut Option<Value>) {
    if !content.is_empty() {
        let role = if role == Role::User { "user" } else { "assistant" };
        let mut message = json!({"type": "message", "role": role, "content": std::mem::take(content)});
        // Without it the model may take what it said on the way for its answer.
        if let Some(p) = phase.take() {
            message["phase"] = p;
        }
        input.push(message);
    }
}

fn thinks(model: &str) -> bool {
    let name = model.rsplit('/').next().unwrap_or(model);
    let old = ["gpt-3", "gpt-4", "chatgpt"].iter().any(|p| name.starts_with(p));
    !old && (name.starts_with("gpt-") || name.starts_with("o3") || name.starts_with("o4") || name.starts_with("codex"))
}

#[derive(Default)]
pub struct Reader {
    parts: Vec<Part>,
    usage: Usage,
    stop: Option<Stop>,
}

impl Read for Reader {
    fn event(&mut self, e: &Value, on: &mut On<'_>) -> Result<(), String> {
        match text_of(e, "type") {
            "response.output_text.delta" => on(Delta::Text(text_of(e, "delta").into())),
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                on(Delta::Thinking(text_of(e, "delta").into()));
            }
            "response.reasoning_summary_part.added" if num(e, "/summary_index") > 0 => {
                on(Delta::Thinking("\n\n".into()));
            }
            "response.output_item.added" if e["item"]["type"] == "function_call" => {
                on(Delta::Call(text_of(&e["item"], "name").into()));
            }
            // The whole item again, once it is complete.
            "response.output_item.done" => {
                let item = &e["item"];
                match text_of(item, "type") {
                    "message" => {
                        if item["phase"].is_string() {
                            self.parts.push(Part::Raw(json!({"type": PHASE, "phase": item["phase"]})));
                        }
                        for c in item["content"].as_array().into_iter().flatten() {
                            let text = [text_of(c, "text"), text_of(c, "refusal")].concat();
                            self.parts.push(Part::Text(text));
                        }
                    }
                    "function_call" => self.parts.push(Part::Call {
                        id: text_of(item, "call_id").into(),
                        name: text_of(item, "name").into(),
                        args: arguments(text_of(item, "arguments")),
                        signature: None,
                    }),
                    "reasoning" if item["encrypted_content"].is_string() => {
                        self.parts.push(Part::Raw(json!({"type": "reasoning", "summary": item["summary"],
                            "encrypted_content": item["encrypted_content"]})));
                    }
                    _ => {}
                }
            }
            "response.completed" | "response.incomplete" => {
                let r = &e["response"];
                self.usage = Usage {
                    input: num(r, "/usage/input_tokens"),
                    cached: num(r, "/usage/input_tokens_details/cached_tokens"),
                    written: 0,
                    output: num(r, "/usage/output_tokens"),
                };
                let called = self.parts.iter().any(|p| matches!(p, Part::Call { .. }));
                self.stop = Some(match r.pointer("/incomplete_details/reason").and_then(Value::as_str) {
                    Some("content_filter") => Stop::Refused(String::new()),
                    Some(_) => Stop::Length,
                    None if called => Stop::Tools,
                    None => Stop::End,
                });
            }
            "response.failed" => {
                return Err(error_in(&e["response"]).unwrap_or_else(|| trouble().into()));
            }
            "error" => {
                return Err(error_in(e).unwrap_or_else(|| format!("{}: {}", trouble(), text_of(e, "message"))));
            }
            _ => {}
        }
        Ok(())
    }

    fn end(self: Box<Self>) -> Option<(Vec<Part>, Usage, Stop)> {
        Some((self.parts, self.usage, self.stop?))
    }
}
