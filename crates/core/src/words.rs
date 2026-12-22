//! Swedish or English: as the user has chosen, or from the locale.

use std::{
    env,
    sync::atomic::{AtomicU8, Ordering},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// The computer's.
    #[default]
    Auto,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "sv")]
    Swedish,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::Auto, Language::English, Language::Swedish];

    /// Languages are named in themselves, so that they can be found.
    pub fn name(self) -> &'static str {
        match self {
            Language::Auto => tr("Datorns språk", "The computer's language"),
            Language::English => "English",
            Language::Swedish => "Svenska",
        }
    }
}

const UNKNOWN: u8 = 0;
const ENGLISH: u8 = 1;
const SWEDISH: u8 = 2;

static NOW: AtomicU8 = AtomicU8::new(UNKNOWN);

/// From now on everything is said in this language.
pub fn speak(language: Language) {
    let swedish = match language {
        Language::Auto => swedish_here(|k| env::var(k).ok()),
        Language::English => false,
        Language::Swedish => true,
    };
    NOW.store(if swedish { SWEDISH } else { ENGLISH }, Ordering::Relaxed);
}

fn swedish_here(var: impl Fn(&str) -> Option<String>) -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|k| var(k).filter(|v| !v.is_empty()))
        .is_some_and(|v| v.starts_with("sv"))
}

pub fn swedish() -> bool {
    if NOW.load(Ordering::Relaxed) == UNKNOWN {
        speak(if cfg!(test) { Language::English } else { Language::Auto });
    }
    NOW.load(Ordering::Relaxed) == SWEDISH
}

pub fn tr<'a>(sv: &'a str, en: &'a str) -> &'a str {
    if swedish() { sv } else { en }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_locale_decides_when_nobody_has() {
        let with = |k: &'static str, v: &'static str| move |asked: &str| (asked == k).then(|| v.to_string());
        assert!(swedish_here(with("LANG", "sv_SE.UTF-8")));
        assert!(!swedish_here(with("LANG", "en_US.UTF-8")));
        assert!(!swedish_here(with("LC_TIME", "sv_SE.UTF-8")));
        let both = |k: &str| match k {
            "LC_ALL" => Some("en_GB".to_string()),
            _ => Some("sv_SE".to_string()),
        };
        assert!(!swedish_here(both));
    }
}
