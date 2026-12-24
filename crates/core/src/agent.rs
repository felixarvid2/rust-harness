//! Our own agent: ask the model, do what it calls for, give it the results,
//! until it has nothing more to do. It is made for strong models: what they do
//! is neither corrected nor commented on, and the last word is theirs.

use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use futures::future::{BoxFuture, join_all};
use serde_json::Value;

use crate::{
    bots,
    browser::{self, steps::{self, Browser}},
    engine::{Out, Prompt, Source},
    event::{Ask, Choice, Event, Kind, Tool, Usage},
    mcp,
    permission::{Access, Rules, Verdict},
    prompt,
    tools::{self, Action, Outcome, Seen},
    wire::{self, Delta, Msg, Part, Request, Role, Spec, Stop},
    words::tr,
};

/// How full the model's memory may be before the conversation is summed up.
const FULL: f64 = 0.8;
/// The latest part of it that is left as it is when the rest is thinned out.
const FRESH: f64 = 0.25;
/// Less than this is not worth taking out.
const BULKY: usize = 1500;
const HELPER_ROUNDS: usize = 40;
const DENIED: &str = "The user said no to this.";

#[derive(Default)]
pub struct Own {
    rules: Mutex<Rules>,
    seen: Seen,
    mcp: mcp::Servers,
    browser: tokio::sync::Mutex<Option<Browser>>,
    /// What was done when the user stopped it.
    half: Mutex<Half>,
}

#[derive(Default)]
struct Half {
    text: String,
    results: Vec<Part>,
}

impl Own {
    pub async fn prompt(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        let source = p.source.as_ref().ok_or_else(|| tr("ingen modell är vald", "no model is chosen").to_string())?;
        *self.half.lock().unwrap() = Half::default();
        for e in self.mcp.want(&p.mcp, &p.looking, &p.cwd).await {
            out.send(Event::Notice(e));
        }
        if let Some(w) = &p.work {
            let mut rules = self.rules.lock().unwrap();
            w.allow.iter().for_each(|r| rules.add(r.clone()));
        }
        let system = match &p.system {
            Some(s) => s.clone(),
            None => {
                let s = begin(p);
                out.send(Event::System(s.clone()));
                s
            }
        };
        let specs = self.specs(p);

        let mut history = p.history.clone();
        let mut parts = unanswered(&history);
        parts.extend(prompt::note(&history, p.mode).map(Part::Text));
        parts.extend(p.images.iter().cloned().map(Part::Image));
        parts.push(Part::Text(p.whole()));
        let first = Msg { role: Role::User, parts, from: None };
        out.send(Event::History(vec![first.clone()]));
        history.push(first);
        let run = Run { own: self, p, source, out, system, specs, helper: None };
        run.go(history).await.map(|_| ())
    }

    fn specs(&self, p: &Prompt) -> Vec<Spec> {
        let mut all = tools::specs();
        if let Some(w) = &p.work {
            all.extend(bots::tools::specs(&w.home, &w.id));
        }
        all.extend(self.mcp.specs().cloned());
        all
    }

    pub async fn compact(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        let source = p.source.as_ref().ok_or_else(|| tr("ingen modell är vald", "no model is chosen").to_string())?;
        if p.history.is_empty() {
            return Err(tr("det finns inget att sammanfatta", "there is nothing to sum up").into());
        }
        let system = p.system.clone().unwrap_or_else(|| begin(p));
        let specs = self.specs(p);
        let run = Run { own: self, p, source, out, system, specs, helper: None };
        run.sum_up(&p.history).await.map(|_| ())
    }

    /// Keep what was done before the stop, so that the model knows of it.
    pub fn stopped(&self, out: &Out) {
        let half = std::mem::take(&mut *self.half.lock().unwrap());
        let mut msgs = Vec::new();
        if !half.text.trim().is_empty() {
            msgs.push(Msg { role: Role::Assistant, parts: vec![Part::Text(half.text)], from: None });
        }
        if !half.results.is_empty() {
            msgs.push(Msg { role: Role::User, parts: half.results, from: None });
        }
        if !msgs.is_empty() {
            out.send(Event::History(msgs));
        }
    }
}

/// The system prompt that a conversation begins with.
fn begin(p: &Prompt) -> String {
    let system = prompt::system(&p.cwd, &p.instructions);
    match &p.work {
        Some(w) => format!("{system}\n\n{}", w.brief),
        None => system,
    }
}

/// Every call must have an answer. Those that were stopped get one here.
fn unanswered(history: &[Msg]) -> Vec<Part> {
    let Some(at) = history.iter().rposition(|m| m.parts.iter().any(|p| matches!(p, Part::Call { .. }))) else {
        return Vec::new();
    };
    let answered: Vec<&str> = history[at + 1..]
        .iter()
        .flat_map(|m| &m.parts)
        .filter_map(|p| match p {
            Part::Result { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    history[at]
        .parts
        .iter()
        .filter_map(|p| match p {
            Part::Call { id, name, .. } if !answered.contains(&id.as_str()) => Some(Part::Result {
                id: id.clone(),
                name: name.clone(),
                text: "Stopped by the user before it was done.".into(),
                failed: true,
            }),
            _ => None,
        })
        .collect()
}

struct Run<'a> {
    own: &'a Own,
    p: &'a Prompt,
    source: &'a Source,
    out: &'a Out,
    system: String,
    specs: Vec<Spec>,
    /// The call that this helper works for. None: the user's own agent.
    helper: Option<String>,
}

impl Run<'_> {
    /// Go on until the model is done. Returns its last words.
    async fn go(&self, mut history: Vec<Msg>) -> Result<String, String> {
        let mut squeezed = false;
        let mut cut = 0;
        for round in 0.. {
            if self.helper.is_some() && round >= HELPER_ROUNDS {
                return Err("the helper did not finish in time".into());
            }
            let reply = match self.ask(&history, &self.specs).await {
                Err(e) if wire::is_too_long(&e) && !squeezed && self.helper.is_none() => {
                    squeezed = true;
                    history = self.make_room(history).await?;
                    continue;
                }
                r => r?,
            };
            self.used(&reply.usage);
            if let Stop::Refused(why) = &reply.stop {
                let no = tr("modellen ville inte svara på det här", "the model declined to answer this");
                return Err(if why.is_empty() { no.into() } else { format!("{no}: {why}") });
            }
            if reply.msg.parts.is_empty() {
                return Err(tr("modellen sade ingenting", "the model said nothing").into());
            }
            let text = reply.msg.text();
            let calls: Vec<(String, String, Value)> = reply
                .msg
                .parts
                .iter()
                .filter_map(|p| match p {
                    Part::Call { id, name, args, .. } => Some((id.clone(), name.clone(), args.clone())),
                    _ => None,
                })
                .collect();
            self.keep(&mut history, reply.msg);
            if calls.is_empty() {
                if reply.stop == Stop::Length {
                    self.say(Event::Notice(tr("svaret blev för långt och kapades", "the answer was too long and was cut").into()));
                } else if text.trim().is_empty() && self.helper.is_none() {
                    return Err(tr("modellen sade ingenting", "the model said nothing").into());
                }
                let Some(more) = self.heard().await else { return Ok(text) };
                self.keep(&mut history, Msg::user(more));
                continue;
            }
            let mut results = if reply.stop == Stop::Length {
                cut += 1;
                if cut > 3 {
                    return Err(tr("svaret blir för långt för modellen", "the answer is too long for the model").into());
                }
                let why = "The answer was cut off at the longest the model can write, before this call was whole. Nothing was done.";
                calls.iter().map(|(id, name, _)| result(id, name, &Outcome::failed(why))).collect()
            } else {
                self.do_all(&calls).await
            };
            results.extend(self.heard().await.map(Part::Text));
            self.keep(&mut history, Msg { role: Role::User, parts: results, from: None });
            if self.helper.is_none() {
                self.own.half.lock().unwrap().results.clear();
            }
            let used = reply.usage.input + reply.usage.output;
            if self.helper.is_none() && self.source.model.window.is_some_and(|w| used as f64 > w as f64 * FULL) {
                history = self.make_room(history).await?;
            }
        }
        unreachable!()
    }

    async fn ask(&self, history: &[Msg], tools: &[Spec]) -> Result<wire::Reply, String> {
        let request = Request {
            provider: &self.source.provider,
            key: self.source.key.as_ref().map(|k| k.0.as_str()),
            model: &self.source.model.id,
            system: &self.system,
            msgs: history,
            tools,
            effort: self.p.choice.effort,
            output: self.source.model.output,
        };
        let mine = self.helper.is_none();
        if mine {
            self.own.half.lock().unwrap().text.clear();
        }
        let mut on = |d: Delta| match d {
            Delta::Retry(why) => {
                if mine {
                    // What was said before the break is said again.
                    self.own.half.lock().unwrap().text.clear();
                }
                self.out.send(Event::Notice(format!("{} ({why})", tr("försöker igen", "trying again"))));
            }
            Delta::Text(t) if mine => {
                self.own.half.lock().unwrap().text.push_str(&t);
                self.out.send(Event::Text(t));
            }
            Delta::Thinking(t) if mine => self.out.send(Event::Thinking(t)),
            Delta::Call(name) if mine => self.out.send(Event::Preparing(name)),
            _ => {}
        };
        let reply = wire::ask(&request, &mut on).await?;
        if mine {
            self.own.half.lock().unwrap().text.clear();
        }
        Ok(reply)
    }

    /// What the user has written meanwhile. Not for helpers.
    async fn heard(&self) -> Option<String> {
        if self.helper.is_none() { self.out.heard().await } else { None }
    }

    fn say(&self, e: Event) {
        if self.helper.is_none() {
            self.out.send(e);
        }
    }

    fn keep(&self, history: &mut Vec<Msg>, m: Msg) {
        self.say(Event::History(vec![m.clone()]));
        history.push(m);
    }

    fn used(&self, u: &Usage) {
        let cost = self.source.model.price.map(|p| p.of(u));
        // A helper costs too, but its memory is its own.
        let window = if self.helper.is_none() { self.source.model.window } else { None };
        self.out.send(Event::Usage { usage: *u, window, cost, side: self.helper.is_some() });
    }

    /// Those that only look are done at the same time, the others one by one
    /// and in order.
    async fn do_all(&self, calls: &[(String, String, Value)]) -> Vec<Part> {
        let (mut parts, mut pictures) = (Vec::new(), Vec::new());
        let mut at = 0;
        while at < calls.len() {
            let free = |c: &(String, String, Value)| tools::looks(&c.1) || c.1 == tools::TASK;
            let many = calls[at..].iter().take_while(|c| free(c)).count().max(1);
            let group = &calls[at..at + many];
            at += many;
            let done = join_all(group.iter().map(|(id, name, args)| async move {
                let done = self.one(id, name, args).await;
                let r = result(id, name, &done);
                if self.helper.is_none() {
                    self.own.half.lock().unwrap().results.push(r.clone());
                }
                (r, done.image.map(Part::Image))
            }));
            for (r, p) in done.await {
                parts.push(r);
                pictures.extend(p);
            }
        }
        // All calls have to be answered before anything else is said.
        parts.extend(pictures);
        parts
    }

    /// One call, from the question to the user to what came of it.
    async fn one(&self, id: &str, name: &str, args: &Value) -> Outcome {
        // The provider's ids are not always their own from one answer to the next.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = format!("{id}#{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let cwd = &self.p.cwd;
        let mcp = self.own.mcp.knows(name);
        // Its helpers have neither its memory nor its voice.
        let own = self.p.work.as_ref().filter(|_| self.helper.is_none() && bots::tools::knows(name));
        let action = if mcp.is_some() || own.is_some() { None } else { Some(Action::parse(name, args, cwd)) };
        let tool = Tool {
            id: id.clone(),
            name: name.into(),
            kind: match &action {
                Some(Ok(a)) => a.kind(),
                _ => Kind::Other,
            },
            title: match &action {
                Some(Ok(a)) => a.title(cwd),
                _ if own.is_some() => bots::tools::title(args),
                _ => brief(args),
            },
        };
        // The plan has its own place in the window.
        if let Some(Ok(Action::Plan(steps))) = &action {
            self.say(Event::Plan(steps.clone()));
            return Outcome { text: "The user sees the plan.".into(), ..Default::default() };
        }
        if let Some(call) = &self.helper {
            self.out.send(Event::ToolOutput { id: call.clone(), text: format!("{name}  {}\n", tool.title) });
        }
        self.say(Event::ToolStart(tool.clone()));
        if !tools::looks(name) && self.p.work.is_none() {
            self.out.remember(cwd).await;
        }
        let done = match (action, own) {
            (Some(Err(e)), _) => Outcome::failed(e),
            (Some(Ok(a)), _) => self.act(tool, a).await,
            (None, Some(w)) => bots::tools::call(w, name, args),
            (None, None) => match self.may(&tool, &Access::Other(name.into(), mcp == Some(true)), || pretty(args), None).await {
                Err(why) => Outcome::failed(why),
                Ok(()) => self.own.mcp.call(name, args).await,
            },
        };
        let diff = done.change.as_ref().map(tools::diff);
        if let Some(c) = &done.change {
            self.say(Event::Changed(c.clone()));
        }
        self.say(Event::ToolEnd { id, ok: !done.failed, output: done.text.clone(), diff });
        done
    }

    async fn act(&self, tool: Tool, action: Action) -> Outcome {
        if let Action::Mail(call) = action {
            // Who a letter goes to is not known until it is written.
            let ready = match call.ready().await {
                Ok(r) => r,
                Err(e) => return Outcome::failed(e),
            };
            return match self.may(&tool, &ready.access(), || ready.shown(), None).await {
                Ok(()) => ready.go().await,
                Err(why) => Outcome::failed(why),
            };
        }
        let cwd: &Path = &self.p.cwd;
        // What cannot be done is not asked about.
        let preview = match action.preview(&self.own.seen) {
            Ok(p) => p,
            Err(e) => return Outcome::failed(e),
        };
        let detail = || match &action {
            Action::Bash { command, .. } => command.clone(),
            Action::Browser(steps) => steps::whole(steps),
            a => a.title(cwd),
        };
        if let Err(why) = self.may(&tool, &action.access(), detail, preview.as_ref()).await {
            return Outcome::failed(why);
        }
        match action {
            Action::Task { prompt, .. } => match self.help(&tool.id, prompt).await {
                Ok(text) => Outcome { text, ..Default::default() },
                Err(e) => Outcome::failed(e),
            },
            Action::Browser(steps) => self.browse(&steps).await,
            a => {
                let id = &tool.id;
                a.run(cwd, &self.own.seen, &|t| self.say(Event::ToolOutput { id: id.clone(), text: t.into() })).await
            }
        }
    }

    async fn browse(&self, steps: &[steps::Step]) -> Outcome {
        let mut mine = self.own.browser.lock().await;
        // It may have been closed since the last time.
        if mine.as_ref().is_none_or(|b| !b.is_open()) {
            let profile = self.p.work.as_ref().map_or_else(browser::shared, |w| w.home.browser(&w.id));
            match Browser::open(&profile, &self.p.session).await {
                Ok(b) => *mine = Some(b),
                Err(e) => return Outcome::failed(e),
            }
        }
        mine.as_mut().expect("just opened").run(steps, self.source.model.images).await
    }

    async fn may(
        &self,
        tool: &Tool,
        access: &Access,
        detail: impl Fn() -> String,
        change: Option<&crate::event::Change>,
    ) -> Result<(), String> {
        let verdict = self.own.rules.lock().unwrap().judge(self.p.mode, &self.p.cwd, access);
        let rule = match verdict {
            Verdict::Allow => return Ok(()),
            Verdict::Refuse(why) => return Err(why.into()),
            Verdict::Ask(rule) => rule,
        };
        let ask = Ask {
            id: tool.id.clone(),
            tool: tool.clone(),
            detail: detail(),
            diff: change.map(tools::diff),
            always: rule.as_ref().map(|r| r.words()),
            rule: rule.clone(),
        };
        match self.out.ask(ask).await {
            Choice::Once => Ok(()),
            Choice::Always => {
                if let Some(r) = rule {
                    self.own.rules.lock().unwrap().add(r);
                }
                Ok(())
            }
            Choice::Deny => Err(DENIED.into()),
        }
    }

    /// Someone who looks into one thing, with an empty memory.
    fn help<'b>(&'b self, call: &str, prompt: String) -> BoxFuture<'b, Result<String, String>> {
        let run = Run {
            own: self.own,
            p: self.p,
            source: self.source,
            out: self.out,
            system: format!(
                "{}\n\nYou are a helper to another agent, which has asked you to look into something. You cannot change anything. \
                Your last message goes to that agent, not to the user: make it complete, exact and short, with paths and lines.",
                self.system
            ),
            specs: self.specs.iter().filter(|s| tools::looks(&s.name) || self.own.mcp.knows(&s.name) == Some(true)).cloned().collect(),
            helper: Some(call.into()),
        };
        Box::pin(async move { run.go(vec![Msg::user(prompt)]).await })
    }

    /// Let the model forget what it hardly needs: the files and the outputs
    /// that it read long ago, and that it can get again. Only where that is
    /// not enough is all of it summed up, since a summary loses more.
    async fn make_room(&self, history: Vec<Msg>) -> Result<Vec<Msg>, String> {
        let window = self.source.model.window.unwrap_or(0) as f64;
        // Four letters to a token, or thereabouts.
        let fresh = (window * FRESH * 4.0) as usize;
        match thinner(&history, fresh) {
            Some((new, freed)) if window > 0.0 && freed as f64 / 4.0 > window * 0.25 => {
                self.say(Event::Notice(tr("lägger undan gamla utdata för att få plats", "putting old output aside to make room").into()));
                self.out.send(Event::Compacted(new.clone()));
                Ok(new)
            }
            _ => self.sum_up(&history).await,
        }
    }

    /// A new, shorter conversation in place of this one.
    async fn sum_up(&self, history: &[Msg]) -> Result<Vec<Msg>, String> {
        self.say(Event::Notice(tr("sammanfattar samtalet för att få plats", "summing up the conversation to make room").into()));
        let mut long: Vec<Msg> = history.to_vec();
        let mut last = unanswered(&long);
        last.push(Part::Text(SUM_UP.into()));
        long.push(Msg { role: Role::User, parts: last, from: None });
        let quiet = Run { helper: Some(String::new()), specs: self.specs.clone(), system: self.system.clone(), ..*self };
        let reply = match quiet.ask(&long, &self.specs).await {
            // Too long even for that: without most of what the tools said.
            Err(e) if wire::is_too_long(&e) => quiet.ask(&shorter(&long), &self.specs).await,
            r => r,
        }?;
        quiet.used(&reply.usage);
        let text = reply.msg.text();
        if text.trim().is_empty() {
            return Err(tr("samtalet gick inte att sammanfatta", "the conversation could not be summed up").into());
        }
        let mut parts = vec![Part::Text(format!(
            "The conversation so far was too long and has been replaced by this summary, which you wrote:\n\n{text}"
        ))];
        // In the middle of the work: go on with it.
        if self.p.history.len() < history.len() {
            parts.extend(prompt::note(&[], self.p.mode).map(Part::Text));
            parts.push(Part::Text(format!("The user's latest message was:\n\n{}\n\nGo on from where you were.", self.p.text)));
        }
        let new = vec![Msg { role: Role::User, parts, from: None }];
        self.out.send(Event::Compacted(new.clone()));
        Ok(new)
    }
}

const SUM_UP: &str = "\
Write a summary of this conversation for yourself: it will replace everything above, and you will go on with the work from it alone. \
Do not call any tool. Include: what the user wants, with their exact demands; what has been decided and why; what has been done, with \
the paths of the files changed; what was found out that is needed further on (commands, names, errors and how they were solved); what \
remains and what was being done right now. Be exact and complete, but leave out what no longer matters.";

fn size(p: &Part) -> usize {
    match p {
        Part::Text(t) | Part::Result { text: t, .. } | Part::Thinking { text: t, .. } => t.len(),
        Part::Call { args, .. } => args.to_string().len(),
        Part::Image(_) => 6000,
        Part::Raw(_) => 0,
    }
}

/// Without the bulky results, but for the latest ones. Also how many letters
/// that took away.
fn thinner(history: &[Msg], fresh: usize) -> Option<(Vec<Msg>, usize)> {
    let mut held = 0;
    let from = history.iter().rposition(|m| {
        held += m.parts.iter().map(size).sum::<usize>();
        held > fresh
    })?;
    let mut freed = 0;
    let mut new = history.to_vec();
    for (i, m) in new.iter_mut().enumerate() {
        for p in m.parts.iter_mut().filter(|_| i <= from) {
            if let Part::Result { text, .. } = p
                && text.len() > BULKY
            {
                let start = text.char_indices().nth(200).map_or(text.len(), |(i, _)| i);
                let short = format!("{} …\n(The rest, {} bytes, has been left out to save room. Call the tool again if you need it.)", &text[..start], text.len() - start);
                freed += text.len().saturating_sub(short.len());
                *text = short;
            }
        }
        // A picture of a page is as bulky as the page. Those from the user stay.
        if i <= from && m.parts.iter().any(|p| matches!(p, Part::Result { .. })) {
            m.parts.retain(|p| !matches!(p, Part::Image(_)));
        }
        // Signed thoughts belong to the conversation as it was, to the letter.
        m.parts.retain(|p| !matches!(p, Part::Thinking { signature: Some(_), .. }));
    }
    new.retain(|m| !m.parts.is_empty());
    (freed > 0).then_some((new, freed))
}

/// Without pictures and thoughts, and with the results cut short.
fn shorter(history: &[Msg]) -> Vec<Msg> {
    let part = |p: &Part| match p {
        Part::Result { id, name, text, failed } => {
            let text = match text.char_indices().nth(600) {
                Some((i, _)) => format!("{} … (cut)", &text[..i]),
                None => text.clone(),
            };
            Some(Part::Result { id: id.clone(), name: name.clone(), text, failed: *failed })
        }
        Part::Image(_) => Some(Part::Text("(a picture)".into())),
        Part::Thinking { .. } | Part::Raw(_) => None,
        p => Some(p.clone()),
    };
    history.iter().map(|m| Msg { parts: m.parts.iter().filter_map(part).collect(), ..m.clone() }).collect()
}

fn result(id: &str, name: &str, o: &Outcome) -> Part {
    let text = if o.text.is_empty() { "(nothing)".into() } else { o.text.clone() };
    Part::Result { id: id.into(), name: name.into(), text, failed: o.failed }
}

/// The arguments on one line, for tools we know nothing of.
fn brief(args: &Value) -> String {
    let Some(map) = args.as_object() else { return String::new() };
    let one = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    let all = map.values().map(one).collect::<Vec<_>>().join("  ").replace('\n', " ");
    match all.char_indices().nth(160) {
        Some((i, _)) => format!("{} …", &all[..i]),
        None => all,
    }
}

fn pretty(args: &Value) -> String {
    serde_json::to_string_pretty(args).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stopped_calls_get_an_answer() {
        let call = |id: &str| Part::Call { id: id.into(), name: "bash".into(), args: json!({}), signature: None };
        let done = Part::Result { id: "a".into(), name: "bash".into(), text: "ok".into(), failed: false };
        let history = [
            Msg::user("hej"),
            Msg { role: Role::Assistant, parts: vec![call("a"), call("b")], from: None },
            Msg { role: Role::User, parts: vec![done], from: None },
        ];
        let missing = unanswered(&history);
        assert!(matches!(&missing[..], [Part::Result { id, failed: true, .. }] if id == "b"));
        assert!(unanswered(&history[..1]).is_empty());
    }

    #[test]
    fn thinner_leaves_the_latest() {
        let result = |id: &str, n: usize| Msg {
            role: Role::User,
            parts: vec![Part::Result { id: id.into(), name: "read".into(), text: "å".repeat(n), failed: false }],
            from: None,
        };
        let thought = Part::Thinking { text: "hm".into(), signature: Some("s".into()), field: None };
        let said = Msg { role: Role::Assistant, parts: vec![thought, Part::Text("x".into())], from: None };
        let history = [Msg::user("hej"), result("a", 5000), said, result("b", 100), result("c", 5000)];
        let (new, freed) = thinner(&history, 11_000).unwrap();
        let len = |i: usize| new[i].parts.iter().map(size).sum::<usize>();
        assert!(len(1) < 600 && freed > 9000, "{} {freed}", len(1));
        assert_eq!((len(2), len(3), len(4)), (1, 200, 10_000));
        assert!(thinner(&history, 50_000).is_none());
    }

    #[test]
    fn shorter_keeps_the_calls() {
        let long = Part::Result { id: "a".into(), name: "read".into(), text: "å".repeat(5000), failed: false };
        let m = Msg { role: Role::User, parts: vec![long, Part::Raw(json!(1))], from: None };
        let s = shorter(&[m]);
        assert!(matches!(&s[0].parts[..], [Part::Result { text, .. }] if text.chars().count() < 620));
    }
}
