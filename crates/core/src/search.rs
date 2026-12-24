//! Searching the web for our own agent, through a service that the user has a
//! key for or a SearXNG of their own. Without one there is no such tool. The
//! other agents search for themselves.

use std::{collections::HashSet, sync::LazyLock, time::Duration};

use reqwest::Url;
use serde_json::{Value, json};

use crate::{
    config::{Config, Keys},
    providers::{Provider, Wire, is_near},
    tools::{Outcome, floor},
    wire::{self, Spec},
};

pub const NAME: &str = "web_search";

/// The most hits, and the most of what each has to say.
const HITS: usize = 10;
const EACH: usize = 1500;

/// Those that need a key. The key is kept as the providers' are.
static SERVICES: LazyLock<Vec<Provider>> = LazyLock::new(|| {
    let one = |id: &str, name: &str, base: &str, env: &str, page: &str| Provider {
        id: id.into(),
        name: name.into(),
        wire: Wire::Chat,
        base: base.into(),
        env: vec![env.into()],
        key_page: Some(page.into()),
        local: false,
        custom: false,
    };
    vec![
        one("brave", "Brave Search", "https://api.search.brave.com/res/v1/web/search", "BRAVE_API_KEY", "https://api-dashboard.search.brave.com/app/keys"),
        one("tavily", "Tavily", "https://api.tavily.com/search", "TAVILY_API_KEY", "https://app.tavily.com"),
        one("exa", "Exa", "https://api.exa.ai/search", "EXA_API_KEY", "https://dashboard.exa.ai/api-keys"),
    ]
});

pub fn services() -> &'static [Provider] {
    &SERVICES
}

pub fn service(id: &str) -> Option<&'static Provider> {
    SERVICES.iter().find(|s| s.id == id)
}

/// What is searched with.
#[derive(Clone)]
pub struct Engine {
    /// Empty: SearXNG.
    id: &'static str,
    pub name: String,
    at: String,
    key: String,
}

/// The one that is chosen, or else the first that there is a key for.
pub fn engine(config: &Config, keys: &Keys) -> Option<Engine> {
    let with_key = |p: &'static Provider| Some(Engine { id: &p.id, name: p.name.clone(), at: p.base.clone(), key: keys.get(p)? });
    match config.search.trim() {
        "off" => None,
        "" => SERVICES.iter().find_map(with_key),
        s if s.contains("://") => Some(Engine { id: "", name: "SearXNG".into(), at: s.into(), key: String::new() }),
        s => with_key(service(s)?),
    }
}

/// Only there when it can be used.
pub fn spec() -> Option<Spec> {
    engine(&Config::load().ok()?, &Keys::load().unwrap_or_default())?;
    Some(Spec {
        name: NAME.into(),
        description: "Search the web. Gives titles, addresses and extracts.".into(),
        schema: json!({"type": "object", "additionalProperties": false, "required": ["query"],
            "properties": {"query": {"type": "string", "description": "What to search for."}}}),
    })
}

pub async fn run(query: &str) -> Outcome {
    let found = async {
        engine(&Config::load()?, &Keys::load()?).ok_or("no search service is set up")?.search(query).await
    };
    match found.await {
        Ok(hits) if hits.is_empty() => Outcome { text: "Nothing was found.".into(), ..Default::default() },
        Ok(hits) => Outcome { text: hits.iter().map(Hit::text).collect::<Vec<_>>().join("\n\n"), ..Default::default() },
        Err(e) => Outcome::failed(e),
    }
}

#[derive(Debug, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub date: String,
    pub says: String,
}

impl Hit {
    fn text(&self) -> String {
        let date = if self.date.is_empty() { String::new() } else { format!("  ({})", self.date) };
        format!("{}\n{}{date}\n{}", self.title, self.url, self.says).trim_end().into()
    }
}

impl Engine {
    pub async fn search(&self, query: &str) -> Result<Vec<Hit>, String> {
        let query = query.trim();
        if query.is_empty() {
            return Err("query is empty".into());
        }
        let url = Url::parse(&self.at).map_err(|e| format!("{}: {e}", self.at))?;
        let near = url.host_str().is_some_and(is_near);
        if url.scheme() != "https" && !(near && url.scheme() == "http") {
            return Err(format!("{}: only https, except on your own network", self.at));
        }
        let client = reqwest::Client::builder()
            .user_agent(concat!("loriner/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            // A key must not follow along to another address.
            .redirect(reqwest::redirect::Policy::none());
        let client = if near { client.no_proxy() } else { client }.build().map_err(|e| e.to_string())?;
        let n = HITS.to_string();
        let post = |url, what: Value| client.post(url).header("Content-Type", "application/json").body(what.to_string());
        let ask = match self.id {
            "brave" => client.get(url).query(&[("q", query), ("count", &n)]).header("X-Subscription-Token", &self.key),
            "tavily" => post(url, json!({"query": query, "max_results": HITS, "include_published_date": true})).bearer_auth(&self.key),
            "exa" => post(url, json!({"query": query, "numResults": HITS, "contents": {"highlights": true}})).header("x-api-key", &self.key),
            _ => {
                let mut url = url;
                if !url.path().ends_with("/search") {
                    url.set_path(&format!("{}/search", url.path().trim_end_matches('/')));
                }
                client.get(url).query(&[("q", query), ("format", "json")])
            }
        };
        let reply = ask.header("Accept", "application/json").send().await.map_err(|e| wire::explain(&e))?;
        let status = reply.status();
        let body = reply.bytes().await.map_err(|e| wire::explain(&e))?;
        if !status.is_success() {
            // SearXNG says no to this unless its owner has turned it on.
            let hint = if self.id.is_empty() && status == 403 { " (json has to be among search.formats in its settings.yml)" } else { "" };
            return Err(format!("{}: {}{hint}", self.name, wire::refusal(status.as_u16(), &body)));
        }
        let v: Value = serde_json::from_slice(&body).map_err(|e| format!("{}: {e}", self.name))?;
        Ok(hits(&v))
    }
}

/// They all have a list of much the same things, by somewhat other names.
fn hits(v: &Value) -> Vec<Hit> {
    let list = v.pointer("/web/results").or_else(|| v.get("results")).and_then(Value::as_array);
    let mut known = HashSet::new();
    let one = |r: &Value| {
        let get = |names: &[&str]| names.iter().find_map(|n| r[*n].as_str()).map(str::to_string).unwrap_or_default();
        let many = |name: &str| r[name].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
        let mut says = vec![get(&["content", "description"])];
        says.extend(many("highlights"));
        says.extend(many("extra_snippets"));
        says.retain(|s| !s.trim().is_empty());
        let mut says = plain(&says.join("\n"));
        says.truncate(floor(&says, EACH));
        let date = get(&["page_age", "publishedDate", "published_date"]);
        // 2026-12-01T10:00:00 or Tue, 01 Dec 2026 10:00:00 GMT
        let date = match date.split_once(", ") {
            Some((_, d)) => d.chars().take(11).collect(),
            None => date.split('T').next().unwrap_or_default().to_string(),
        };
        Hit { title: plain(&get(&["title"])), url: get(&["url"]), date, says }
    };
    list.into_iter().flatten().map(one).filter(|h| !h.url.is_empty() && known.insert(h.url.clone())).take(HITS).collect()
}

/// Without the marks around the words that were searched for.
fn plain(text: &str) -> String {
    let mut t = text.to_string();
    for tag in ["<strong>", "</strong>", "<b>", "</b>", "<em>", "</em>"] {
        t = t.replace(tag, "");
    }
    for (a, b) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&#x27;", "'"), ("&amp;", "&")] {
        t = t.replace(a, b);
    }
    t.trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn hits_of_each_kind() {
        let brave = json!({"web": {"results": [
            {"title": "A &amp; <strong>B</strong>", "url": "https://a.se", "description": "om <strong>b</strong>", "page_age": "2026-12-01T10:00:00", "extra_snippets": ["mer"]},
            {"title": "samma", "url": "https://a.se"}, {"title": "ingen adress"}]}});
        assert_eq!(hits(&brave), [Hit { title: "A & B".into(), url: "https://a.se".into(), date: "2026-12-01".into(), says: "om b\nmer".into() }]);
        let tavily = json!({"results": [{"title": "T", "url": "https://t.se", "content": "text", "published_date": "Tue, 11 Mar 2025 17:00:00 GMT"}]});
        assert_eq!(hits(&tavily)[0].text(), "T\nhttps://t.se  (11 Mar 2025)\ntext");
        let exa = json!({"results": [{"title": null, "url": "https://e.se", "publishedDate": "2025-01-02T00:00:00.000Z", "highlights": ["ett", "två"]}]});
        assert_eq!(hits(&exa)[0].text(), "\nhttps://e.se  (2025-01-02)\nett\ntvå");
        assert!(hits(&json!({"error": "x"})).is_empty());
    }

    #[test]
    fn which_one() {
        let (mut c, keys) = (Config::default(), Keys::default());
        c.search = "off".into();
        assert!(engine(&c, &keys).is_none());
        c.search = "http://127.0.0.1:8080".into();
        assert_eq!(engine(&c, &keys).unwrap().name, "SearXNG");
        c.search = "nothing".into();
        assert!(engine(&c, &keys).is_none());
    }

    /// Answers one question and gives back what was asked.
    async fn answer(status: &'static str, body: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let asked = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut all = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = s.read(&mut buf).await.unwrap();
                all.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&all).to_string();
                let Some((head, rest)) = text.split_once("\r\n\r\n") else { continue };
                let length = head.to_lowercase().lines().find_map(|l| l.strip_prefix("content-length: ")?.parse::<usize>().ok());
                if rest.len() >= length.unwrap_or(0) {
                    break;
                }
            }
            let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            s.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8(all).unwrap()
        });
        (at, asked)
    }

    #[tokio::test]
    async fn asking_each_kind() {
        let found = r#"{"results": [{"title": "T", "url": "https://t.se", "content": "text"}]}"#;
        for (id, line, with) in [
            ("brave", "GET /?q=h%C3%A4r+%26+nu&count=10 ", "x-subscription-token: nyckel"),
            ("tavily", "POST / ", "authorization: bearer nyckel"),
            ("exa", "POST / ", "x-api-key: nyckel"),
            ("", "GET /search?q=h%C3%A4r+%26+nu&format=json ", "accept: application/json"),
        ] {
            let (at, asked) = answer("200 OK", found).await;
            let e = Engine { id, name: "S".into(), at, key: "nyckel".into() };
            assert_eq!(e.search(" här & nu ").await.unwrap().len(), 1);
            let asked = asked.await.unwrap();
            assert!(asked.starts_with(line) && asked.to_lowercase().contains(with), "{asked}");
            assert!(!line.starts_with("POST") || asked.contains("här & nu"), "{asked}");
        }
        let (at, _asked) = answer("401 Unauthorized", r#"{"detail": {"error": "bad key"}}"#).await;
        let e = Engine { id: "tavily", name: "Tavily".into(), at, key: "nyckel".into() }.search("x").await.unwrap_err();
        assert!(e.starts_with("Tavily: ") && e.contains("bad key") && !e.contains("nyckel"), "{e}");
        let far = Engine { id: "", name: "S".into(), at: "http://example.org".into(), key: String::new() };
        assert!(far.search("x").await.unwrap_err().contains("only https"));
    }
}
