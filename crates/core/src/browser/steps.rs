//! The one tool that agents have for it: a list of steps, done in order. Many
//! in one call spare the model the waiting, and what no step can do can be done
//! with JavaScript in the page. Errors are for the model.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{sync::Notify, time::sleep};

use super::{Line, SIZE, keeper::HELD, keys};
use crate::{
    event::Image,
    permission::{real, secret},
    tools::Outcome,
    wire::Spec,
    words::tr,
};

pub const NAME: &str = "browser";
const MOST: usize = 30_000;
/// The page's helpers, in a world that its own scripts cannot reach.
const PAGE: &str = include_str!("page.js");

pub fn spec() -> Spec {
    let s = |d: &str| json!({"type": "string", "description": d});
    let place = "The number of something from `read`, or a CSS selector";
    Spec {
        name: NAME.into(),
        description: "Use a web browser: for pages that need JavaScript, a login, a form or a click. It is your own, and keeps its tabs \
            and logins. The user can see it and take over, to sign in for example. The steps are done in order until one fails."
            .into(),
        schema: json!({"type": "object", "required": ["steps"], "additionalProperties": false, "properties": {"steps": {
            "type": "array", "description": "Each has one of these (`type` can have `in` too).",
            "items": {"type": "object", "additionalProperties": false, "properties": {
                "open": s("An address, or back, forward or reload."),
                "read": s("Get the text of a part of the page, by CSS selector: body for all. What can be used is numbered: [12 button: Save]."),
                "see": json!({"type": "boolean", "description": "Get a picture of what is in the window, 1280 x 800."}),
                "click": s(&format!("{place}, or a point: 640,400.")),
                "type": s("Text to write. In a select: the choice."),
                "in": s(&format!("{place}: the field to write in, instead of what is there. Without it: where the cursor is.")),
                "key": s("Enter, Control+a, ArrowDown …"),
                "js": s("JavaScript to run in the page. You get its value; it may use await."),
                "wait": s("Seconds, or JavaScript that is to become true, for 30 seconds at most."),
                "upload": s("A file in the working folder, for the file field in `in`."),
                "dialog": s("Answer the page's dialog: yes, no, or the text for a prompt."),
                "tab": s("The number of the tab to go to, new or close.")
            }}}}}),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Open(String),
    Read(String),
    See,
    Click(String),
    Type { text: String, at: Option<String> },
    Key(String),
    Js(String),
    Wait(String),
    Upload { path: PathBuf, at: String },
    Dialog(String),
    Tab(String),
}

pub fn parse(args: &Value, cwd: &Path) -> Result<Vec<Step>, String> {
    let steps = args["steps"].as_array().filter(|s| !s.is_empty()).ok_or("steps is missing")?;
    let one = |(i, v): (usize, &Value)| step(v, cwd).map_err(|e| format!("step {}: {e}", i + 1));
    steps.iter().enumerate().map(one).collect()
}

fn step(v: &Value, cwd: &Path) -> Result<Step, String> {
    let map = v.as_object().ok_or("not an object")?;
    // Numbers are as good as their digits.
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    let at = map.get("in").map(text).filter(|t| !t.is_empty());
    let mut rest = map.iter().filter(|(k, v)| *k != "in" && !v.is_null() && **v != json!(false));
    let (Some((name, v)), None) = (rest.next(), rest.next()) else { return Err("one thing in each step".into()) };
    let t = text(v);
    Ok(match name.as_str() {
        "open" => {
            if !["back", "forward", "reload", "about:blank"].contains(&t.as_str()) {
                let url = reqwest::Url::parse(t.trim()).map_err(|e| format!("open: {e}"))?;
                if !matches!(url.scheme(), "http" | "https") {
                    return Err("open: only http and https".into());
                }
            }
            Step::Open(t.trim().into())
        }
        "read" => Step::Read(if v == true { "body".into() } else { t }),
        "see" => Step::See,
        "click" => Step::Click(t.trim().into()),
        "type" => Step::Type { text: t, at },
        "key" => {
            keys::press(&t)?;
            Step::Key(t)
        }
        "js" => Step::Js(t),
        "wait" => Step::Wait(t),
        "upload" => {
            let path = real(cwd, &t);
            // To send a file away is more than to read it.
            if !(path.starts_with(cwd) || path.starts_with(super::all_downloads())) || secret(&path) {
                return Err("upload: only files in the working folder, and none with keys".into());
            }
            if !path.is_file() {
                return Err(format!("upload: {}: no such file", path.display()));
            }
            Step::Upload { path, at: at.ok_or("upload: `in` is missing")? }
        }
        "dialog" => Step::Dialog(if v == true { "yes".into() } else { t }),
        "tab" => Step::Tab(t),
        other => return Err(format!("{other}: no such step")),
    })
}

/// The sites that the steps go to by name.
pub fn hosts(steps: &[Step]) -> Vec<String> {
    let host = |s: &Step| match s {
        Step::Open(u) => reqwest::Url::parse(u).ok()?.host_str().map(str::to_string),
        _ => None,
    };
    steps.iter().filter_map(host).collect()
}

/// All of it, for the user to say yes or no to.
pub fn whole(steps: &[Step]) -> String {
    let one = |s: &Step| match s {
        Step::Open(u) => format!("{} {u}", tr("öppna", "open")),
        Step::Read(at) => format!("{} {at}", tr("läs", "read")).trim_end().to_string(),
        Step::See => tr("se sidan som en bild", "see the page as a picture").into(),
        Step::Click(at) => format!("{} {at}", tr("klicka på", "click")),
        Step::Type { text, at: Some(at) } => format!("{} \"{text}\" {} {at}", tr("skriv", "type"), tr("i", "in")),
        Step::Type { text, at: None } => format!("{} \"{text}\"", tr("skriv", "type")),
        Step::Key(k) => format!("{} {k}", tr("tryck", "press")),
        Step::Js(code) => format!("{}: {code}", tr("kör på sidan", "run on the page")),
        Step::Wait(t) => format!("{} {t}", tr("vänta på", "wait for")),
        Step::Upload { path, at } => format!("{} {} {} {at}", tr("ladda upp", "upload"), path.display(), tr("till", "to")),
        Step::Dialog(t) => format!("{} {t}", tr("svara på rutan:", "answer the dialog:")),
        Step::Tab(t) => format!("{} {t}", tr("fliken", "the tab")),
    };
    steps.iter().map(one).collect::<Vec<_>>().join("\n")
}

/// One line for the user.
pub fn title(steps: &[Step]) -> String {
    let one = |s: &Step| {
        let (word, what) = match s {
            Step::Open(u) => return u.trim_start_matches("https://").to_string(),
            Step::Read(_) => return "read".into(),
            Step::See => return "see".into(),
            Step::Click(t) => ("click", t),
            Step::Type { text, .. } => ("type", text),
            Step::Key(t) => ("key", t),
            Step::Js(t) => ("js", t),
            Step::Wait(t) => ("wait", t),
            Step::Upload { path, .. } => return format!("upload {}", path.file_name().unwrap_or_default().to_string_lossy()),
            Step::Dialog(t) => ("dialog", t),
            Step::Tab(t) => ("tab", t),
        };
        format!("{word} {}", what.lines().next().unwrap_or_default().chars().take(60).collect::<String>())
    };
    steps.iter().map(one).collect::<Vec<_>>().join(" · ")
}

/// Why a step came to nothing.
enum Halt {
    Dialog,
    Error(String),
}

impl From<String> for Halt {
    fn from(e: String) -> Self {
        Halt::Error(e)
    }
}

impl From<&str> for Halt {
    fn from(e: &str) -> Self {
        Halt::Error(e.into())
    }
}

type Done<T> = Result<T, Halt>;

/// What the browser has told while nobody asked.
#[derive(Default)]
struct Told {
    /// By session: what is asked in the page.
    dialogs: Mutex<HashMap<String, String>>,
    asked: Notify,
    notes: Mutex<Vec<String>>,
}

/// One conversation's own part of a browser.
pub struct Browser {
    line: Line,
    told: Arc<Told>,
    /// The tabs that have been spoken to, and their sessions.
    sessions: HashMap<String, String>,
    known: Vec<String>,
    /// The tab that the steps are done in.
    tab: String,
}

impl Browser {
    /// `who`: tabs belong to a conversation, and are there the next time.
    pub async fn open(profile: &Path, who: &str) -> Result<Self, String> {
        let (line, mut events) = Line::open(profile).await?;
        let told = Arc::new(Told::default());
        let (ears, mouth) = (told.clone(), line.clone());
        tokio::spawn(async move {
            while let Some(v) = events.recv().await {
                ears.hear(&v, &mouth);
            }
        });
        let mut b = Self { line, told, sessions: HashMap::new(), known: Vec::new(), tab: String::new() };
        let tabs = b.line.call(None, "Keeper.hello", json!({"who": who})).await?;
        b.known = ids(&tabs);
        b.tab = b.known.last().cloned().ok_or("the browser has no tab")?;
        Ok(b)
    }

    pub fn is_open(&self) -> bool {
        self.line.is_open()
    }

    pub async fn run(&mut self, steps: &[Step], pictures: bool) -> Outcome {
        let mut out = Outcome::default();
        let mut lines = Vec::new();
        for (i, s) in steps.iter().enumerate() {
            // While the user drives, everybody waits.
            let done = match self.line.patiently(None, "Keeper.wait", json!({})).await {
                Ok(_) => self.step(s, pictures, &mut out.image).await,
                Err(e) => Err(e.into()),
            };
            match done {
                Ok(t) if t.is_empty() => {}
                Ok(t) => lines.push(t),
                // It is told below, and answered by the next step.
                Err(Halt::Dialog) => {}
                Err(Halt::Error(e)) => {
                    let e = if e == HELD { "the user took over the browser in the middle of this, and may have changed the page".into() } else { e };
                    let at = if steps.len() > 1 { format!("Step {} failed", i + 1) } else { "Failed".into() };
                    lines.push(format!("{at}: {e}"));
                    out.failed = true;
                    break;
                }
            }
        }
        lines.extend(self.told.notes.lock().unwrap().drain(..));
        lines.push(self.whereabouts().await);
        out.text = lines.join("\n");
        out
    }

    /// The page it ended on, for the model to know where it is.
    async fn whereabouts(&mut self) -> String {
        if let Some(d) = self.dialog() {
            return format!("(The page waits for an answer to its dialog: {d})");
        }
        let tabs = self.line.call(None, "Keeper.tabs", json!({})).await.unwrap_or_default();
        let mut tabs = tabs.as_array().cloned().unwrap_or_default();
        // The list is a little behind; the page itself knows.
        if let Ok(now) = self.evaluate("[location.href, document.title]", false).await
            && let Some(t) = tabs.iter_mut().find(|t| t["id"] == self.tab.as_str())
        {
            (t["url"], t["title"]) = (now[0].clone(), now[1].clone());
        }
        let one = |t: &Value| {
            let title = t["title"].as_str().filter(|n| !n.is_empty()).map(|n| format!(" \"{n}\"")).unwrap_or_default();
            format!("{}{title}", t["url"].as_str().unwrap_or_default())
        };
        match &tabs[..] {
            [t] => format!("(At {})", one(t)),
            many => {
                let line = |(i, t): (usize, &Value)| format!("{} {} {}", if t["id"] == self.tab.as_str() { "→" } else { " " }, i + 1, one(t));
                format!("(Tabs:\n{})", many.iter().enumerate().map(line).collect::<Vec<_>>().join("\n"))
            }
        }
    }

    fn dialog(&self) -> Option<String> {
        self.told.dialogs.lock().unwrap().get(self.sessions.get(&self.tab)?).cloned()
    }

    /// The session with the tab that is in front, begun if it is new.
    async fn session(&mut self) -> Done<String> {
        let tabs = ids(&self.line.call(None, "Keeper.tabs", json!({})).await?);
        // One that the page has opened is where things go on.
        if let Some(new) = tabs.iter().rfind(|t| !self.known.contains(t)) {
            self.tab.clone_from(new);
        } else if !tabs.contains(&self.tab) {
            self.tab = match tabs.last() {
                Some(t) => t.clone(),
                None => ids(&self.line.call(None, "Keeper.new", json!({})).await?).pop().ok_or("the browser has no tab")?,
            };
        }
        self.known = tabs;
        if let Some(s) = self.sessions.get(&self.tab) {
            return Ok(s.clone());
        }
        let made = self.line.call(None, "Target.attachToTarget", json!({"targetId": self.tab, "flatten": true})).await?;
        let s = made["sessionId"].as_str().ok_or("the tab cannot be reached")?.to_string();
        self.line.call(Some(&s), "Page.enable", json!({})).await?;
        self.line.call(Some(&s), "Emulation.setDeviceMetricsOverride", json!({"width": SIZE.0, "height": SIZE.1, "deviceScaleFactor": 1, "mobile": false})).await?;
        self.sessions.insert(self.tab.clone(), s.clone());
        Ok(s)
    }

    /// Ask the page something. A dialog stops the page, and the answer with it.
    async fn page(&mut self, method: &str, params: Value) -> Done<Value> {
        let s = self.session().await?;
        let told = self.told.clone();
        let asked = told.asked.notified();
        if self.dialog().is_some() {
            return Err("the page has a dialog open: answer it with `dialog` first".into());
        }
        let call = self.line.call(Some(&s), method, params);
        tokio::pin!(call, asked);
        loop {
            tokio::select! {
                r = &mut call => return Ok(r?),
                () = &mut asked => {
                    if self.dialog().is_some() {
                        return Err(Halt::Dialog);
                    }
                    asked.set(told.asked.notified());
                }
            }
        }
    }

    /// Run something in the page, as the page itself or as one of our helpers.
    async fn evaluate(&mut self, code: &str, ours: bool) -> Done<Value> {
        let mut params = json!({"expression": code, "awaitPromise": true, "returnByValue": true, "userGesture": true, "replMode": !ours});
        if ours {
            let tree = self.page("Page.getFrameTree", json!({})).await?;
            let world = json!({"frameId": tree["frameTree"]["frame"]["id"], "worldName": "loriner"});
            params["contextId"] = self.page("Page.createIsolatedWorld", world).await?["executionContextId"].clone();
            params["expression"] = json!(format!("{PAGE}\nloriner.{code}"));
        }
        let r = self.page("Runtime.evaluate", params).await?;
        let e = &r["exceptionDetails"];
        if e.is_null() {
            let r = &r["result"];
            return Ok(r.get("value").or(r.get("unserializableValue")).or(r.get("description")).cloned().unwrap_or_default());
        }
        let what = [&e["exception"]["description"], &e["exception"]["value"], &e["text"]].into_iter().find_map(Value::as_str);
        Err(what.unwrap_or("it failed").into())
    }

    /// Until the page has come to rest, or for so long.
    async fn settle(&mut self, most: Duration) -> Done<()> {
        let until = tokio::time::Instant::now() + most;
        sleep(Duration::from_millis(120)).await;
        while tokio::time::Instant::now() < until {
            match self.evaluate("document.readyState", false).await {
                Ok(v) if v == "complete" => return Ok(()),
                Err(Halt::Dialog) => return Err(Halt::Dialog),
                // Between two pages there is nobody to ask.
                _ => sleep(Duration::from_millis(100)).await,
            }
        }
        Ok(())
    }

    async fn step(&mut self, s: &Step, pictures: bool, image: &mut Option<Image>) -> Done<String> {
        const A_WHILE: Duration = Duration::from_secs(8);
        match s {
            Step::Open(to) => {
                match to.as_str() {
                    "reload" => drop(self.page("Page.reload", json!({})).await?),
                    "back" | "forward" => {
                        let h = self.page("Page.getNavigationHistory", json!({})).await?;
                        let at = h["currentIndex"].as_i64().unwrap_or(0) + if to == "back" { -1 } else { 1 };
                        let entry = usize::try_from(at).ok().and_then(|at| h["entries"].get(at)).ok_or("there is no page in that direction")?;
                        self.page("Page.navigateToHistoryEntry", json!({"entryId": entry["id"]})).await?;
                    }
                    url => {
                        let r = self.page("Page.navigate", json!({"url": url})).await?;
                        // What is saved is not shown.
                        if let Some(e) = r["errorText"].as_str().filter(|_| r["isDownload"] != true) {
                            return Err(e.into());
                        }
                    }
                }
                self.settle(Duration::from_secs(20)).await?;
                Ok(String::new())
            }
            Step::Read(at) => {
                let v = self.evaluate(&format!("read({})", json!(at)), true).await?;
                let text = v.as_str().unwrap_or_default();
                let end = crate::tools::floor(text, MOST);
                Ok(if end < text.len() { format!("{}\n(cut here: {} bytes more)", &text[..end], text.len() - end) } else { text.into() })
            }
            Step::See => {
                if !pictures {
                    return Err("this model cannot see pictures: use `read`".into());
                }
                let r = self.page("Page.captureScreenshot", json!({"format": "jpeg", "quality": 80})).await?;
                *image = Some(Image { media: "image/jpeg".into(), base64: r["data"].as_str().unwrap_or_default().into() });
                Ok("(The picture is of the window.)".into())
            }
            Step::Click(at) => {
                let (x, y) = match point(at) {
                    Some(p) => p,
                    None => {
                        let p = self.evaluate(&format!("place({})", json!(at)), true).await?;
                        (p[0].as_f64().ok_or("it has no place")?, p[1].as_f64().ok_or("it has no place")?)
                    }
                };
                for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
                    let button = if kind == "mouseMoved" { "none" } else { "left" };
                    self.page("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": 1})).await?;
                }
                self.settle(A_WHILE).await?;
                Ok(String::new())
            }
            Step::Type { text, at } => {
                let by_hand = match at {
                    Some(at) => self.evaluate(&format!("ready({}, {})", json!(at), json!(text)), true).await? == true,
                    None => true,
                };
                if by_hand && text.is_empty() {
                    self.press("Delete").await?;
                } else if by_hand {
                    self.page("Input.insertText", json!({"text": text})).await?;
                }
                Ok(String::new())
            }
            Step::Key(k) => {
                self.press(k).await?;
                self.settle(A_WHILE).await?;
                Ok(String::new())
            }
            Step::Js(code) => {
                let v = self.evaluate(code, false).await?;
                self.settle(A_WHILE).await?;
                let text = v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, str::to_string);
                Ok(text[..crate::tools::floor(&text, MOST)].into())
            }
            Step::Wait(for_) => {
                if let Ok(s) = for_.trim().parse::<f64>() {
                    sleep(Duration::from_secs_f64(s.clamp(0.0, 30.0))).await;
                    return Ok(String::new());
                }
                let code = format!("!!({for_})");
                let mut why = String::new();
                for _ in 0..150 {
                    match self.evaluate(&code, false).await {
                        Ok(v) if v == true => return Ok(String::new()),
                        Ok(_) => why.clear(),
                        Err(Halt::Error(e)) => why = format!(" ({e})"),
                        Err(d) => return Err(d),
                    }
                    sleep(Duration::from_millis(200)).await;
                }
                Err(format!("it did not become true in 30 seconds{why}").into())
            }
            Step::Upload { path, at } => {
                let tree = self.page("Page.getFrameTree", json!({})).await?;
                let world = json!({"frameId": tree["frameTree"]["frame"]["id"], "worldName": "loriner"});
                let context = self.page("Page.createIsolatedWorld", world).await?["executionContextId"].clone();
                let code = format!("{PAGE}\nloriner.find({})", json!(at));
                let r = self.page("Runtime.evaluate", json!({"expression": code, "contextId": context})).await?;
                if let Some(e) = r["exceptionDetails"]["exception"]["value"].as_str() {
                    return Err(e.into());
                }
                self.page("DOM.setFileInputFiles", json!({"files": [path], "objectId": r["result"]["objectId"]})).await?;
                Ok(String::new())
            }
            Step::Dialog(answer) => {
                let s = self.session().await?;
                self.dialog().ok_or("the page has no dialog open")?;
                let params = match answer.as_str() {
                    "no" => json!({"accept": false}),
                    "yes" => json!({"accept": true}),
                    text => json!({"accept": true, "promptText": text}),
                };
                self.line.call(Some(&s), "Page.handleJavaScriptDialog", params).await?;
                self.told.dialogs.lock().unwrap().remove(&s);
                self.settle(A_WHILE).await?;
                Ok(String::new())
            }
            Step::Tab(to) => {
                self.session().await?;
                match to.trim() {
                    "new" => {
                        let all = ids(&self.line.call(None, "Keeper.new", json!({})).await?);
                        self.tab = all.into_iter().rfind(|t| !self.known.contains(t)).ok_or("no new tab")?;
                        self.known.push(self.tab.clone());
                    }
                    // Without any tab the browser would end.
                    "close" if self.known.len() < 2 => drop(self.page("Page.navigate", json!({"url": "about:blank"})).await?),
                    "close" => {
                        self.line.call(None, "Target.closeTarget", json!({"targetId": self.tab})).await?;
                        self.sessions.remove(&self.tab);
                        self.known.retain(|t| *t != self.tab);
                        self.tab = self.known.last().cloned().unwrap_or_default();
                        sleep(Duration::from_millis(100)).await;
                    }
                    n => {
                        let n = n.parse::<usize>().ok().and_then(|n| self.known.get(n.checked_sub(1)?)).ok_or(format!("there is no tab {n}"))?;
                        self.tab.clone_from(n);
                    }
                }
                Ok(String::new())
            }
        }
    }

    async fn press(&mut self, k: &str) -> Done<()> {
        for one in keys::press(k)? {
            self.page("Input.dispatchKeyEvent", one).await?;
        }
        Ok(())
    }
}

impl Told {
    fn hear(&self, v: &Value, line: &Line) {
        let (p, session) = (&v["params"], v["sessionId"].as_str().unwrap_or_default());
        match v["method"].as_str().unwrap_or_default() {
            // To leave a page is what was asked for.
            "Page.javascriptDialogOpening" if p["type"] == "beforeunload" => {
                line.send(Some(session), "Page.handleJavaScriptDialog", json!({"accept": true}));
            }
            "Page.javascriptDialogOpening" => {
                let what = format!("{} {}", p["type"].as_str().unwrap_or_default(), p["message"]);
                self.dialogs.lock().unwrap().insert(session.into(), what);
                self.asked.notify_waiters();
            }
            "Page.javascriptDialogClosed" => drop(self.dialogs.lock().unwrap().remove(session)),
            "Browser.downloadProgress" if p["state"] == "completed" => {
                if let Some(f) = p["filePath"].as_str() {
                    self.notes.lock().unwrap().push(format!("(Saved: {f})"));
                }
            }
            "Browser.downloadProgress" if p["state"] == "canceled" => self.notes.lock().unwrap().push("(A file could not be saved.)".into()),
            _ => {}
        }
    }
}

fn ids(tabs: &Value) -> Vec<String> {
    tabs.as_array().into_iter().flatten().filter_map(|t| t["id"].as_str().map(str::to_string)).collect()
}

fn point(at: &str) -> Option<(f64, f64)> {
    let (x, y) = at.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_sees_all_that_is_asked() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("cv.pdf"), "x").unwrap();
        let args = json!({"steps": [{"open": "https://example.com/a?b=c"}, {"type": "hi", "in": "3"}, {"upload": "cv.pdf", "in": "4"}, {"js": "a()\nb()"}]});
        let text = whole(&parse(&args, &real(dir.path(), ".")).unwrap());
        for part in ["https://example.com/a?b=c", "\"hi\"", " 3\n", "cv.pdf", " 4\n", "a()\nb()"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        for bad in [json!([]), json!([{"open": "file:///etc/passwd"}]), json!([{"upload": "/etc/passwd", "in": "4"}]), json!([{"open": "http://a", "click": "b"}])] {
            assert!(parse(&json!({"steps": bad}), dir.path()).is_err());
        }
    }
}
