//! What a standing agent can do besides the usual: remember, learn, wake
//! itself, look back and write to the others. Errors are for the model.

use jiff::ZonedDateTime;
use serde_json::{Value, json};

use super::{
    From, HOPS, Home, Item, Work,
    groups::{Board, Change, Status, Who},
    when,
};
use crate::{session, tools::Outcome, transcript::Entry, wire::Spec};

/// Reminders to itself that may wait at the same time.
const REMINDERS: usize = 10;

pub fn specs(home: &Home, id: &str) -> Vec<Spec> {
    every(home.load(id).is_ok_and(|b| b.talks), !home.boards_of(id).is_empty())
}

fn every(talks: bool, grouped: bool) -> Vec<Spec> {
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
    if grouped {
        let status = json!({"type": "string", "enum": Status::ALL.map(Status::word),
            "description": "`waiting` is for what only the user can answer. `review` is for the user to look at."});
        all.push(spec("board", "Read a group's board and chat, or one issue with all its comments.", &[],
            json!({"on": s("An issue, such as ABC-3. Without it: the boards of your groups.")})));
        all.push(spec("issue", "Make an issue, or change one with `id`. What is left out stays as it is.", &[], json!({
            "id": s("The issue to change."), "group": s("The group's key, for a new one, if you are in several."), "title": s("One line."),
            "text": s("What is to be done and how one sees that it is, in Markdown."), "agent": s("The id of the one who is to do it, or nobody."),
            "status": status, "parent": s("The issue that it is a part of, or none. A new one is a part of the one you are working on. \
                The one who has the parent is woken when all its parts are finished."),
            "after": json!({"type": "array", "items": {"type": "string"}, "description": "Issues that have to be done before it is begun."})})));
        all.push(spec("comment", "Write on an issue, or in a group's chat.", &["on", "text"],
            json!({"on": s("ABC-3 for an issue, ABC for the chat."), "text": s("Markdown. @id wakes that agent.")})));
    }
    all
}

pub fn knows(name: &str) -> bool {
    ["remember", "skill", "save_skill", "remind", "recall", "message_agent", "board", "issue", "comment"].contains(&name)
}

/// One line about a call, for the transcript.
pub fn title(args: &Value) -> String {
    let of = |k: &str| args[k].as_str().filter(|s| !s.is_empty());
    let line = ["name", "to", "at", "id", "on", "title", "query", "text", "old"].iter().find_map(|k| of(k)).unwrap_or_default();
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
        "board" => match of("on") {
            "" => Ok(home.boards_of(&w.id).iter().map(Board::told).collect::<Vec<_>>().join("\n\n")),
            on => {
                let (b, number) = found(w, on)?;
                b.whole(number)
            }
        },
        "comment" => {
            let (b, number) = found(w, of("on"))?;
            home.say(&b.group.id, number, &Who::Agent(w.id.clone()), of("text"))?;
            Ok("Written.".into())
        }
        "issue" => issue(w, args),
        _ => Err("no such tool".into()),
    }
}

/// An issue or a chat of a group that the agent is in.
fn found(w: &Work, name: &str) -> Result<(Board, u32), String> {
    let (b, number) = w.home.find_issue(name)?;
    if !b.group.members.contains(&w.id) {
        return Err(format!("you are not in the group {}", b.group.key));
    }
    Ok((b, number))
}

fn issue(w: &Work, args: &Value) -> Result<String, String> {
    let of = |k: &str| args[k].as_str().map(str::trim).filter(|t| !t.is_empty());
    let at = of("id").map(|id| found(w, id)).transpose()?;
    let on = w.on.as_deref().and_then(|on| found(w, on).ok());
    let b = match (&at, of("group"), &on) {
        (Some((b, _)), _, _) => b.clone(),
        (None, Some(g), _) => w.home.find_board(g)?,
        (None, None, Some((b, _))) => b.clone(),
        (None, None, None) => {
            let mut all = w.home.boards_of(&w.id);
            if all.len() != 1 {
                return Err(format!("which group? {}", all.iter().map(|b| b.group.key.as_str()).collect::<Vec<_>>().join(", ")));
            }
            all.remove(0)
        }
    };
    if !b.group.members.contains(&w.id) {
        return Err(format!("you are not in the group {}", b.group.key));
    }
    let number = |name: &str| match found(w, name)? {
        (o, n) if o.group.id == b.group.id && n > 0 => Ok(n),
        _ => Err(format!("{name}: not an issue of {}", b.group.key)),
    };
    let after = args["after"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(number).collect::<Result<Vec<_>, _>>()).transpose()?;
    let own = on.filter(|(o, n)| at.is_none() && o.group.id == b.group.id && *n > 0).map(|(_, n)| Some(n));
    let c = Change {
        title: of("title").map(str::to_string),
        text: args["text"].as_str().map(str::to_string),
        status: of("status").map(str::parse).transpose()?,
        agent: of("agent").map(|a| (a != "nobody").then(|| a.trim_start_matches('@').to_string())),
        parent: match of("parent") {
            Some("none") => Some(None),
            Some(p) => Some(Some(number(p)?)),
            None => own,
        },
        after,
    };
    let me = Who::Agent(w.id.clone());
    let (n, word) = match at {
        Some((_, 0)) => return Err("the chat is not an issue".into()),
        Some((_, n)) => {
            w.home.change_issue(&b.group.id, n, &me, c)?;
            (n, "Changed")
        }
        None => (w.home.add_issue(&b.group.id, &me, c)?, "Made"),
    };
    let b = w.home.board(&b.group.id)?;
    let mut said = format!("{word}: {}", b.line(b.issue(n).ok_or("it is gone")?));
    let agent = b.issue(n).and_then(|i| w.home.load(i.agent.as_ref()?).ok());
    if let Some(a) = agent.filter(|a| a.paused) {
        said.push_str(&format!(". {} is paused by the user", a.id));
    }
    Ok(said)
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

    fn ok(w: &Work, name: &str, args: Value) -> String {
        let o = call(w, name, &args);
        assert!(!o.failed, "{name}: {}", o.text);
        o.text
    }

    #[test]
    fn it_remembers_and_wakes() {
        let (_dir, home) = home();
        let me = home.create(bot("A")).unwrap();
        home.create(bot("B")).unwrap();
        let mut w = Work { home: home.clone(), id: "a".into(), brief: String::new(), allow: vec![], hops: 0, on: None };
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
    fn a_board_through_the_tools() {
        let (_dir, home, g) = crate::bots::groups::tests::three();
        home.create(bot("Udo")).unwrap();
        let w = |id: &str, on: Option<&str>| Work { home: home.clone(), id: id.into(), brief: String::new(), allow: vec![], hops: 0, on: on.map(str::to_string) };
        let lea = w("lea", None);
        assert_eq!(ok(&lea, "issue", json!({"title": "Allt", "agent": "@lea"})), "Made: BYGG-1 [todo] Allt (lea)");
        // What is made while working on an issue is a part of it.
        let on = w("lea", Some("BYGG-1"));
        assert_eq!(ok(&on, "issue", json!({"title": "Del", "agent": "ada"})), "Made: BYGG-2 [todo] Del (ada), part of BYGG-1");
        assert_eq!(ok(&on, "issue", json!({"title": "Annat", "parent": "none", "after": ["BYGG-2"]})), "Made: BYGG-3 [todo] Annat (nobody), after BYGG-2");
        assert_eq!(ok(&on, "issue", json!({"id": "BYGG-2", "status": "backlog"})), "Changed: BYGG-2 [backlog] Del (ada), part of BYGG-1");
        ok(&w("ada", None), "comment", json!({"on": "BYGG-1", "text": "@bo hej"}));
        assert_eq!(home.board(&g).unwrap().issue(1).unwrap().wakes, ["bo"]);
        assert!(ok(&lea, "board", json!({})).contains("- BYGG-3 [todo]"));
        assert!(ok(&lea, "board", json!({"on": "BYGG-1"})).contains("@bo hej"));
        for (who, name, args) in [
            (w("udo", None), "board", json!({"on": "BYGG-1"})),
            (w("udo", None), "issue", json!({"group": "BYGG", "title": "x"})),
            (w("udo", None), "comment", json!({"on": "BYGG", "text": "x"})),
            (on.clone(), "issue", json!({"id": "BYGG-2", "status": "klar"})),
            (on.clone(), "issue", json!({"id": "BYGG", "title": "x"})),
            (on.clone(), "issue", json!({"title": "x", "agent": "udo"})),
        ] {
            assert!(call(&who, name, &args).failed, "{name} {args}");
        }
        assert!(specs(&home, "lea").iter().any(|s| s.name == "board") && !specs(&home, "udo").iter().any(|s| s.name == "board"));
    }

    #[test]
    fn every_tool_is_known() {
        assert!(every(true, true).iter().all(|s| knows(&s.name)));
        assert!(!every(false, false).iter().any(|s| s.name == "message_agent" || s.name == "board"));
    }
}
