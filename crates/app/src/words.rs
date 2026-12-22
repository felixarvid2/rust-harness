//! Numbers as people write them.

use loriner_core::words::swedish;

fn decimal(n: f64, places: usize) -> String {
    let s = format!("{n:.places$}");
    if swedish() { s.replace('.', ",") } else { s }
}

/// Milliseconds: "0,8 s", "12 s", "2 min 5 s", "1 h 4 min".
pub fn time(ms: u64) -> String {
    match ms / 1000 {
        0..10 => format!("{} s", decimal(ms as f64 / 1000.0, 1)),
        s @ 10..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// The same in whole seconds, for a clock that runs.
pub fn seconds(ms: u64) -> String {
    if ms < 10_000 { format!("{} s", ms / 1000) } else { time(ms) }
}

/// Tokens: "840", "4,2k", "128k", "1M".
pub fn count(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..10_000 => format!("{}k", trim(decimal(n as f64 / 1000.0, 1))),
        10_000..1_000_000 => format!("{}k", n / 1000),
        _ => format!("{}M", trim(decimal(n as f64 / 1_000_000.0, 1))),
    }
}

fn trim(s: String) -> String {
    s.strip_suffix(",0").or(s.strip_suffix(".0")).map(str::to_string).unwrap_or(s)
}

/// Dollars: small sums need more decimals.
pub fn money(usd: f64) -> String {
    let places = if usd >= 1.0 { 2 } else if usd >= 0.01 { 3 } else { 4 };
    format!("${}", decimal(usd, places))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let s = |t: &str| if swedish() { t.replace('.', ",") } else { t.to_string() };
        assert_eq!(time(840), s("0.8 s"));
        assert_eq!(time(12_300), "12 s");
        assert_eq!(time(125_000), "2 min 5 s");
        assert_eq!(seconds(2_900), "2 s");
        assert_eq!(count(999), "999");
        assert_eq!(count(4_230), s("4.2k"));
        assert_eq!(count(128_400), "128k");
        assert_eq!(count(1_000_000), "1M");
        assert_eq!(money(0.0123), s("$0.012"));
    }
}
