//! What the models have read and written, over all conversations.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Mutex, atomic::{AtomicUsize, Ordering}},
};

use crate::{
    session::{self, Meta, Record},
    transcript::Entry,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Used {
    pub answers: u64,
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    /// Dollars, where the price is known.
    pub cost: f64,
    /// Milliseconds.
    pub took: u64,
}

impl Used {
    fn add(&mut self, o: &Self) {
        self.answers += o.answers;
        self.input += o.input;
        self.output += o.output;
        self.cached += o.cached;
        self.cost += o.cost;
        self.took += o.took;
    }
}

/// By model, the one that has written the most first. Only conversations that
/// were used after `since`, in seconds since 1970.
pub fn by_model(metas: &[Meta], since: u64) -> Vec<(String, Used)> {
    by_model_in(&session::folder(), metas, since)
}

fn by_model_in(folder: &Path, metas: &[Meta], since: u64) -> Vec<(String, Used)> {
    let metas: Vec<&Meta> = metas.iter().filter(|m| m.updated >= since).collect();
    let (next, all) = (AtomicUsize::new(0), Mutex::new(HashMap::<String, Used>::new()));
    let work = || {
        let mut mine = HashMap::new();
        while let Some(m) = metas.get(next.fetch_add(1, Ordering::Relaxed)) {
            count(&fs::read(folder.join(format!("{}.jsonl", m.id))).unwrap_or_default(), &mut mine);
        }
        let mut all = all.lock().unwrap();
        mine.into_iter().for_each(|(who, u)| all.entry(who).or_default().add(&u));
    };
    std::thread::scope(|s| {
        (0..std::thread::available_parallelism().map_or(1, usize::from).min(8)).for_each(|_| {
            s.spawn(work);
        });
    });
    let mut all: Vec<_> = all.into_inner().unwrap().into_iter().collect();
    all.sort_by(|(a, x), (b, y)| y.output.cmp(&x.output).then(a.cmp(b)));
    all
}

fn count(text: &[u8], to: &mut HashMap<String, Used>) {
    for line in text.split(|b| *b == b'\n').filter(|l| l.starts_with(b"{\"entry\":{\"end\"")) {
        if let Ok(Record::Entry(Entry::End { who, took, usage, cost, .. })) = serde_json::from_slice(line) {
            let who = if who.is_empty() { "?".into() } else { who };
            let cost = cost.unwrap_or_default();
            to.entry(who).or_default().add(&Used { answers: 1, input: usage.input, output: usage.output, cached: usage.cached, cost, took });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, engine::Choice, event::{Event, Usage}, permission::Mode, session::Session};

    #[test]
    fn each_model_has_its_sum() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("s");
        let talk = |model: &str, output: u64, old: bool| {
            let mut s = Session::new_in(folder.clone(), dir.path().into(), Choice::new("deepseek", model), Mode::Ask);
            s.ask("x".into(), vec![], None, &Config::default()).unwrap();
            s.apply(&Event::Usage { usage: Usage { input: 10, output, cached: 4, written: 0 }, window: None, cost: None, side: false }).unwrap();
            s.apply(&Event::Done).unwrap();
            if old {
                s.meta.updated = 5;
            }
            s.meta
        };
        let metas = [talk("a", 1, false), talk("b", 7, false), talk("a", 2, false), talk("a", 100, true)];
        let all = by_model_in(&folder, &metas, 10);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[0].0.contains('b') && all[0].1.output == 7);
        assert_eq!((all[1].1.answers, all[1].1.output, all[1].1.input), (2, 3, 20));
        assert_eq!(by_model_in(&folder, &metas, 0)[0].1.output, 103);
    }
}
