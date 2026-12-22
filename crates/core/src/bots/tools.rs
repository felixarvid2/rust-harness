//! What a standing agent can do besides the usual: remember, learn, wake
//! itself, look back and write to the others. Errors are for the model.

use jiff::ZonedDateTime;
use serde_json::{Value, json};

use super::{From, HOPS, Home, Item, Work, when};
use crate::{session, tools::Outcome, transcript::Entry, wire::Spec};

/// Reminders to itself that may wait at the same time.
const REMINDERS: usize = 10;

pub fn specs(talks: bool) -> Vec<Spec> {
    let spec = |name: &str, description: &str, required: &[&str], properties: Value| Spec {
        name: name.into(),
        description: description.into(),
        schema: json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false}),
    };
    let s = |d: &str| json!({"type": "string", "description": d});
    let mut all = vec![
        spec("remember", "Change your memory, which you are given every time you wake. `text` alone adds a line; `old` with `text` \
            puts text in place of what is there; `old` with an empty text takes it away. Keep it short: it is limited.",
            &["text"], json!({"text": s("What to remember."), "old": s("Exactly what is there now, to change or remove.")})),
        spec("skill", "Read one of your skills.", &["name"], json!({"name": s("As in your list of skills.")})),
        spec("save_skill", "Save how something is done, so that you can do it again: a new skill, or a better text for one you have.",
            &["name", "description", "text"], json!({
                "name": s("A few words."), "description": s("One line: what it is for and when to use it."),
                "text": s("The steps, with commands, paths and what to look out for, in Markdown.")})),
        spec("remind", "Wake yourself once at a later time, with a note of what to do then.",
            &["at", "text"], json!({"at": s("\"in 30m\", \"in 2h\", \"15:00\" or \"2026-12-24 15:00\"."),
                "text": s("What you are to do then. You will not remember more than this and your memory.")})),
        spec("recall", "Search in your earlier conversations and runs. Gives the places where all the words are found.",
            &["query"], json!({"query": s("One or a few words.")})),
    ];
    if talks {
        all.push(spec("message_agent", "Write to another agent. It reads it when it can, and may write back later: do not wait for it.",
            &["to", "text"], json!({"to": s("Its id, from the list of agents."),
                "text": s("Everything it needs to know: it has not seen your work.")})));
    }
    all
}

pub fn knows(name: &str) -> bool {
    ["remember", "skill", "save_skill", "remind", "recall", "message_agent"].contains(&name)
}

/// One line about a call, for the transcript.
pub fn title(args: &Value) -> String {
    let of = |k: &str| args[k].as_str().filter(|s| !s.is_empty());
    let line = ["name", "to", "at", "query", "text", "old"].iter().find_map(|k| of(k)).unwrap_or_default();
    line.lines().next().unwrap_or_default().chars().take(120).collect()
}

pub fn call(w: &Work, name: &str, args: &Value) -> Outcome {
    match act(w, name, args) {
        Ok(text) => Outcome { text, ..Outcome::default() },
        Err(e) => Outcome::failed(e),
    }
}

fn act(w: &Work, name: &str, args: &Value) -> Result<String, String> {
    let home = &w.home;
    let of = |k: &str| args[k].as_str().unwrap_or_default().trim();
    match name {
        "remember" => {
            let memory = home.memory(&w.id);
            let (old, text) = (of("old"), of("text"));
            let new = match (old, text) {
                ("", "") => return Err("nothing to remember".into()),
                ("", text) => format!("{}\n{}", memory.trim_end(), if text.starts_with(['-', '#']) { text.into() } else { format!("- {text}") }),
                (old, text) => {
                    if !memory.contains(old) {
                        return Err(format!("that is not in the memory, which is:\n\n{memory}"));
                    }
                    let changed = memory.replacen(old, text, 1);
                    // What is taken away leaves no lonely dash behind.
                    changed.lines().filter(|l| l.trim() != "-").collect::<Vec<_>>().join("\n")
                }
            };
            home.remember(&w.id, &new)?;
            Ok("Remembered.".into())
        }
        "skill" => home.skill(&w.id, of("name")).ok_or_else(|| {
            let names: Vec<String> = home.skills(&w.id).into_iter().map(|s| s.name).collect();
            format!("no such skill. There are: {}", if names.is_empty() { "none".into() } else { names.join(", ") })
        }),
        "save_skill" => home.save_skill(&w.id, of("name"), of("description"), of("text")).map(|n| format!("Saved as {n}.")),
        "remind" => {
            let text = of("text");
            if text.is_empty() {
                return Err("write what you are to do then".into());
            }
            let own = home.inbox(&w.id).into_iter().filter(|(_, i)| i.from == From::Itself).count();
            if own >= REMINDERS {
                return Err(format!("{REMINDERS} reminders are waiting already"));
            }
            let at = when::at(of("at"), &ZonedDateTime::now())?;
            home.put(&w.id, &Item {
                from: From::Itself,
                title: text.lines().next().unwrap_or_default().chars().take(60).collect(),
                text: text.into(),
                at: at.timestamp().as_second().max(0) as u64,
                hops: w.hops,
            })?;
            Ok(format!("You will be woken {}.", at.strftime("%A %Y-%m-%d %H:%M")))
        }
        "recall" => recall(home, &w.id, of("query")),
        "message_agent" => {
            let me = home.load(&w.id)?;
            if !me.talks {
                return Err("the user has not let you write to other agents".into());
            }
            if w.hops >= HOPS {
                return Err("this has gone between agents long enough: tell the user instead".into());
            }
            let (to, text) = (of("to"), of("text"));
            if to == w.id {
                return Err("that is you: use remind".into());
            }
            if text.is_empty() {
                return Err("the message is empty".into());
            }
            if home.load(to)?.paused {
                return Err(format!("{to} is paused by the user"));
            }
            home.put(to, &Item {
                from: From::Agent(w.id.clone()),
                title: text.lines().next().unwrap_or_default().chars().take(60).collect(),
                text: text.into(),
                at: 0,
                hops: w.hops + 1,
            })?;
            Ok(format!("Sent to {to}. An answer, if any, comes another time you are woken."))
        }
        _ => Err("no such tool".into()),
    }
}

fn recall(home: &Home, id: &str, query: &str) -> Result<String, String> {
    const MOST: usize = 12;
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return Err("write something to search for".into());
    }
    let mut found = Vec::new();
    for m in session::list_in(&home.sessions).into_iter().filter(|m| m.agent.as_deref() == Some(id)) {
        let Ok(s) = session::Session::load_from(home.sessions.clone(), &m.id) else { continue };
        for e in &s.transcript.entries {
            let (who, text) = match e {
                Entry::User { text, .. } => ("asked", text),
                Entry::Text(t) => ("you", t),
                _ => continue,
            };
            let low = text.to_lowercase();
            if !words.iter().all(|w| low.contains(w)) {
                continue;
            }
            // Around the first of the words. Lower case may differ in length.
            let at = low.find(&words[0]).map_or(0, |i| low[..i].chars().count());
            let around: String = text.chars().skip(at.saturating_sub(200)).take(600).collect();
            let day = super::zoned(m.updated).strftime("%Y-%m-%d %H:%M").to_string();
            found.push(format!("## {day}, {} ({who})\n{}", m.title, around.trim()));
            if found.len() == MOST {
                return Ok(found.join("\n\n"));
            }
        }
    }
    Ok(if found.is_empty() { "Nothing found.".into() } else { found.join("\n\n") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::{Bot, tests::{bot, home}};

    #[test]
    fn it_remembers_and_wakes() {
        let (_dir, home) = home();
        let me = home.create(bot("A")).unwrap();
        home.create(bot("B")).unwrap();
        let mut w = Work { home: home.clone(), id: "a".into(), brief: String::new(), allow: vec![], hops: 0 };
        let ok = |w: &Work, name: &str, args: Value| {
            let o = call(w, name, &args);
            assert!(!o.failed, "{name}: {}", o.text);
            o.text
        };
        ok(&w, "remember", json!({"text": "gillar te"}));
        ok(&w, "remember", json!({"text": "- bor i Umeå"}));
        ok(&w, "remember", json!({"text": "kaffe", "old": "te"}));
        ok(&w, "remember", json!({"text": "", "old": "bor i Umeå"}));
        assert_eq!(home.memory("a"), "- gillar kaffe");
        assert!(call(&w, "remember", &json!({"text": "x", "old": "saknas"})).failed);

        ok(&w, "save_skill", json!({"name": "Te", "description": "d", "text": "koka"}));
        assert!(ok(&w, "skill", json!({"name": "te"})).contains("koka"));
        assert!(call(&w, "skill", &json!({"name": "../a"})).failed);

        ok(&w, "remind", json!({"at": "in 1h", "text": "se efter"}));
        assert_eq!(home.inbox("a")[0].1.from, From::Itself);
        assert!(call(&w, "remind", &json!({"at": "igår", "text": "x"})).failed);

        let to_b = json!({"to": "b", "text": "hej"});
        assert!(call(&w, "message_agent", &to_b).failed);
        home.save(&Bot { talks: true, ..me }).unwrap();
        ok(&w, "message_agent", to_b.clone());
        assert_eq!((home.inbox("b")[0].1.hops, home.inbox("b")[0].1.from.clone()), (1, From::Agent("a".into())));
        assert!(call(&w, "message_agent", &json!({"to": "a", "text": "hej"})).failed);
        w.hops = HOPS;
        assert!(call(&w, "message_agent", &to_b).failed);
    }

    #[test]
    fn every_tool_is_known() {
        assert!(specs(true).iter().all(|s| knows(&s.name)));
        assert!(!specs(false).iter().any(|s| s.name == "message_agent"));
    }
}
