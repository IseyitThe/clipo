//! Translations. Languages are embedded at compile time, so adding one is a new
//! JSON file plus one line in `LANGUAGES`.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

static EN: &str = include_str!("../locales/en.json");
static TR: &str = include_str!("../locales/tr.json");

/// (code, native name, embedded json)
const LANGUAGES: &[(&str, &str, &str)] = &[("en", "English", EN), ("tr", "Türkçe", TR)];

fn active() -> &'static RwLock<HashMap<String, String>> {
    static ACTIVE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(parse(EN)))
}

fn english() -> &'static HashMap<String, String> {
    static ENGLISH: OnceLock<HashMap<String, String>> = OnceLock::new();
    ENGLISH.get_or_init(|| parse(EN))
}

fn parse(json: &str) -> HashMap<String, String> {
    serde_json::from_str(json).unwrap_or_default()
}

pub fn languages() -> &'static [(&'static str, &'static str)] {
    static LIST: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    LIST.get_or_init(|| LANGUAGES.iter().map(|(code, name, _)| (*code, *name)).collect())
        .as_slice()
}

pub fn current() -> String {
    active()
        .read()
        .map(|m| m.get("__code").cloned().unwrap_or_else(|| "en".into()))
        .unwrap_or_else(|_| "en".into())
}

/// Resolve a language preference ("system" or a code) and load it.
pub fn init(preference: &str) {
    let code = if preference == "system" || preference.is_empty() {
        system_language()
    } else {
        preference.to_string()
    };
    let json = LANGUAGES
        .iter()
        .find(|(c, _, _)| *c == code.as_str())
        .map(|(_, _, json)| *json)
        .unwrap_or(EN);
    let mut map = parse(json);
    if code != "en" {
        // Fill any missing key from English so the UI never shows a raw key.
        for (k, v) in english() {
            map.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    map.insert("__code".into(), code);
    if let Ok(mut guard) = active().write() {
        *guard = map;
    }
}

fn system_language() -> String {
    // Turkish UI language id is 0x1F; everything else falls back to English.
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    if (id & 0x3FF) == 0x1F {
        "tr".into()
    } else {
        "en".into()
    }
}

/// Translate a key. Unknown keys return the key itself, which makes missing
/// translations obvious instead of silent.
pub fn t(key: &str) -> String {
    if let Ok(map) = active().read() {
        if let Some(value) = map.get(key) {
            return value.clone();
        }
    }
    key.to_string()
}

/// Same as [`t`] but takes a `&'static str`, which is the common case.
pub fn ts(key: &'static str) -> String {
    t(key)
}
