//! A real browser, on pages of our own. Skipped where none is installed.

use std::{path::PathBuf, time::Duration};

use loriner_core::browser::{
    self, Line, keeper,
    steps::{Browser, parse},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const FORM: &str = r#"<!doctype html><title>Form</title><h1>Sign up</h1>
<style>.gone { display: none }</style><p class=gone>secret words</p>
<label>Name <input name=n></label> <input type=password value=hush aria-label=Pass>
<select aria-label=Land><option>Norge<option>Sverige</select> <input type=date aria-label=Day> <input type=file aria-label=File>
<label><input type=checkbox id=c> Yes to all</label>
<button onclick="document.title = [document.querySelector('[name=n]').value, document.querySelector('select').value, document.querySelector('[type=date]').value, c.checked].join('/')">Send</button>
<button onclick="this.textContent = confirm('Sure?') ? 'Did it' : 'Did not'">Risky</button>
<a href="/two" target=_blank>Two</a> <a href="/file">Save</a>
<div id=shadow></div><iframe srcdoc="<button onclick='top.document.title = 1 + 1'>Within</button>"></iframe>
<div style="position:relative"><button id=under>Under</button><div style="position:absolute;inset:0" id=over></div></div>
<script>document.getElementById('shadow').attachShadow({mode: 'open'}).innerHTML = '<button onclick="document.title = `shadow`">Dark</button>'</script>"#;

async fn site() -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut b = vec![0; 8000];
                let n = s.read(&mut b).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&b[..n]).into_owned();
                let (more, body) = match head.split(' ').nth(1).unwrap_or("/") {
                    "/two" => ("Set-Cookie: who=me; Max-Age=9999\r\n", "<title>Two</title><p>The second page".to_string()),
                    "/who" => ("", format!("<title>Who</title>{}", if head.contains("who=me") { "known" } else { "stranger" })),
                    "/file" => ("Content-Disposition: attachment; filename=\"a.txt\"\r\n", "saved".into()),
                    _ => ("", FORM.into()),
                };
                let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{more}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = s.write_all(reply.as_bytes()).await;
            });
        }
    });
    at
}

fn keep(profile: PathBuf) -> tokio::task::JoinHandle<Result<(), String>> {
    let mut programs = browser::programs();
    // One that is installed but cannot start does not stand in the way.
    programs.insert(0, "/bin/false".into());
    tokio::spawn(async move { keeper::run(&profile, &programs, Duration::from_secs(60)).await })
}

async fn there(profile: &std::path::Path) {
    for _ in 0..600 {
        if browser::is_going(profile) {
            return;
        }
        if let Ok(why) = std::fs::read_to_string(profile.join("why")) {
            panic!("the browser did not start: {why}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the browser did not start");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this program, and nothing else runs yet.
    unsafe {
        for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"), ("XDG_CONFIG_HOME", "config")] {
            std::env::set_var(k, dir.path().join(v));
        }
    }
    if browser::program().is_none() {
        eprintln!("no browser here");
        return;
    }
    std::fs::write(dir.path().join("up.txt"), "x").unwrap();
    let profile = dir.path().join("ada/browser");
    let site = site().await;

    // Why it does not start is told.
    let bad = dir.path().join("bad");
    std::fs::write(&bad, "#!/bin/sh\necho 'FATAL: no sandbox' >&2\necho bye >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&bad, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let e = keeper::run(&dir.path().join("bo/browser"), &[bad], Duration::from_secs(60)).await.unwrap_err();
    assert!(e.ends_with("bad: FATAL: no sandbox"), "{e}");

    let kept = keep(profile.clone());
    there(&profile).await;
    let mut b = Browser::open(&profile, "one").await.unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    macro_rules! go {
        ($b:expr, $($step:tt),*) => {{
            let steps = parse(&json!({"steps": [$($step),*]}), &cwd).unwrap();
            let o = $b.run(&steps, true).await;
            println!("{}\n", o.text);
            o
        }};
    }

    let o = go!(b, {"open": site}, {"read": "body"});
    assert!(go!(b, {"js": "[innerWidth, innerHeight]"}).text.starts_with("[1280,800]"));
    for w in ["# Sign up", "field \"Name\" = \"\"", "= \"(hidden)\"", "select \"Land\" = \"Norge\"", "checkbox: Yes to all, off", "link: Two", "button: Dark", "button: Within"] {
        assert!(o.text.contains(w), "{w}");
    }
    assert!(!o.text.contains("secret words") && !o.text.contains("hush") && o.text.ends_with("\"Form\")"));
    let number = |what: &str| o.text.split('[').find(|p| p.contains(what)).unwrap().split(' ').next().unwrap().to_string();

    let done = go!(b, {"type": "Åsa", "in": (number("\"Name\""))}, {"type": "Sverige", "in": "select"}, {"type": "2026-12-24", "in": "[type=date]"},
        {"click": "#c"}, {"click": (number("Send"))}, {"js": "document.title"});
    assert!(done.text.starts_with("Åsa/Sverige/2026-12-24/true"), "{}", done.text);
    let done = go!(b, {"click": (number("Within"))}, {"js": "document.title"}, {"click": (number("Dark"))}, {"js": "document.title"});
    assert!(done.text.starts_with("2\nshadow"));
    let done = go!(b, {"upload": "up.txt", "in": "[type=file]"}, {"js": "document.querySelector('[type=file]').files[0].name"});
    assert!(done.text.starts_with("up.txt"));

    // What goes wrong says why, and the rest is not done.
    let done = go!(b, {"click": "#under"}, {"js": "document.title = 'no'"});
    assert!(done.failed && done.text.contains("Step 1 failed: something lies on top of it: <div") && !done.text.contains("\"no\""));
    assert!(go!(b, {"click": "99"}).text.contains("read the page first"));
    assert!(go!(b, {"js": "nope()"}).text.contains("ReferenceError"));
    assert!(parse(&json!({"steps": [{"open": "file:///etc/passwd"}]}), &cwd).is_err());
    assert!(parse(&json!({"steps": [{"upload": "/etc/passwd", "in": "a"}]}), &cwd).is_err());
    go!(b, {"js": "location.href = 'file:///etc/passwd'"}, {"wait": "0.3"});
    assert!(go!(b, {"js": "location.href"}).text.starts_with(&site));

    // A question in the page.
    let done = go!(b, {"click": (number("Risky"))});
    assert!(!done.failed && done.text.contains("waits for an answer to its dialog: confirm \"Sure?\""));
    assert!(go!(b, {"js": "1"}).failed);
    assert!(go!(b, {"dialog": "yes"}, {"read": "body"}).text.contains("button: Did it"));

    // A picture, a file that is saved, and a page that opens another.
    assert!(go!(b, {"see": true}).image.unwrap().base64.len() > 1000);
    let done = go!(b, {"click": "a[href='/file']"}, {"wait": 0.5});
    let file = done.text.split("(Saved: ").nth(1).unwrap().split(')').next().unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "saved");
    let done = go!(b, {"click": "a[target]"}, {"read": "body"});
    assert!(done.text.contains("The second page") && done.text.contains("→ 2 "), "{}", done.text);
    assert!(go!(b, {"tab": "close"}, {"js": "document.title"}).text.contains("shadow"));

    // Another conversation has its own tab but the same logins.
    let mut c = Browser::open(&profile, "two").await.unwrap();
    assert!(go!(c, {"open": (format!("{site}/who"))}, {"read": "body"}).text.starts_with("known"));

    // The user looks on and takes over: the agent waits until it is free.
    let (window, mut events) = Line::to(&profile).await.unwrap();
    let tabs = window.call(None, "Keeper.tabs", json!({})).await.unwrap();
    assert_eq!(tabs.as_array().unwrap().len(), 2);
    let tab = tabs.as_array().unwrap().iter().find(|t| t["who"] == "two").unwrap()["id"].clone();
    let s = window.call(None, "Target.attachToTarget", json!({"targetId": tab, "flatten": true})).await.unwrap();
    let s = s["sessionId"].as_str().unwrap();
    window.call(Some(s), "Page.enable", json!({})).await.unwrap();
    window.call(Some(s), "Page.startScreencast", json!({"format": "jpeg"})).await.unwrap();
    let frame = async { loop { if events.recv().await.unwrap()["method"] == "Page.screencastFrame" { break } } };
    tokio::time::timeout(Duration::from_secs(5), frame).await.expect("the page is shown");
    window.call(None, "Keeper.hold", json!({"on": true})).await.unwrap();
    let agent = tokio::spawn(async move {
        let o = c.run(&parse(&json!({"steps": [{"js": "document.title"}]}), "/".as_ref()).unwrap(), true).await;
        (c, o)
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!agent.is_finished());
    let set = json!({"expression": "document.title = 'by the user'"});
    let _: Value = window.call(Some(s), "Runtime.evaluate", set).await.unwrap();
    drop((window, events));
    let (c, o) = agent.await.unwrap();
    assert!(o.text.starts_with("by the user"), "{}", o.text);

    // It ends when it is told to, and remembers who it was the next time.
    drop((b, c));
    let p = profile.clone();
    tokio::task::spawn_blocking(move || browser::quit(&p)).await.unwrap();
    kept.await.unwrap().unwrap();
    assert!(!browser::is_going(&profile));
    let kept = keep(profile.clone());
    there(&profile).await;
    let mut b = Browser::open(&profile, "three").await.unwrap();
    assert!(go!(b, {"open": (format!("{site}/who"))}, {"read": "body"}).text.starts_with("known"));
    drop(b);
    tokio::task::spawn_blocking(move || browser::quit(&profile)).await.unwrap();
    kept.await.unwrap().unwrap();
}
