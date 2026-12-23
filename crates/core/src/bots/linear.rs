//! Linear as a way in to a group. Each agent can be an app of its own in a
//! Linear workspace, with a name and an @ there: what is delegated to it, or
//! where it is mentioned, becomes an issue on its group's board, and what it
//! comes to is said in Linear.
//!
//! Linear calls it an agent session, and wants to tell of new ones with
//! webhooks. A computer at home has no address to send them to, so this asks
//! instead. The user makes the app in Linear and gives its id and secret; the
//! token is for the app and not for the user, and is only kept in memory.

use std::{collections::HashMap, time::Duration};

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};

use super::{
    Home,
    groups::{Board, Change, Link, Say, Status, Who},
    read, write,
};
use crate::{config::Keys, words::tr};

const API: &str = "https://api.linear.app";
/// Where the user makes an app.
pub const NEW_APP: &str = "https://linear.app/settings/api/applications/new";
const SCOPES: &str = "read,write,app:assignable,app:mentionable";
/// Far below what an app may ask in an hour.
const EVERY: Duration = Duration::from_secs(15);
/// After something went wrong.
const LATER: Duration = Duration::from_secs(120);

const ME: &str = "query { viewer { id name displayName organization { name } } }";
const SESSIONS: &str = "query {
  agentSessions(first: 20, orderBy: updatedAt) { nodes {
    id status url dismissedAt creator { name } appUser { id }
    issue { id identifier title description url delegate { id } state { type } team { id } }
    comment { body } sourceComment { body }
    activities(first: 50, orderBy: createdAt, filter: { type: { eq: \"prompt\" } }) { nodes {
      createdAt signal promptAuthor { name } content { ... on AgentActivityPromptContent { body } }
    } }
  } }
}";
const SAY: &str = "mutation($input: AgentActivityCreateInput!) { agentActivityCreate(input: $input) { success } }";
const STARTED: &str = "query($team: ID!) {
  workflowStates(filter: { team: { id: { eq: $team } }, type: { eq: \"started\" } }) { nodes { id position } }
}";
const MOVE: &str = "mutation($id: String!, $state: String!) { issueUpdate(id: $id, input: { stateId: $state }) { success } }";

/// How it is with an agent's connection, for the user to see.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Seat {
    /// The name it has there, and the workspace.
    pub name: String,
    pub workspace: String,
    pub problem: Option<String>,
    /// Sessions that have been taken in.
    seen: Vec<String>,
}

fn key(agent: &str) -> String {
    format!("linear/{agent}")
}

impl Home {
    fn seat_file(&self, agent: &str) -> std::path::PathBuf {
        self.folder(agent).join("linear.json")
    }

    /// None: it is not connected.
    pub fn seat(&self, agent: &str) -> Option<Seat> {
        read(&self.seat_file(agent))
    }
}

/// Try the id and the secret of an app, and keep them when they work.
pub async fn connect(home: &Home, agent: &str, id: &str, secret: &str) -> Result<Seat, String> {
    home.load(agent)?;
    if home.boards_of(agent).is_empty() {
        return Err(tr("agenten måste vara med i en grupp först: det är på dess tavla ärendena hamnar", "the agent has to be in a group first: its board is where the issues go").into());
    }
    let (id, secret) = (id.trim(), secret.trim());
    if id.is_empty() || secret.is_empty() || id.contains(':') {
        return Err(tr("både Client ID och Client secret behövs", "both the Client ID and the Client secret are needed").into());
    }
    let app = App::enter(API, id, secret).await.map_err(|e| e.words())?;
    Keys::load()?.set(&key(agent), &format!("{id}:{secret}"))?;
    let seat = Seat { name: app.name, workspace: app.workspace, ..home.seat(agent).unwrap_or_default() };
    let seat = Seat { problem: None, ..seat };
    write(&home.seat_file(agent), &seat)?;
    home.touch();
    Ok(seat)
}

/// Forget the app. It is still there in Linear, until the user removes it.
pub fn disconnect(home: &Home, agent: &str) -> Result<(), String> {
    Keys::load()?.remove(&key(agent))?;
    let _ = std::fs::remove_file(home.seat_file(agent));
    home.touch();
    Ok(())
}

pub(super) async fn keep_going(home: Home) {
    let mut apps: HashMap<String, (String, App)> = HashMap::new();
    let mut rest: HashMap<String, Instant> = HashMap::new();
    loop {
        let keys = Keys::load().unwrap_or_default();
        for bot in home.list().into_iter().flatten() {
            let Some(secret) = keys.named(&key(&bot.id)) else { continue };
            if rest.get(&bot.id).is_some_and(|t| *t > Instant::now()) {
                continue;
            }
            let done = async {
                if apps.get(&bot.id).is_none_or(|(s, _)| s != secret) {
                    let (id, word) = secret.split_once(':').ok_or_else(|| Wrong::Refused("no secret".into()))?;
                    apps.insert(bot.id.clone(), (secret.to_string(), App::enter(API, id, word).await?));
                }
                look(&home, &bot.id, &apps[&bot.id].1).await
            };
            let problem = done.await.err();
            if problem.is_some() {
                // A token lasts for a month, and then a new one is asked for.
                apps.remove(&bot.id);
                rest.insert(bot.id.clone(), Instant::now() + LATER);
            }
            let problem = problem.map(|p| p.words());
            if let Some(seat) = home.seat(&bot.id).filter(|s| s.problem != problem) {
                let _ = write(&home.seat_file(&bot.id), &Seat { problem, ..seat });
                home.touch();
            }
        }
        sleep(EVERY).await;
    }
}

#[derive(Debug, PartialEq)]
enum Wrong {
    /// It can be tried again.
    Away(String),
    /// They have said no to this.
    Refused(String),
}

impl Wrong {
    fn words(self) -> String {
        match self {
            Self::Away(e) | Self::Refused(e) => format!("Linear: {e}"),
        }
    }
}

/// An app in a workspace, signed in.
struct App {
    base: String,
    web: Client,
    token: String,
    id: String,
    name: String,
    workspace: String,
}

impl App {
    async fn enter(base: &str, id: &str, secret: &str) -> Result<Self, Wrong> {
        let web = Client::builder().timeout(Duration::from_secs(30)).redirect(reqwest::redirect::Policy::none());
        let web = if base == API { web } else { web.no_proxy() }.build().map_err(|e| Wrong::Away(e.to_string()))?;
        let form = [("grant_type", "client_credentials"), ("scope", SCOPES)];
        let reply = answer(web.post(format!("{base}/oauth/token")).basic_auth(id, Some(secret)).form(&form)).await?;
        let token = reply["access_token"].as_str().ok_or_else(|| Wrong::Refused("no token".into()))?.to_string();
        let mut app = Self { base: base.into(), web, token, id: String::new(), name: String::new(), workspace: String::new() };
        let me = app.ask(ME, json!({})).await?;
        let of = |p: &str| me.pointer(p).and_then(Value::as_str).unwrap_or_default().to_string();
        (app.id, app.name, app.workspace) = (of("/viewer/id"), of("/viewer/displayName"), of("/viewer/organization/name"));
        Ok(app)
    }

    async fn ask(&self, query: &str, variables: Value) -> Result<Value, Wrong> {
        let r = self.web.post(format!("{}/graphql", self.base)).bearer_auth(&self.token).header("content-type", "application/json");
        let r = r.body(json!({"query": query, "variables": variables}).to_string());
        let mut reply = answer(r).await?;
        if let Some(e) = reply["errors"].get(0) {
            let said = e.pointer("/extensions/userPresentableMessage").or_else(|| e.get("message")).and_then(Value::as_str);
            let said = said.unwrap_or("error").to_string();
            let limited = e.pointer("/extensions/code").and_then(Value::as_str) == Some("RATELIMITED");
            return Err(if limited { Wrong::Away(said) } else { Wrong::Refused(said) });
        }
        Ok(reply["data"].take())
    }

    async fn say(&self, session: &str, s: &Say) -> Result<(), Wrong> {
        let content = json!({"type": s.kind, "body": s.text});
        self.ask(SAY, json!({"input": {"agentSessionId": session, "content": content}})).await.map(|_| ())
    }

    /// Show that it has begun, as people do.
    async fn begin(&self, issue: &Value) -> Result<(), Wrong> {
        let fresh = matches!(issue.pointer("/state/type").and_then(Value::as_str), Some("triage" | "backlog" | "unstarted"));
        if !fresh || issue.pointer("/delegate/id").and_then(Value::as_str) != Some(&self.id) {
            return Ok(());
        }
        let states = self.ask(STARTED, json!({"team": issue["team"]["id"]})).await?;
        let states = states.pointer("/workflowStates/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
        let place = |s: &Value| s["position"].as_f64().unwrap_or(f64::MAX);
        let Some(first) = states.iter().min_by(|a, b| place(a).total_cmp(&place(b))) else { return Ok(()) };
        self.ask(MOVE, json!({"id": issue["id"], "state": first["id"]})).await.map(|_| ())
    }
}

async fn answer(r: reqwest::RequestBuilder) -> Result<Value, Wrong> {
    let reply = r.send().await.map_err(|e| Wrong::Away(crate::wire::explain(&e)))?;
    let status = reply.status();
    let body = reply.bytes().await.map_err(|e| Wrong::Away(crate::wire::explain(&e)))?;
    let said: Value = serde_json::from_slice(&body).unwrap_or_default();
    if status.is_success() || said["errors"].is_array() {
        return Ok(said);
    }
    let word = said["error_description"].as_str().or(said["error"].as_str()).unwrap_or_default();
    let word = format!("{status} {word}").trim_end().to_string();
    let away = status.is_server_error() || matches!(status, StatusCode::TOO_MANY_REQUESTS | StatusCode::UNAUTHORIZED);
    Err(if away { Wrong::Away(word) } else { Wrong::Refused(word) })
}

fn linked<'a>(boards: &'a [Board], agent: &str) -> impl Iterator<Item = (&'a Board, u32, &'a Link)> {
    let agent = agent.to_string();
    boards.iter().flat_map(|b| b.issues.iter().map(move |i| (b, i))).filter_map(move |(b, i)| {
        i.link.as_ref().filter(|l| l.agent == agent).map(|l| (b, i.number, l))
    })
}

/// Once: say what is to be said, and take in what is new.
async fn look(home: &Home, agent: &str, app: &App) -> Result<(), Wrong> {
    let here = Wrong::Refused;
    let boards: Vec<Board> = home.boards_of(agent);
    for (b, number, link) in linked(&boards, agent) {
        for s in &link.out {
            match app.say(&link.session, s).await {
                Err(Wrong::Away(e)) => return Err(Wrong::Away(e)),
                // The session may be gone, and then nobody is waiting for this.
                Ok(()) | Err(Wrong::Refused(_)) => {}
            }
            let said = home.with_board(&b.group.id, |b| {
                if let Some(l) = b.issues.iter_mut().find(|i| i.number == number).and_then(|i| i.link.as_mut()) {
                    l.out.retain(|o| o != s);
                }
                Ok(())
            });
            said.map_err(here)?;
        }
    }
    // Where new ones go: to the group it leads, or else the first it is in.
    let Some(board) = boards.iter().find(|b| b.group.lead.as_deref() == Some(agent)).or(boards.first()) else { return Ok(()) };
    let reply = app.ask(SESSIONS, json!({})).await?;
    let mut seat = home.seat(agent).unwrap_or_default();
    let sessions = reply.pointer("/agentSessions/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    for s in sessions.iter().filter(|s| s.pointer("/appUser/id").and_then(Value::as_str) == Some(&app.id)) {
        let id = s["id"].as_str().unwrap_or_default();
        let mut words: Vec<&Value> = s.pointer("/activities/nodes").and_then(Value::as_array).into_iter().flatten().collect();
        words.sort_by_key(|w| w["createdAt"].as_str().unwrap_or_default());
        let when = |w: &Value| w["createdAt"].as_str().unwrap_or_default().to_string();
        let who = |w: &Value, p: &str| Who::Person(w.pointer(p).and_then(Value::as_str).unwrap_or("Linear").to_string());
        if let Some((b, number, link)) = linked(&boards, agent).find(|(_, _, l)| l.session == id) {
            for w in words.iter().filter(|w| when(w) > link.seen) {
                heard(home, &b.group.id, number, agent, &who(w, "/promptAuthor/name"), w).map_err(here)?;
            }
            continue;
        }
        let over = matches!(s["status"].as_str(), Some("complete" | "error")) || !s["dismissedAt"].is_null();
        if over || id.is_empty() || seat.seen.iter().any(|o| o == id) {
            continue;
        }
        let latest = words.last().map(|w| when(w)).unwrap_or_default();
        let new = told(s, &words);
        let link = Link { agent: agent.into(), session: id.into(), url: s["url"].as_str().unwrap_or_default().into(), seen: latest, out: Vec::new() };
        let made = home.with_board(&board.group.id, |b| {
            let n = b.add(&who(s, "/creator/name"), Change { agent: Some(Some(agent.into())), ..new })?;
            if let Some(i) = b.issues.iter_mut().find(|i| i.number == n) {
                i.link = Some(link);
            }
            Ok(n)
        });
        made.map_err(here)?;
        seat.seen.push(id.into());
        let old = seat.seen.len().saturating_sub(500);
        seat.seen.drain(..old);
        write(&home.seat_file(agent), &seat).map_err(here)?;
        // They want to hear at once that someone is there.
        let hello = tr("Har sett det och börjar så snart jag kan.", "Seen. I begin as soon as I can.");
        app.say(id, &Say { kind: "thought".into(), text: hello.into() }).await?;
        app.begin(&s["issue"]).await?;
    }
    Ok(())
}

/// Something that a person has written in a session that is known.
fn heard(home: &Home, group: &str, number: u32, agent: &str, who: &Who, w: &Value) -> Result<(), String> {
    let text = w.pointer("/content/body").and_then(Value::as_str).unwrap_or_default();
    let stop = w["signal"].as_str() == Some("stop");
    let at_it = home.with_board(group, |b| {
        if !stop && !text.trim().is_empty() {
            b.say(number, who, text, None)?;
        }
        if stop {
            b.change(number, who, Change { status: Some(Status::Waiting), ..Change::default() })?;
        }
        let i = b.issues.iter_mut().find(|i| i.number == number).ok_or("it is gone")?;
        if stop {
            i.wakes.retain(|w| w != agent);
        }
        if let Some(l) = &mut i.link {
            l.seen = w["createdAt"].as_str().unwrap_or_default().into();
            if stop {
                l.out.push(Say { kind: "response".into(), text: tr("Stoppat.", "Stopped.").into() });
            }
        }
        Ok(i.working.iter().any(|w| w == agent))
    })?;
    if stop && at_it { home.stop(agent) } else { Ok(()) }
}

/// The issue as it is written on the board here.
fn told(s: &Value, words: &[&Value]) -> Change {
    let of = |p: &str| s.pointer(p).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
    let mut said: Vec<&str> = words.iter().filter_map(|w| w.pointer("/content/body")?.as_str()).map(str::trim).filter(|t| !t.is_empty()).collect();
    for p in ["/comment/body", "/sourceComment/body"] {
        said.extend(of(p).filter(|t| !said.contains(t)).filter(|_| said.is_empty()));
    }
    let title = match (of("/issue/identifier"), of("/issue/title")) {
        (Some(id), Some(t)) => format!("{id} {t}"),
        _ => said.first().and_then(|t| t.lines().next()).unwrap_or("Linear").to_string(),
    };
    let mut text = of("/issue/description").unwrap_or_default().to_string();
    for t in said {
        text.push_str(&format!("\n\n> {}", t.replace('\n', "\n> ")));
    }
    if let Some(u) = of("/issue/url") {
        text.push_str(&format!("\n\n{u}"));
    }
    Change { title: Some(title), text: Some(text.trim().into()), ..Change::default() }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;
    use crate::bots::groups::{End, tests::three};

    /// A pretend Linear: what it has, and what has been said to it.
    #[derive(Default)]
    struct There {
        sessions: Value,
        heard: Vec<Value>,
        broken: bool,
    }

    async fn there() -> (String, Arc<Mutex<There>>) {
        let net = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", net.local_addr().unwrap());
        let state: Arc<Mutex<There>> = Arc::default();
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = net.accept().await {
                let mut got = Vec::new();
                let mut part = [0; 4096];
                let body = loop {
                    let n = c.read(&mut part).await.unwrap();
                    got.extend_from_slice(&part[..n]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let long = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ")?.parse().ok()).unwrap_or(0);
                    if body.len() >= long {
                        break (head.to_string(), body.to_string());
                    }
                };
                let (code, reply) = said(&mut shared.lock().unwrap(), &body.0, &body.1);
                let text = reply.to_string();
                let text = format!("HTTP/1.1 {code} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len());
                let _ = c.write_all(text.as_bytes()).await;
            }
        });
        (base, state)
    }

    fn said(t: &mut There, head: &str, body: &str) -> (u16, Value) {
        if head.starts_with("POST /oauth/token") {
            // "id:secret"
            let ok = head.contains("Basic aWQ6c2VjcmV0") && body.contains("client_credentials") && body.contains("app%3Aassignable");
            return if ok { (200, json!({"access_token": "T"})) } else { (400, json!({"error": "invalid_client"})) };
        }
        assert!(head.contains("Bearer T"), "{head}");
        let ask: Value = serde_json::from_str(body).unwrap();
        let query = ask["query"].as_str().unwrap();
        if t.broken {
            return (503, json!({}));
        }
        (200, match query {
            q if q == ME => json!({"data": {"viewer": {"id": "me", "displayName": "ada", "organization": {"name": "Verket"}}}}),
            q if q == SESSIONS => json!({"data": {"agentSessions": {"nodes": t.sessions}}}),
            q if q == STARTED => json!({"data": {"workflowStates": {"nodes": [{"id": "late", "position": 3.0}, {"id": "first", "position": 1.0}]}}}),
            _ => {
                t.heard.push(ask["variables"].clone());
                if ask["variables"]["input"]["agentSessionId"] == "gone" {
                    return (200, json!({"errors": [{"message": "Entity not found"}]}));
                }
                json!({"data": {}})
            }
        })
    }

    fn session(id: &str, app: &str, status: &str, words: Value) -> Value {
        json!({"id": id, "status": status, "url": "https://linear.app/s", "dismissedAt": null, "creator": {"name": "Kim"}, "appUser": {"id": app},
            "issue": {"id": "i", "identifier": "LIN-7", "title": "Rätta felet", "description": "Det kraschar.", "url": "https://linear.app/i",
                "delegate": {"id": "me"}, "state": {"type": "unstarted"}, "team": {"id": "t"}},
            "comment": null, "sourceComment": null, "activities": {"nodes": words}})
    }

    fn prompt(at: &str, text: &str, signal: Option<&str>) -> Value {
        json!({"createdAt": at, "signal": signal, "promptAuthor": {"name": "Kim"}, "content": {"body": text}})
    }

    #[tokio::test]
    async fn an_issue_there_and_back() {
        let (_dir, home, g) = three();
        let (base, state) = there().await;
        assert!(matches!(App::enter(&base, "id", "fel").await, Err(Wrong::Refused(_))));
        let app = App::enter(&base, "id", "secret").await.unwrap();
        assert_eq!((app.name.as_str(), app.workspace.as_str()), ("ada", "Verket"));

        // One that is new, one that is over and one for another app.
        state.lock().unwrap().sessions = json!([
            session("s", "me", "pending", json!([prompt("2026-01-01T10:00", "@ada kan du?", None)])),
            session("old", "me", "complete", json!([])),
            session("other", "them", "pending", json!([])),
        ]);
        look(&home, "ada", &app).await.unwrap();
        look(&home, "ada", &app).await.unwrap();
        let b = home.board(&g).unwrap();
        assert_eq!(b.issues.len(), 1);
        let i = b.issue(1).unwrap();
        assert_eq!((i.title.as_str(), i.agent.as_deref(), i.by.clone()), ("LIN-7 Rätta felet", Some("ada"), Who::Person("Kim".into())));
        assert_eq!(i.text, "Det kraschar.\n\n> @ada kan du?\n\nhttps://linear.app/i");
        let heard = std::mem::take(&mut state.lock().unwrap().heard);
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert_eq!((&heard[0]["input"]["agentSessionId"], &heard[0]["input"]["content"]["type"]), (&json!("s"), &json!("thought")));
        assert_eq!(heard[1], json!({"id": "i", "state": "first"}));

        // The answer waits while they are away, and is then said once.
        let c = home.claim(&g, "ada").unwrap();
        home.ended(&c, "ada", &End::Said("Rättat.".into()), "x").unwrap();
        state.lock().unwrap().broken = true;
        assert!(matches!(look(&home, "ada", &app).await, Err(Wrong::Away(_))));
        state.lock().unwrap().broken = false;
        look(&home, "ada", &app).await.unwrap();
        look(&home, "ada", &app).await.unwrap();
        let heard = std::mem::take(&mut state.lock().unwrap().heard);
        assert_eq!(heard, [json!({"input": {"agentSessionId": "s", "content": {"type": "response", "body": "Rättat."}}})]);

        // More from the person there wakes it, and a stop puts an end to it.
        let more = |w: Value| json!([session("s", "me", "active", w)]);
        let first = prompt("2026-01-01T10:00", "@ada kan du?", None);
        state.lock().unwrap().sessions = more(json!([prompt("2026-01-01T11:00", "En sak till", None), first]));
        look(&home, "ada", &app).await.unwrap();
        look(&home, "ada", &app).await.unwrap();
        let c = home.claim(&g, "ada").unwrap();
        assert_eq!(home.board(&g).unwrap().issue(1).unwrap().comments.iter().filter(|c| c.text == "En sak till").count(), 1);
        state.lock().unwrap().sessions = more(json!([first, prompt("2026-01-01T12:00", "", Some("stop"))]));
        look(&home, "ada", &app).await.unwrap();
        assert!(home.folder("ada").join("stop").exists());
        home.ended(&c, "ada", &End::Stopped, "x").unwrap();
        assert_eq!(home.board(&g).unwrap().issue(1).unwrap().status, Status::Waiting);
        look(&home, "ada", &app).await.unwrap();
        assert_eq!(state.lock().unwrap().heard.last().unwrap()["input"]["content"]["type"], "response");

        // A session that is gone does not stand in the way for ever.
        home.with_board(&g, |b| {
            let l = b.issues[0].link.as_mut().unwrap();
            l.session = "gone".into();
            l.out.push(Say { kind: "response".into(), text: "x".into() });
            Ok(())
        }).unwrap();
        look(&home, "ada", &app).await.unwrap();
        assert!(home.board(&g).unwrap().issues[0].link.as_ref().unwrap().out.is_empty());
    }
}
