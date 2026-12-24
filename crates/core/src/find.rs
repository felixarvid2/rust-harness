//! Searching through everything that has been said, in every conversation.

use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

use regex::bytes::{Regex, RegexBuilder};

use crate::{
    session::{self, Meta, Record},
    transcript::Entry,
};

/// So many conversations are found at most.
const MANY: usize = 60;
/// Letters of what was said around what was found.
const AROUND: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    /// The entry it is in. None: in the title.
    pub entry: Option<usize>,
    /// What was said there, on one line, and where in it the words are.
    pub line: String,
    pub at: (usize, usize),
}

/// The conversations where all the words are said in one breath: the latest
/// place in each. `metas` in the order that the hits are wanted.
pub fn find(metas: &[Meta], words: &str) -> Vec<Hit> {
    find_in(&session::folder(), metas, words)
}

fn find_in(folder: &Path, metas: &[Meta], words: &str) -> Vec<Hit> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    // The longest is the rarest, or thereabouts. It is looked for as it is
    // written in the file.
    let Some(rare) = words.iter().max_by_key(|w| w.len()) else { return Vec::new() };
    let written = serde_json::to_string(rare).unwrap_or_default();
    let written = regex::escape(&written[1..written.len() - 1]);
    let Ok(rare) = RegexBuilder::new(&written).case_insensitive(true).build() else { return Vec::new() };

    let next = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    let look = || {
        let mut hits = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(m) = metas.get(i).filter(|_| found.load(Ordering::Relaxed) < MANY) else { return hits };
            let hit = fs::read(folder.join(format!("{}.jsonl", m.id))).ok().and_then(|text| said(&text, &rare, &words));
            let hit = hit.map(|(n, t)| (Some(n), t)).or_else(|| has(&m.title, &words).then(|| (None, m.title.clone())));
            if let Some((entry, text)) = hit {
                let (line, at) = around(&text, &words);
                found.fetch_add(1, Ordering::Relaxed);
                hits.push((i, Hit { id: m.id.clone(), entry, line, at }));
            }
        }
    };
    let many = std::thread::available_parallelism().map_or(1, usize::from).min(8);
    let mut hits = std::thread::scope(|s| {
        let all: Vec<_> = (0..many).map(|_| s.spawn(look)).collect();
        all.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect::<Vec<_>>()
    });
    hits.sort_by_key(|(i, _)| *i);
    hits.truncate(MANY);
    hits.into_iter().map(|(_, h)| h).collect()
}

fn has(text: &str, words: &[String]) -> bool {
    let text = text.to_lowercase();
    words.iter().all(|w| text.contains(w))
}

/// The last thing said in a saved conversation with all the words in it.
fn said(text: &[u8], rare: &Regex, words: &[String]) -> Option<(usize, String)> {
    let mut entries = Vec::new();
    let mut from = 0;
    for end in memchr::memchr_iter(b'\n', text) {
        let line = &text[from..end];
        from = end + 1;
        if line.starts_with(b"{\"entry\":") {
            entries.push(line);
        }
    }
    for (n, line) in entries.iter().enumerate().rev() {
        let spoken = line[9..].starts_with(b"{\"user\"") || line[9..].starts_with(b"{\"text\"");
        if !spoken || !rare.is_match(line) {
            continue;
        }
        if let Ok(Record::Entry(Entry::User { text, .. } | Entry::Text(text))) = serde_json::from_slice(line)
            && has(&text, words)
        {
            return Some((n, text));
        }
    }
    None
}

/// The part of a text where one of the words is, on one line.
fn around(text: &str, words: &[String]) -> (String, (usize, usize)) {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let letters: Vec<char> = flat.chars().collect();
    // Letter by letter: a small letter can take more room than its capital.
    let small: Vec<char> = letters.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let place = |w: &String| {
        let w: Vec<char> = w.chars().collect();
        small.windows(w.len().max(1)).position(|p| p == w.as_slice()).map(|i| (i, w.len()))
    };
    let (at, len) = words.iter().filter_map(place).min().unwrap_or((0, 0));
    let from = at.saturating_sub(AROUND / 3);
    let to = (from + AROUND * 2).min(letters.len());
    let mut line = String::new();
    if from > 0 {
        line.push('…');
    }
    line.extend(&letters[from..at]);
    let begin = line.len();
    line.extend(&letters[at..(at + len).min(to)]);
    let end = line.len();
    line.extend(&letters[(at + len).min(to)..to]);
    if to < letters.len() {
        line.push('…');
    }
    (line, (begin, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, engine::Choice, event::Event, permission::Mode, session::Session};

    #[test]
    fn the_latest_place_in_each() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("s");
        let c = Config::default();
        let talk = |said: &[(&str, &str)]| {
            let mut s = Session::new_in(folder.clone(), dir.path().into(), Choice::new("deepseek", "m"), Mode::Ask);
            for (q, a) in said {
                s.ask((*q).into(), vec![], None, &c).unwrap();
                s.apply(&Event::Text((*a).into())).unwrap();
                s.apply(&Event::Done).unwrap();
            }
            s.meta
        };
        let metas = [
            talk(&[("Hur gör jag \"smör\"?", "Vispa GRÄDDE länge."), ("Och ost?", "Ta mjölk och\nlöpe, inte grädde.")]),
            talk(&[("något annat", "ja")]),
            talk(&[("Löpning med hunden", "bra")]),
        ];
        let got = |w: &str| find_in(&folder, &metas, w);
        let one = got("grädde");
        assert_eq!((one.len(), &one[0].id, one[0].entry), (1, &metas[0].id, Some(4)));
        assert_eq!(one[0].line, "…jölk och löpe, inte grädde.");
        assert_eq!(&one[0].line[one[0].at.0..one[0].at.1], "grädde");
        assert_eq!(got("vispa Grädde")[0].entry, Some(1));
        assert_eq!(got("löp").iter().map(|h| &h.id).collect::<Vec<_>>(), [&metas[0].id, &metas[2].id]);
        assert_eq!(got("\"SMÖR\"")[0].entry, Some(0));
        assert!(got("vispa ost").is_empty() && got("  ").is_empty() && got("(").is_empty());
    }

    #[test]
    fn a_long_text_is_cut_around_the_word() {
        let text = format!("{} İnåt ÅTER {}", "x ".repeat(100), "y ".repeat(100));
        let (line, at) = around(&text, &["åter".into()]);
        assert!(line.starts_with('…') && line.ends_with('…') && line.chars().count() < 125);
        assert_eq!(&line[at.0..at.1], "ÅTER");
    }
}
