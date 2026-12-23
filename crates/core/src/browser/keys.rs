//! Keys as Chromium wants to hear of them.

use serde_json::{Value, json};

/// The names in the web's own words, with the numbers that pages go by.
const NAMED: [(&str, u32, &str); 15] = [
    ("Enter", 13, "\r"),
    ("Tab", 9, ""),
    ("Escape", 27, ""),
    ("Backspace", 8, ""),
    ("Delete", 46, ""),
    ("ArrowLeft", 37, ""),
    ("ArrowUp", 38, ""),
    ("ArrowRight", 39, ""),
    ("ArrowDown", 40, ""),
    ("Home", 36, ""),
    ("End", 35, ""),
    ("PageUp", 33, ""),
    ("PageDown", 34, ""),
    ("Space", 32, " "),
    ("Insert", 45, ""),
];

/// Down and up, for `Input.dispatchKeyEvent`: "Enter", "a", "Control+Shift+k".
pub fn press(keys: &str) -> Result<[Value; 2], String> {
    // "Control++" is a plus.
    let (held, key) = match keys.strip_suffix("++") {
        Some(h) => (h, "+"),
        None => keys.rsplit_once('+').filter(|(_, k)| !k.is_empty()).unwrap_or(("", keys)),
    };
    let mut modifiers = 0;
    for m in held.split('+').filter(|m| !m.is_empty()) {
        modifiers |= match m {
            "Alt" => 1,
            "Control" | "Ctrl" => 2,
            "Meta" => 4,
            "Shift" => 8,
            _ => return Err(format!("{m}: not a key that is held. There are Control, Shift, Alt and Meta.")),
        };
    }
    let one = key.chars().next().filter(|_| key.chars().count() == 1);
    let function = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=12).contains(n));
    let (name, code, number, text) = match (NAMED.iter().find(|(n, ..)| *n == key), one, function) {
        (Some((n, number, text)), ..) => (if *n == "Space" { " " } else { n }.to_string(), n.to_string(), *number, text.to_string()),
        (_, Some(' '), _) => (" ".into(), "Space".into(), 32, " ".into()),
        (_, Some(c), _) => {
            let up = c.to_ascii_uppercase();
            let code = if up.is_ascii_uppercase() { format!("Key{up}") } else if up.is_ascii_digit() { format!("Digit{up}") } else { String::new() };
            (c.to_string(), code, if up.is_ascii_alphanumeric() { u32::from(up) } else { 0 }, c.to_string())
        }
        (.., Some(n)) => (key.into(), key.into(), 111 + n, String::new()),
        _ => return Err(format!("{key}: not a key. It is one letter, F1 to F12, or {}.", NAMED.map(|(n, ..)| n).join(", "))),
    };
    // With Control or Alt it is a command and writes nothing.
    let text = if modifiers & 7 == 0 { text } else { String::new() };
    let command = (modifiers == 2).then_some(match key {
        "a" => "selectAll",
        "c" => "copy",
        "v" => "paste",
        "x" => "cut",
        "z" => "undo",
        "y" => "redo",
        _ => "",
    });
    let mut down = json!({"type": if text.is_empty() { "rawKeyDown" } else { "keyDown" }, "key": name, "code": code,
        "windowsVirtualKeyCode": number, "nativeVirtualKeyCode": number, "modifiers": modifiers});
    let mut up = down.clone();
    up["type"] = json!("keyUp");
    if !text.is_empty() {
        down["text"] = json!(text);
    }
    if let Some(c) = command.filter(|c| !c.is_empty()) {
        down["commands"] = json!([c]);
    }
    Ok([down, up])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_what_is_held() {
        let [down, up] = press("Enter").unwrap();
        assert_eq!((&down["text"], &down["windowsVirtualKeyCode"], &up["type"]), (&json!("\r"), &json!(13), &json!("keyUp")));
        let [down, _] = press("Control+a").unwrap();
        assert_eq!((&down["modifiers"], &down["commands"], down.get("text")), (&json!(2), &json!(["selectAll"]), None));
        assert_eq!(press("Shift+Tab").unwrap()[0]["modifiers"], 8);
        assert_eq!(press("+").unwrap()[0]["text"], "+");
        assert_eq!(press("Control++").unwrap()[0]["key"], "+");
        assert_eq!(press("å").unwrap()[0]["text"], "å");
        assert_eq!(press("F5").unwrap()[0]["windowsVirtualKeyCode"], 116);
        assert!(press("Entr").is_err() && press("Hyper+a").is_err());
    }
}
