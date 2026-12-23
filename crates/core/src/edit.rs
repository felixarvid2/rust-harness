//! Replacing text in a file for a model, which remembers the file but not
//! always to the letter. What it surely means is done. Where that is not sure
//! it is told what the file really says, so that the next try is right:
//! "not found" alone makes many models guess again and again.

/// The most lines that are shown of what a file says.
const SHOWN: usize = 40;

/// The new text, and where the change is: the first line and how many.
pub fn replace(text: &str, old: &str, new: &str, all: bool) -> Result<(String, usize, usize), String> {
    if old.is_empty() {
        return Err("old is empty: use write for a new file".into());
    }
    if old == new {
        return Err("old and new are the same".into());
    }
    // A file with \r\n is shown and written without the \r.
    let fit = |old: &str, new: &str| {
        if text.contains("\r\n") && !old.contains('\r') {
            (old.replace('\n', "\r\n"), new.replace("\r\n", "\n").replace('\n', "\r\n"))
        } else {
            (old.to_string(), new.to_string())
        }
    };
    let (exact, put) = fit(old, new);
    match text.matches(&exact).count() {
        0 => {}
        1 => return Ok(done(text, text.find(&exact).unwrap_or(0), exact.len(), &put)),
        _ if all => {
            let at = text.find(&exact).unwrap_or(0);
            return Ok((text.replace(&exact, &put), line_of(text, at), lines(&put)));
        }
        n => {
            let at: Vec<String> = text.match_indices(&exact).take(12).map(|(i, _)| line_of(text, i).to_string()).collect();
            return Err(format!(
                "old is found {n} times, at the lines {}. Include more lines around the one you mean, or set all to true.",
                at.join(", ")
            ));
        }
    }
    // The numbers that `read` puts before the lines were copied along.
    if let (Some(o), Some(n)) = (unnumbered(old), unnumbered(new).or_else(|| Some(new.to_string())))
        && o != n
        && let Ok(r) = replace(text, &o, &n, all)
    {
        return Ok(r);
    }
    // Only the invisible ends of the lines differ.
    let places = find_lines(text, old, |l| l.trim_end().to_string());
    if let [(from, to)] = places[..] {
        let mut put = fit("", new.trim_end_matches(['\n', '\r'])).1;
        let whole = &text[from..to];
        put.push_str(&whole[whole.trim_end_matches(['\n', '\r']).len()..]);
        return Ok(done(text, from, to - from, &put));
    }
    // The lines are there once, and all of them are moved sideways alike.
    if let [(from, to)] = find_lines(text, old, |l| l.trim().to_string())[..] {
        let whole = &text[from..to];
        if let Some(moved) = indented(whole, old, new) {
            let mut put = fit("", &moved).1;
            put.push_str(&whole[whole.trim_end_matches(['\n', '\r']).len()..]);
            return Ok(done(text, from, to - from, &put));
        }
    }
    Err(why_not(text, old))
}

/// The new lines with the indentation that the file has, if it can be told
/// from the old ones how the two differ.
fn indented(is: &str, old: &str, new: &str) -> Option<String> {
    let split = |l: &str| -> (String, String) {
        let words = l.trim_start();
        (l[..l.len() - words.len()].to_string(), words.trim_end().to_string())
    };
    let trim = |t: &str| t.trim_matches(['\n', '\r']).split('\n').map(split).collect::<Vec<_>>();
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (o, f) in trim(old).into_iter().zip(trim(is)).filter(|(o, _)| !o.1.is_empty()) {
        match pairs.iter().find(|p| p.0 == o.0) {
            Some(p) if p.1 != f.0 => return None,
            Some(_) => {}
            None => pairs.push((o.0, f.0)),
        }
    }
    let of = |c: char, s: &str| s.chars().all(|x| x == c);
    // So many spaces for a tab.
    let step = |many: fn(&(String, String)) -> usize, one: fn(&(String, String)) -> usize| {
        let k = pairs.iter().find(|p| one(p) > 0).map(|p| many(p) / one(p))?;
        (k > 0 && pairs.iter().all(|p| many(p) == one(p) * k)).then_some(k)
    };
    let to_tabs = pairs.iter().all(|(o, f)| of(' ', o) && of('\t', f)).then(|| step(|p| p.0.len(), |p| p.1.len())).flatten();
    let to_spaces = pairs.iter().all(|(o, f)| of('\t', o) && of(' ', f)).then(|| step(|p| p.1.len(), |p| p.0.len())).flatten();
    let first = pairs.first()?.clone();
    let further = first.1.strip_suffix(first.0.as_str()).filter(|x| pairs.iter().all(|(o, f)| *f == format!("{x}{o}")));
    let nearer = first.0.strip_suffix(first.1.as_str()).filter(|x| pairs.iter().all(|(o, f)| *o == format!("{x}{f}")));
    let moved = |indent: &str| -> Option<String> {
        if let Some(p) = pairs.iter().find(|p| p.0 == indent) {
            return Some(p.1.clone());
        }
        if let Some(k) = to_tabs.filter(|k| of(' ', indent) && indent.len().is_multiple_of(*k)) {
            return Some("\t".repeat(indent.len() / k));
        }
        if let Some(k) = to_spaces.filter(|_| of('\t', indent)) {
            return Some(" ".repeat(indent.len() * k));
        }
        if let Some(x) = further {
            return Some(format!("{x}{indent}"));
        }
        indent.strip_prefix(nearer?).map(str::to_string)
    };
    let mut out = Vec::new();
    for (indent, words) in trim(new) {
        out.push(if words.is_empty() { String::new() } else { moved(&indent)? + &words });
    }
    Some(out.join("\n"))
}

fn done(text: &str, at: usize, len: usize, new: &str) -> (String, usize, usize) {
    ([&text[..at], new, &text[at + len..]].concat(), line_of(text, at), lines(new))
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn lines(text: &str) -> usize {
    text.trim_end_matches('\n').matches('\n').count() + 1
}

/// Without "12<tab>" before every line, if all of them have it.
fn unnumbered(text: &str) -> Option<String> {
    let mut out = Vec::new();
    for l in text.split('\n') {
        if l.trim().is_empty() {
            out.push(l);
            continue;
        }
        let (n, rest) = l.split_once('\t')?;
        let n = n.trim_start();
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out.push(rest);
    }
    out.iter().any(|l| !l.trim().is_empty()).then(|| out.join("\n"))
}

/// Where the lines are the same once they have been made simpler.
fn find_lines(text: &str, old: &str, simple: impl Fn(&str) -> String) -> Vec<(usize, usize)> {
    let want: Vec<String> = old.trim_matches(['\n', '\r']).split('\n').map(&simple).collect();
    if want.iter().all(String::is_empty) {
        return Vec::new();
    }
    let mut at = 0;
    let have: Vec<(usize, usize, String)> = text
        .split_inclusive('\n')
        .map(|l| {
            let from = at;
            at += l.len();
            (from, at, simple(l.trim_end_matches('\n')))
        })
        .collect();
    have.windows(want.len())
        .filter(|w| w.iter().zip(&want).all(|(h, w)| h.2 == *w))
        .map(|w| (w[0].0, w[w.len() - 1].1))
        .collect()
}

/// The letters that look like others, and those others.
fn plain(c: char) -> char {
    match c {
        '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{2009}' => ' ',
        '‐' | '‑' | '–' | '—' | '−' => '-',
        '“' | '”' | '„' | '«' | '»' => '"',
        '‘' | '’' | '‚' => '\'',
        c => c,
    }
}

fn simplest(l: &str) -> String {
    l.chars().map(plain).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn why_not(text: &str, old: &str) -> String {
    let places = find_lines(text, old, simplest);
    if let Some((from, to)) = places.first() {
        let is = &text[*from..*to];
        let mut why = vec!["old was not found: it is almost the same as this in the file, but not quite.".to_string()];
        why.push(numbered(text, line_of(text, *from), lines(is)));
        let missing = special(is).into_iter().filter(|c| !old.contains(*c)).map(name).collect::<Vec<_>>();
        if !missing.is_empty() {
            why.push(format!("The file has {} there, and old has not.", missing.join(", ")));
        } else {
            why.push(indents(is, old));
        }
        why.push("Copy it from there, without the line numbers.".into());
        return why.join("\n");
    }
    // The part of the file that is most like it.
    let want: Vec<String> = old.lines().map(simplest).filter(|l| l.len() > 3).collect();
    let have: Vec<String> = text.lines().map(simplest).collect();
    let score = |at: usize| -> usize {
        let near = &have[at..(at + want.len() * 2).min(have.len())];
        want.iter().filter(|w| near.contains(w)).count()
    };
    let best = (0..have.len()).filter(|i| want.contains(&have[*i])).map(|i| (score(i), i)).max_by_key(|(s, i)| (*s, usize::MAX - i));
    let near = best.map(|(_, i)| i).or_else(|| {
        let first = want.first()?;
        let like = |(i, l): (usize, &String)| (alike(first, l), i);
        have.iter().enumerate().map(like).filter(|(s, _)| *s > 60).max_by_key(|(s, i)| (*s, usize::MAX - i)).map(|(_, i)| i)
    });
    match near {
        Some(i) => format!(
            "old was not found in the file. The part most like it is:\n{}\nOld must be exactly what the file says, without the line numbers.",
            numbered(text, i + 1, (old.lines().count() + 4).min(SHOWN))
        ),
        None => "old was not found in the file, nor anything like it. Read the file again, or look for it with grep.".into(),
    }
}

/// How alike two lines are, in hundredths: the pairs of letters they share.
fn alike(a: &str, b: &str) -> usize {
    let pairs = |s: &str| s.as_bytes().windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>();
    let (a, mut b) = (pairs(a), pairs(b));
    let all = a.len() + b.len();
    let mut same: usize = 0;
    for p in a {
        if let Some(i) = b.iter().position(|q| *q == p) {
            b.swap_remove(i);
            same += 2;
        }
    }
    (same * 100).checked_div(all).unwrap_or(0)
}

fn indents(is: &str, old: &str) -> String {
    let kind = |s: &str| {
        let first = s.lines().find(|l| l.starts_with([' ', '\t']))?;
        Some(if first.starts_with('\t') { "tabs" } else { "spaces" })
    };
    match (kind(is), kind(old)) {
        (Some(a), Some(b)) if a != b => format!("The file is indented with {a}, and old with {b}."),
        _ => "The spaces or tabs differ.".into(),
    }
}

/// The letters that are easily taken for others, each once.
fn special(text: &str) -> Vec<char> {
    let mut all: Vec<char> = text.chars().filter(|c| plain(*c) != *c).collect();
    all.sort_unstable();
    all.dedup();
    all
}

fn name(c: char) -> String {
    let code = c as u32;
    if c.is_whitespace() { format!("no-break space (U+{code:04X})") } else { format!("{c} (U+{code:04X})") }
}

/// Such letters that an edit took away without putting them back.
pub fn lost(before: &str, after: &str) -> Option<String> {
    let count = |t: &str, c: char| t.matches(c).count();
    let gone: Vec<String> = special(before).into_iter().filter(|c| count(after, *c) < count(before, *c)).map(name).collect();
    (!gone.is_empty()).then(|| format!("Note: there is less of {} in the file than before. Put it back if that was not meant.", gone.join(", ")))
}

/// A part of the file as `read` shows it.
pub fn numbered(text: &str, from: usize, count: usize) -> String {
    let lines = text.lines().enumerate().skip(from.max(1) - 1).take(count.clamp(1, SHOWN));
    lines.map(|(n, l)| format!("{}\t{}", n + 1, l.chars().take(300).collect::<String>())).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(text: &str, old: &str, new: &str) -> Result<String, String> {
        replace(text, old, new, false).map(|r| r.0)
    }

    #[test]
    fn exactly_once() {
        assert_eq!(new("a b c", "b", "x").unwrap(), "a x c");
        assert!(new("a\nb\na\n", "a", "x").unwrap_err().contains("lines 1, 3"));
        assert_eq!(replace("a b a", "a", "x", true).unwrap().0, "x b x");
        assert_eq!(new("a\r\nb\r\nc", "a\nb", "a\nx").unwrap(), "a\r\nx\r\nc");
        assert_eq!(replace("1\n2\n3\n", "2\n", "x\ny\n", false).unwrap(), ("1\nx\ny\n3\n".into(), 2, 2));
    }

    #[test]
    fn what_is_surely_meant() {
        // Copied with its numbers.
        assert_eq!(new("a\n  b\nc\n", "2\t  b\n3\tc", "2\t  x\n3\tc").unwrap(), "a\n  x\nc\n");
        assert_eq!(new("a\n  b\n", "2\t  b", "  x").unwrap(), "a\n  x\n");
        // Spaces that cannot be seen.
        assert_eq!(new("a  \nb\nc\n", "a\nb", "x\nb").unwrap(), "x\nb\nc\n");
        assert_eq!(new("a\nb\nc\n", "a \nb\n", "x\nb\n").unwrap(), "x\nb\nc\n");
        assert_eq!(new("a \r\nb\r\nc", "a\nb", "x\ny").unwrap(), "x\r\ny\r\nc");
        // Moved sideways, all of it alike.
        assert_eq!(new("a {\n\t\tif b {\n\t\t\tc\n\t\t}\n}\n", "\tif b {\n\t\tc\n\t}", "\tif d {\n\t\tif e {\n\t\t\tc\n\t\t}\n\t}").unwrap(),
            "a {\n\t\tif d {\n\t\t\tif e {\n\t\t\t\tc\n\t\t\t}\n\t\t}\n}\n");
        assert_eq!(new("x\n\tif a {\n\t\tb()\n\t}\n", "    if a {\n        b()\n    }", "    if a {\n        if c {\n            b()\n        }\n    }").unwrap(),
            "x\n\tif a {\n\t\tif c {\n\t\t\tb()\n\t\t}\n\t}\n");
        assert_eq!(new("def f():\n    if a:\n        b\n", "if a:\n    b\n", "if a:\n    c\n").unwrap(), "def f():\n    if a:\n        c\n");
        // But not when there is no telling how, or when it could be either of two.
        assert!(new("if a:\n    b\n    c\n", "if a:\n  b\n      c", "if a:\n        d").is_err());
        assert!(new("a \nb\na \nb\n", "a\nb", "x").is_err());
    }

    #[test]
    fn says_what_the_file_says() {
        let e = new("x\n\tif a {\n\t\tb()\n", "    if a {\n    b()", "c").unwrap_err();
        assert!(e.contains("2\t\tif a {") && e.contains("with tabs, and old with spaces"), "{e}");
        let e = new("in “5–7\u{a0}days”\n", "in \"5-7 days\"", "c").unwrap_err();
        assert!(e.contains("1\tin “5–7") && e.contains("U+2013") && e.contains("no-break space (U+00A0)"), "{e}");
        let e = new("fn one() {\n    let total = 1;\n    total\n}\n", "fn one() {\n    let sum = 1;\n    total\n}", "c").unwrap_err();
        assert!(e.contains("most like it") && e.contains("2\t    let total = 1;"), "{e}");
        let e = new("def due_date(day, days):\n", "def due_dates(day, days):", "c").unwrap_err();
        assert!(e.contains("1\tdef due_date(day"), "{e}");
        assert!(new("a\n", "something else", "c").unwrap_err().contains("nor anything like it"));
    }

    #[test]
    fn lost_letters() {
        assert!(lost("a — b", "a - b").unwrap().contains("— (U+2014)"));
        assert_eq!(lost("a — b", "c — d “e”"), None);
    }
}
