//! How models are spoken to over the net. A conversation is kept in one form
//! (Msg) and written in the provider's own when it is sent, so that it can go
//! on with another model. An answer is read piece by piece (server-sent
//! events).
//!
//! A conversation only ever grows at its end: that is what lets a provider
//! reuse what it has read before, at a fraction of the price.

mod anthropic;
mod chat;
mod gemini;
mod responses;

use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures::StreamExt;
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    event::{Image, Usage},
    providers::{Provider, Wire},
    words::tr,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Text(String),
    Image(Image),
    /// The model's thoughts, given back to it as they came.
    Thinking {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
        /// The name of the field they came in, where that differs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
    },
    Call {
        id: String,
        name: String,
        args: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    Result {
        id: String,
        name: String,
        text: String,
        #[serde(default)]
        failed: bool,
    },
    /// Something only this provider understands, to be sent back untouched.
    Raw(Value),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Msg {
    pub role: Role,
    pub parts: Vec<Part>,
    /// The provider that wrote it. Its thoughts are given to no other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

impl Msg {
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: Role::User, parts: vec![Part::Text(text.into())], from: None }
    }

    pub fn text(&self) -> String {
        let texts = self.parts.iter().filter_map(|p| match p {
            Part::Text(t) => Some(t.as_str()),
            _ => None,
        });
        texts.collect::<Vec<_>>().join("\n")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

/// How hard the model is to think.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    /// What the provider thinks best.
    #[default]
    Auto,
    Low,
    Medium,
    High,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 5] = [Effort::Auto, Effort::Low, Effort::Medium, Effort::High, Effort::Max];

    pub fn word(self) -> Option<&'static str> {
        match self {
            Effort::Auto => None,
            Effort::Low => Some("low"),
            Effort::Medium => Some("medium"),
            Effort::High => Some("high"),
            Effort::Max => Some("max"),
        }
    }
}

pub struct Request<'a> {
    pub provider: &'a Provider,
    pub key: Option<&'a str>,
    pub model: &'a str,
    pub system: &'a str,
    pub msgs: &'a [Msg],
    pub tools: &'a [Spec],
    pub effort: Effort,
    /// The most the model can write.
    pub output: Option<u64>,
}

impl Request<'_> {
    /// Whether this provider wrote the message, and wants its thoughts back.
    fn own(&self, m: &Msg) -> bool {
        m.from.as_deref() == Some(self.provider.id.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    Thinking(String),
    /// A tool is being called. The arguments are still on their way.
    Call(String),
    /// Something went wrong and is tried again.
    Retry(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    End,
    Tools,
    Length,
    Refused(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub msg: Msg,
    pub usage: Usage,
    pub stop: Stop,
}

type On<'a> = dyn FnMut(Delta) + Send + 'a;

/// Reads one answer, event by event.
trait Read: Send {
    fn event(&mut self, event: &Value, on: &mut On<'_>) -> Result<(), String>;
    /// The parts, what was used and why it stopped. None: it was cut off.
    fn end(self: Box<Self>) -> Option<(Vec<Part>, Usage, Stop)>;
}

// --- the connection -------------------------------------------------------------------

const TRIES: u32 = 5;
/// A model may think for a long time without a word.
const SILENCE: Duration = Duration::from_secs(600);

/// One client for the net, and one that never goes through a proxy.
pub fn client(p: &Provider) -> &'static Client {
    static NET: OnceLock<Client> = OnceLock::new();
    static NEAR: OnceLock<Client> = OnceLock::new();
    let make = |near: bool| {
        let b = Client::builder()
            .user_agent(concat!("loriner/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(SILENCE)
            // A key must not follow along to another address.
            .redirect(reqwest::redirect::Policy::none());
        if near { b.no_proxy() } else { b }.build().expect("a web client")
    };
    if p.local { NEAR.get_or_init(|| make(true)) } else { NET.get_or_init(|| make(false)) }
}

pub fn signed(r: RequestBuilder, wire: Wire, base: &str, key: Option<&str>) -> RequestBuilder {
    let r = if wire == Wire::Anthropic { r.header("anthropic-version", "2023-06-01") } else { r };
    let Some(key) = key else { return r };
    match wire {
        Wire::Anthropic if base.starts_with("https://api.anthropic.com") => r.header("x-api-key", key),
        // Those who copy Anthropic want the key in one place or the other.
        Wire::Anthropic => r.header("x-api-key", key).bearer_auth(key),
        Wire::Gemini => r.header("x-goog-api-key", key),
        Wire::Chat | Wire::Responses => r.bearer_auth(key),
    }
}

/// Why nothing came back, without the address (it can hold a key).
pub fn explain(e: &reqwest::Error) -> String {
    if e.is_connect() {
        return tr("når inte leverantören: är nätverket igång?", "cannot reach the provider: is the network up?").into();
    }
    if e.is_timeout() {
        return tr("leverantören svarade inte i tid", "the provider did not answer in time").into();
    }
    let mut deepest: &dyn std::error::Error = e;
    while let Some(s) = deepest.source() {
        deepest = s;
    }
    format!("{} ({deepest})", tr("anslutningen bröts", "the connection was lost"))
}

/// The provider's own words about what is wrong.
pub fn refusal(status: u16, body: &[u8]) -> String {
    let said = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        let v = v.get(0).cloned().unwrap_or(v);
        ["/error/message", "/message", "/detail", "/error", "/error_msg", "/error/detail", "/detail/error"]
            .iter()
            .find_map(|p| v.pointer(p)?.as_str().map(str::to_string))
    });
    let said = said.unwrap_or_else(|| {
        let text = String::from_utf8_lossy(body);
        // A web page says nothing worth reading.
        if text.trim_start().starts_with('<') { String::new() } else { text.trim().to_string() }
    });
    let said: String = said.chars().take(600).collect();
    let why = match status {
        401 => tr("nyckeln godtogs inte", "the key was refused"),
        402 => tr("kontot är tomt", "the account has no money left"),
        403 => tr("inte tillåtet med den här nyckeln", "not allowed with this key"),
        404 => tr("modellen eller adressen finns inte", "no such model or address"),
        413 => tr("samtalet är för stort", "the conversation is too large"),
        429 => tr("för många frågor, eller så är kvoten slut", "too many requests, or the quota is used up"),
        500..=599 => trouble(),
        _ => tr("leverantören sade nej", "the provider refused"),
    };
    if said.is_empty() { format!("{why} ({status})") } else { format!("{why} ({status}): {said}") }
}

/// Whether this error means that the conversation no longer fits.
pub fn is_too_long(error: &str) -> bool {
    let e = error.to_lowercase();
    ["context length", "context_length", "context window", "prompt is too long", "maximum context", "too many tokens",
        "input token count", "exceeds the available context", "conversation is too large", "samtalet är för stort"]
        .iter()
        .any(|w| e.contains(w))
}

/// Take away a setting that this provider does not know, if that is what it
/// complains of.
fn strip(body: &mut Value, error: &str) -> bool {
    let Some(body) = body.as_object_mut() else { return false };
    // Thoughts from a conversation that is not quite the same any more.
    if error.contains("thinking") && (error.contains("block") || error.contains("signature")) {
        let mut found = false;
        for m in body.get_mut("messages").and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(content) = m.get_mut("content").and_then(Value::as_array_mut) {
                let before = content.len();
                content.retain(|p| !matches!(p["type"].as_str(), Some("thinking" | "redacted_thinking")));
                found |= content.len() != before;
            }
        }
        if found {
            return true;
        }
    }
    for name in ["reasoning_effort", "stream_options", "output_config", "thinking", "reasoning", "include"] {
        if error.contains(name) && body.remove(name).is_some() {
            return true;
        }
    }
    if error.contains("effort") && (body.remove("reasoning_effort").or_else(|| body.remove("output_config"))).is_some() {
        return true;
    }
    if (error.contains("thinkingConfig") || error.contains("hinking"))
        && let Some(c) = body.get_mut("generationConfig").and_then(Value::as_object_mut)
    {
        return c.remove("thinkingConfig").is_some();
    }
    false
}

/// Ask, and read the answer to its end. Tries again when the provider is busy
/// or out of reach, as long as nothing has been said.
pub async fn ask(r: &Request<'_>, on: &mut On<'_>) -> Result<Reply, String> {
    r.provider.check()?;
    let base = &r.provider.base;
    let wire = r.provider.wire;
    let msgs = tidy(r.msgs);
    let r = &Request { msgs: &msgs, ..*r };
    let (url, mut body) = match wire {
        Wire::Chat => (format!("{base}/chat/completions"), chat::body(r)),
        Wire::Responses => (format!("{base}/responses"), responses::body(r)),
        Wire::Anthropic => (format!("{base}/messages"), anthropic::body(r)),
        Wire::Gemini => (format!("{base}/models/{}:streamGenerateContent?alt=sse", r.model), gemini::body(r)),
    };
    let mut tries = 0;
    loop {
        tries += 1;
        let sent = signed(client(r.provider).post(&url), wire, base, r.key)
            .header("accept", "text/event-stream")
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await;
        let (why, wait) = match sent {
            Err(e) if e.is_connect() || e.is_timeout() || e.is_request() => (explain(&e), None),
            Err(e) => return Err(explain(&e)),
            Ok(reply) if reply.status().is_success() => {
                let mut said = false;
                let mut heard = |d: Delta| {
                    said = true;
                    on(d);
                };
                match listen(r, reply, &mut heard).await {
                    Ok(reply) => return Ok(reply),
                    // Half an answer is of no use: it is asked for again, but not for ever.
                    Err(e) if is_too_long(&e) || (said && tries >= 3) => return Err(e),
                    Err(e) => (e, None),
                }
            }
            Ok(reply) => {
                let status = reply.status().as_u16();
                let wait = reply
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.trim().parse::<f64>().ok())
                    .filter(|s| (0.0..=3600.0).contains(s));
                let bytes = reply.bytes().await.unwrap_or_default();
                let why = refusal(status, &bytes);
                if matches!(status, 400 | 422) && !is_too_long(&why) && strip(&mut body, &why) {
                    tries -= 1;
                    continue;
                }
                let again = matches!(status, 408 | 409 | 425 | 429 | 500..=599) && !is_too_long(&why);
                if !again || (is_broke(&why) && !is_crowded(&why)) || wait.is_some_and(|w| w > 60.0) {
                    return Err(why);
                }
                (why, wait)
            }
        };
        // Where there is a queue it pays to stand in it.
        if tries >= if is_crowded(&why) { TRIES * 2 } else { TRIES } {
            return Err(why);
        }
        let wait = Duration::from_secs_f64(wait.unwrap_or_else(|| f64::from(1u32 << (tries - 1).min(4))));
        on(Delta::Retry(why));
        tokio::time::sleep(wait).await;
    }
}

/// An empty account, which is also a 429 with some, does not fill by waiting.
fn is_broke(why: &str) -> bool {
    ["insufficient_quota", "billing", "balance", "credit"].iter().any(|w| why.contains(w))
}

/// Too many questions at the same time or in the same minute. Some advise you
/// to buy more in the same breath.
fn is_crowded(why: &str) -> bool {
    let said = why.split_once("(429): ").map_or("", |(_, s)| s).to_lowercase();
    ["concurren", "rate limit", "rate_limit", "per minute", "per second", "slow down", "overloaded"].iter().any(|w| said.contains(w))
}

/// Each side speaks once at a time, and results come before words.
fn tidy(msgs: &[Msg]) -> Vec<Msg> {
    let mut out: Vec<Msg> = Vec::with_capacity(msgs.len());
    for m in msgs {
        match out.last_mut() {
            Some(last) if last.role == Role::User && m.role == Role::User => last.parts.extend(m.parts.iter().cloned()),
            _ => out.push(m.clone()),
        }
    }
    for m in out.iter_mut().filter(|m| m.role == Role::User) {
        m.parts.sort_by_key(|p| !matches!(p, Part::Result { .. }));
    }
    out
}

async fn listen(r: &Request<'_>, reply: reqwest::Response, on: &mut On<'_>) -> Result<Reply, String> {
    let mut read: Box<dyn Read> = match r.provider.wire {
        Wire::Chat => Box::<chat::Reader>::default(),
        Wire::Responses => Box::<responses::Reader>::default(),
        Wire::Anthropic => Box::<anthropic::Reader>::default(),
        Wire::Gemini => Box::<gemini::Reader>::default(),
    };
    let mut lines = Lines::default();
    let mut bytes = reply.bytes_stream();
    while let Some(piece) = bytes.next().await {
        let piece = piece.map_err(|e| explain(&e))?;
        for data in lines.push(&piece) {
            if let Ok(event) = serde_json::from_str::<Value>(&data) {
                read.event(&event, on)?;
            }
        }
    }
    let (parts, usage, stop) = read.end().ok_or_else(|| tr("svaret bröts av", "the answer was cut off").to_string())?;
    let from = Some(r.provider.id.clone());
    Ok(Reply { msg: Msg { role: Role::Assistant, parts, from }, usage, stop })
}

/// Splits a stream of bytes into the data of server-sent events. A piece can
/// end anywhere, in the middle of a letter too.
#[derive(Default)]
struct Lines {
    rest: Vec<u8>,
    data: String,
}

impl Lines {
    fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.rest.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(n) = self.rest[from..].iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&self.rest[from..from + n]);
            let line = line.trim_end_matches('\r');
            from += n + 1;
            if line.is_empty() {
                if !self.data.is_empty() {
                    out.push(std::mem::take(&mut self.data));
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    // Some send a line for each event and no empty ones between.
                    if serde_json::from_str::<serde::de::IgnoredAny>(&self.data).is_ok() {
                        out.push(std::mem::take(&mut self.data));
                    } else {
                        self.data.push('\n');
                    }
                }
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
            }
        }
        self.rest.drain(..from);
        out
    }
}

// --- shared by the dialects -------------------------------------------------------------

/// Arguments that cannot be read are kept under this name, so that the
/// conversation stays valid and the model can be told.
pub const UNREADABLE: &str = "_unreadable";

fn arguments(text: &str) -> Value {
    if text.trim().is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(text) {
        Ok(v @ Value::Object(_)) => v,
        _ => json!({ UNREADABLE: text }),
    }
}

fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros());
    format!("call_{now:x}{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn num(v: &Value, path: &str) -> u64 {
    v.pointer(path).and_then(Value::as_u64).unwrap_or(0)
}

fn data_url(i: &Image) -> String {
    format!("data:{};base64,{}", i.media, i.base64)
}

/// Add text to the last part if it is of the same sort, otherwise a new one.
fn more_text(parts: &mut Vec<Part>, more: &str) {
    match parts.last_mut() {
        Some(Part::Text(t)) => t.push_str(more),
        _ => parts.push(Part::Text(more.into())),
    }
}

fn object(pairs: impl IntoIterator<Item = (&'static str, Value)>) -> Map<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn trouble() -> &'static str {
    tr("leverantören har problem", "the provider has a problem")
}

/// An error sent as one of the events.
fn error_in(event: &Value) -> Option<String> {
    let e = event.get("error").filter(|e| !e.is_null())?;
    let said = e.get("message").and_then(Value::as_str).or_else(|| e.as_str()).unwrap_or("unknown");
    Some(format!("{}: {said}", trouble()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_cut_anywhere() {
        let all = "event: x\r\ndata: {\"a\":\"åäö\"}\r\n\r\n: ping\n\ndata: {\"b\":1}\ndata: {\"c\":2}\n\ndata: [DONE]\n\n";
        for size in 1..all.len() {
            let mut lines = Lines::default();
            let got: Vec<String> = all.as_bytes().chunks(size).flat_map(|c| lines.push(c)).collect();
            assert_eq!(got, ["{\"a\":\"åäö\"}", "{\"b\":1}", "{\"c\":2}", "[DONE]"], "{size}");
        }
    }

    #[test]
    fn errors_in_plain_words() {
        assert_eq!(refusal(401, br#"{"error":{"message":"Bad key"}}"#), "the key was refused (401): Bad key");
        assert_eq!(refusal(502, b"<html>Bad gateway</html>"), "the provider has a problem (502)");
        assert_eq!(refusal(400, br#"[{"error":{"message":"No"}}]"#), "the provider refused (400): No");
        assert!(is_too_long("the provider refused (400): prompt is too long: 1000001 tokens > 1000000"));
    }

    #[test]
    fn a_queue_is_not_an_empty_account() {
        let why = |s: &str| refusal(429, json!({"error": {"message": s}}).to_string().as_bytes());
        let queue = why("This account is at its limit of 5 concurrent requests. Wait for one to finish, or buy a credit pack.");
        assert!(is_broke(&queue) && is_crowded(&queue));
        let empty = why("insufficient_quota: check your plan and billing details");
        assert!(is_broke(&empty) && !is_crowded(&empty));
    }

    #[test]
    fn a_setting_that_is_not_known_is_left_out() {
        let mut body = json!({"model": "x", "reasoning_effort": "max"});
        assert!(strip(&mut body, "Unknown parameter: reasoning_effort"));
        assert_eq!(body, json!({"model": "x"}));
        assert!(!strip(&mut body, "Unknown parameter: reasoning_effort"));
    }

    fn provider(id: &str, wire: Wire) -> Provider {
        Provider { id: id.into(), name: id.into(), wire, base: "http://x".into(), env: vec![], key_page: None, local: false, custom: false }
    }

    fn asking<'a>(provider: &'a Provider, model: &'a str, msgs: &'a [Msg]) -> Request<'a> {
        Request { provider, key: None, model, system: "s", msgs, tools: &[], effort: Effort::Auto, output: None }
    }

    #[test]
    fn thoughts_for_those_who_demand_them() {
        let call = Part::Call { id: "a".into(), name: "ls".into(), args: json!({}), signature: None };
        let msgs = [Msg::user("x"), Msg { role: Role::Assistant, parts: vec![Part::Text("Looking.".into()), call], from: Some("other".into()) }];
        let p = provider("deepseek", Wire::Chat);
        assert_eq!(chat::body(&asking(&p, "deepseek-chat", &msgs))["messages"][2]["reasoning_content"], "Looking.");
        let p = provider("zai", Wire::Chat);
        assert!(chat::body(&asking(&p, "glm", &msgs))["messages"][2].get("reasoning_content").is_none());
    }

    #[test]
    fn words_on_the_way_are_not_taken_for_the_answer() {
        let mut read = Box::<responses::Reader>::default();
        let message = |phase: &str, text: &str| {
            json!({"type": "response.output_item.done", "item": {"type": "message", "phase": phase, "content": [{"type": "output_text", "text": text}]}})
        };
        for e in [message("commentary", "a"), message("final_answer", "b"), json!({"type": "response.completed", "response": {}})] {
            read.event(&e, &mut |_| {}).unwrap();
        }
        let (parts, ..) = read.end().unwrap();
        let msgs = [Msg { role: Role::Assistant, parts, from: Some("openai".into()) }];
        assert_eq!(msgs[0].text(), "a\nb");
        let p = provider("openai", Wire::Responses);
        let input = responses::body(&asking(&p, "gpt-5", &msgs))["input"].clone();
        assert_eq!((&input[0]["phase"], &input[1]["phase"]), (&json!("commentary"), &json!("final_answer")));
        assert_eq!((&input[0]["content"][0]["text"], input.as_array().unwrap().len()), (&json!("a"), 2));
        // Nobody else has to do with them.
        let p = provider("other", Wire::Responses);
        assert!(responses::body(&asking(&p, "gpt-5", &msgs))["input"][0].get("phase").is_none());
    }

    #[test]
    fn results_come_first() {
        let result = Part::Result { id: "a".into(), name: "x".into(), text: "r".into(), failed: false };
        let m = tidy(&[Msg::user("a"), Msg { parts: vec![result.clone()], ..Msg::user("") }, Msg::user("b")]);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].parts, [result, Part::Text("a".into()), Part::Text("b".into())]);
    }

    #[test]
    fn broken_arguments_are_kept() {
        assert_eq!(arguments(""), json!({}));
        assert_eq!(arguments("{\"a\":1}"), json!({"a": 1}));
        assert_eq!(arguments("{\"a\":"), json!({UNREADABLE: "{\"a\":"}));
    }
}
