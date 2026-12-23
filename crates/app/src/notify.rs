//! Notifications from the standing agents, with buttons that answer their
//! questions, through the desktop's own service for them.

use std::{collections::HashMap, sync::Arc};

use futures::StreamExt;
use loriner_core::{
    bots::{
        Home,
        work::{Note, Said, Tell},
    },
    event::Choice,
    words::tr,
};
use tokio::sync::mpsc;
use zbus::{Connection, MatchRule, MessageStream, Variant};

const PLACE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// What a notification that is on the screen is about.
struct Shown {
    bot: String,
    /// The conversation, or the issue of a group.
    open: String,
    ask: Option<String>,
}

/// Takes notes from any thread. `open` is called when the user wants to see
/// the conversation. Must be started in a runtime.
pub fn start(home: Home, open: impl Fn(String) + Send + Sync + 'static) -> Tell {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let shown = async { show(Connection::session().await?, home, rx, open).await };
        if let Err(e) = shown.await {
            // Without a desktop the notes are still in the list.
            eprintln!("loriner: {}: {e}", tr("notiser", "notifications"));
        }
    });
    Arc::new(move |n| {
        let _ = tx.send(n);
    })
}

async fn show(bus: Connection, home: Home, mut notes: mpsc::UnboundedReceiver<Note>, open: impl Fn(String)) -> zbus::Result<()> {
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(PLACE).path(PATH).build()?;
    let mut signals = MessageStream::for_match_rule(rule, &bus, None).await?;
    let mut shown: HashMap<u32, Shown> = HashMap::new();
    loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(n) = note else { return Ok(()) };
                if let Said::Answered(ask) = &n.what {
                    let old: Vec<u32> = shown.iter().filter(|(_, s)| s.ask.as_deref() == Some(ask.as_str())).map(|(id, _)| *id).collect();
                    for id in old {
                        shown.remove(&id);
                        let _ = bus.call_method(Some(PLACE), PATH, Some(PLACE), "CloseNotification", &(id,)).await;
                    }
                    continue;
                }
                match put_up(&bus, &n).await {
                    Ok(id) => {
                        let ask = if let Said::Asks { id, .. } = &n.what { Some(id.clone()) } else { None };
                        shown.insert(id, Shown { bot: n.bot, open: n.on.unwrap_or(n.session), ask });
                    }
                    // Perhaps the service is not there yet: the next one is tried anew.
                    Err(e) => eprintln!("loriner: {}: {e}", tr("notis", "notification")),
                }
            }
            Some(Ok(m)) = signals.next() => {
                let name = m.header().member().map(|m| m.to_string()).unwrap_or_default();
                if name == "NotificationClosed" {
                    if let Ok((id, _)) = m.body().deserialize::<(u32, u32)>() {
                        shown.remove(&id);
                    }
                } else if name == "ActionInvoked"
                    && let Ok((id, action)) = m.body().deserialize::<(u32, String)>()
                    && let Some(s) = shown.get(&id)
                {
                    match (action.as_str(), &s.ask) {
                        ("allow", Some(ask)) => drop(home.answer(&s.bot, ask, Choice::Once)),
                        ("deny", Some(ask)) => drop(home.answer(&s.bot, ask, Choice::Deny)),
                        _ => open(s.open.clone()),
                    }
                }
            }
        }
    }
}

async fn put_up(bus: &Connection, n: &Note) -> zbus::Result<u32> {
    let (title, text) = match &n.what {
        Said::Done(t) => (n.name.clone(), t),
        Said::Failed(t) => (format!("{} – {}", n.name, tr("det gick inte", "it did not work")), t),
        Said::Asks { text, .. } => (format!("{} – {}", n.name, tr("får jag?", "may I?")), text),
        Said::Answered(t) => (n.name.clone(), t),
    };
    let asks = matches!(n.what, Said::Asks { .. });
    let mut actions = vec!["default", tr("Öppna", "Open")];
    if asks {
        actions.extend(["allow", tr("Tillåt", "Allow"), "deny", tr("Neka", "Deny")]);
    }
    let hints = HashMap::from([
        ("desktop-entry", Variant::from(crate::app::APP_ID)),
        // One that asks stays until it is answered.
        ("urgency", Variant::from(if asks { 2u8 } else { 1u8 })),
    ]);
    let body = ("Loriner", 0u32, crate::app::APP_ID, title, clean(text), actions, hints, if asks { 0i32 } else { -1 });
    bus.call_method(Some(PLACE), PATH, Some(PLACE), "Notify", &body).await?.body().deserialize()
}

/// Markdown has no place in a notification, and markup has its own meaning.
fn clean(text: &str) -> String {
    let line = |l: &str| l.trim_start_matches(['#', '>', ' ']).replace("**", "").replace('`', "");
    let text = text.lines().map(line).filter(|l| !l.trim().is_empty() && !l.starts_with("```")).collect::<Vec<_>>().join("\n");
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Mutex, time::Duration};
    use zbus::{connection::Builder, object_server::SignalEmitter};

    #[test]
    fn only_words_are_left() {
        assert_eq!(clean("## Hej\n\n**a** <b> & `c`"), "Hej\na &lt;b&gt; &amp; c");
    }

    /// The desktop's side of it.
    struct Desktop {
        seen: mpsc::UnboundedSender<(String, Vec<String>)>,
        closed: mpsc::UnboundedSender<u32>,
        next: u32,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Desktop {
        #[allow(clippy::too_many_arguments)]
        fn notify(&mut self, _app: String, _old: u32, _icon: String, title: String, body: String, actions: Vec<String>, _hints: HashMap<String, zbus::OwnedVariant>, _time: i32) -> u32 {
            self.next += 1;
            let _ = self.seen.send((format!("{title}|{body}"), actions));
            self.next
        }

        fn close_notification(&self, id: u32) {
            let _ = self.closed.send(id);
        }

        #[zbus(signal)]
        async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, action: &str) -> zbus::Result<()>;
    }

    #[tokio::test]
    async fn buttons_answer_and_open() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home { root: dir.path().join("agents"), sessions: dir.path().join("sessions") };
        let asks = home.folder("ada").join("asks");
        std::fs::create_dir_all(&asks).unwrap();
        std::fs::write(asks.join("q1.json"), "{}").unwrap();

        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let (seen, mut sees) = mpsc::unbounded_channel();
        let (closed, mut closes) = mpsc::unbounded_channel();
        let desktop = Desktop { seen, closed, next: 0 };
        let theirs = Builder::unix_stream(a).server(zbus::Guid::generate()).p2p().serve_at(PATH, desktop).build();
        let ours = Builder::unix_stream(b).p2p().build();
        let (theirs, ours) = tokio::try_join!(theirs, ours).unwrap();

        let (tx, rx) = mpsc::unbounded_channel();
        let opened = Arc::new(Mutex::new(Vec::new()));
        let to = opened.clone();
        tokio::spawn(show(ours, home, rx, move |s| to.lock().unwrap().push(s)));
        let note = |what| Note { bot: "ada".into(), name: "Ada".into(), session: "s1".into(), on: None, what };

        tx.send(note(Said::Asks { id: "q1".into(), text: "rm <x>".into() })).unwrap();
        let (text, actions) = sees.recv().await.unwrap();
        assert_eq!(text, "Ada – may I?|rm &lt;x&gt;");
        assert_eq!(actions, ["default", "Open", "allow", "Allow", "deny", "Deny"]);
        let emitter = SignalEmitter::new(&theirs, PATH).unwrap();
        Desktop::action_invoked(&emitter, 1, "allow").await.unwrap();
        let answer = asks.join("q1.answer");
        for _ in 0..100 {
            if answer.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(std::fs::read_to_string(answer).unwrap(), "once");
        tx.send(note(Said::Answered("q1".into()))).unwrap();
        assert_eq!(closes.recv().await, Some(1));

        tx.send(note(Said::Done("Klart".into()))).unwrap();
        assert_eq!(sees.recv().await.unwrap().1, ["default", "Open"]);
        Desktop::action_invoked(&emitter, 2, "default").await.unwrap();
        for _ in 0..100 {
            if !opened.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(*opened.lock().unwrap(), ["s1"]);
    }
}
