//! Swedish or English, from the locale.

use std::{env, sync::OnceLock};

pub fn swedish() -> bool {
    static SV: OnceLock<bool> = OnceLock::new();
    *SV.get_or_init(|| {
        if cfg!(test) {
            return false;
        }
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| env::var(k).ok().filter(|v| !v.is_empty()))
            .is_some_and(|v| v.starts_with("sv"))
    })
}

pub fn tr<'a>(sv: &'a str, en: &'a str) -> &'a str {
    if swedish() { sv } else { en }
}
