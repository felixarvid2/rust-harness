//! Google's generateContent. A call carries a seal of the thoughts behind it,
//! which has to come back with it.

use super::*;

pub fn body(r: &Request<'_>) -> Value {
    let mut contents: Vec<Value> = Vec::new();
    for m in r.msgs {
        let parts: Vec<Value> = m.parts.iter().filter_map(|p| part(r, m, p)).collect();
        if parts.is_empty() {
            continue;
        }
        let role = if m.role == Role::User { "user" } else { "model" };
        match contents.last_mut() {
            Some(last) if last["role"] == role => last["parts"].as_array_mut().expect("a list").extend(parts),
            _ => contents.push(json!({"role": role, "parts": parts})),
        }
    }
    let mut thinking = json!({"includeThoughts": true});
    if let Some(level) = level(r.model, r.effort) {
        thinking["thinkingLevel"] = json!(level);
    }
    let mut body = object([
        ("systemInstruction", json!({"parts": [{"text": r.system}]})),
        ("contents", json!(contents)),
        ("generationConfig", json!({"thinkingConfig": thinking})),
    ]);
    if !r.tools.is_empty() {
        let tool = |t: &Spec| json!({"name": t.name, "description": t.description, "parametersJsonSchema": t.schema});
        let all: Vec<Value> = r.tools.iter().map(tool).collect();
        body.insert("tools".into(), json!([{"functionDeclarations": all}]));
    }
    Value::Object(body)
}

/// Gemini 3 and later have levels. 2.5 counts tokens instead, and is left to
/// decide for itself.
fn level(model: &str, effort: Effort) -> Option<&'static str> {
    if model.starts_with("gemini-1") || model.starts_with("gemini-2") {
        return None;
    }
    match effort {
        Effort::Auto => None,
        Effort::Low => Some("low"),
        Effort::Medium => Some("medium"),
        Effort::High | Effort::Max => Some("high"),
    }
}

fn part(r: &Request<'_>, m: &Msg, p: &Part) -> Option<Value> {
    Some(match p {
        Part::Text(t) if t.is_empty() => return None,
        Part::Text(t) => json!({"text": t}),
        Part::Image(i) => json!({"inlineData": {"mimeType": i.media, "data": i.base64}}),
        Part::Call { name, args, signature, .. } => {
            let mut call = json!({"functionCall": {"name": name, "args": args}});
            if m.role == Role::Assistant {
                // Google's own word for a call that another model made.
                let seal = signature.as_deref().filter(|_| r.own(m)).unwrap_or("skip_thought_signature_validator");
                call["thoughtSignature"] = json!(seal);
            }
            call
        }
        Part::Result { name, text, failed, .. } => {
            let key = if *failed { "error" } else { "output" };
            json!({"functionResponse": {"name": name, "response": {key: text}}})
        }
        Part::Raw(v) if r.own(m) => v.clone(),
        Part::Raw(_) | Part::Thinking { .. } => return None,
    })
}

#[derive(Default)]
pub struct Reader {
    parts: Vec<Part>,
    usage: Usage,
    stop: Option<Stop>,
}

impl Read for Reader {
    fn event(&mut self, e: &Value, on: &mut On<'_>) -> Result<(), String> {
        if let Some(why) = error_in(e) {
            return Err(why);
        }
        if let Some(u) = e.get("usageMetadata") {
            self.usage = Usage {
                input: num(u, "/promptTokenCount"),
                cached: num(u, "/cachedContentTokenCount"),
                written: 0,
                output: num(u, "/candidatesTokenCount") + num(u, "/thoughtsTokenCount"),
            };
        }
        if let Some(why) = e.pointer("/promptFeedback/blockReason").and_then(Value::as_str) {
            self.stop = Some(Stop::Refused(why.into()));
        }
        let Some(c) = e.pointer("/candidates/0") else { return Ok(()) };
        for p in c.pointer("/content/parts").and_then(Value::as_array).into_iter().flatten() {
            let signature = p.get("thoughtSignature").and_then(Value::as_str).map(str::to_string);
            if let Some(f) = p.get("functionCall") {
                on(Delta::Call(text_of(f, "name").into()));
                self.parts.push(Part::Call {
                    id: new_id(),
                    name: text_of(f, "name").into(),
                    args: f.get("args").filter(|a| a.is_object()).cloned().unwrap_or_else(|| json!({})),
                    signature,
                });
                continue;
            }
            let t = text_of(p, "text");
            if t.is_empty() {
                continue;
            }
            if p.get("thought").and_then(Value::as_bool) == Some(true) {
                on(Delta::Thinking(t.into()));
            } else {
                more_text(&mut self.parts, t);
                on(Delta::Text(t.into()));
            }
        }
        if let Some(why) = c.get("finishReason").and_then(Value::as_str) {
            self.stop = Some(match why {
                "STOP" => Stop::End,
                "MAX_TOKENS" => Stop::Length,
                "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" => {
                    return Err(tr("modellen anropade ett verktyg på ett oläsligt sätt", "the model called a tool in a way that cannot be read").into());
                }
                other => Stop::Refused(other.into()),
            });
        }
        Ok(())
    }

    fn end(self: Box<Self>) -> Option<(Vec<Part>, Usage, Stop)> {
        let called = self.parts.iter().any(|p| matches!(p, Part::Call { .. }));
        let stop = match self.stop? {
            Stop::End if called => Stop::Tools,
            s => s,
        };
        Some((self.parts, self.usage, stop))
    }
}
