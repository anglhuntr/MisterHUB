//! The languages MisterHUB speaks besides English: here, the tray menu and the words it draws on
//! the hub itself; the Settings window reads the same files (served at `/i18n/<code>.json`).
//!
//! Each file maps English text to its translation. Text with parts filled in is written with
//! `{0}`, `{1}`… where the parts go. The translations are machine-written until a native speaker
//! has checked them: see `src/i18n/README.md`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use crate::log;

/// Code, own name and file of each language besides English.
pub const LANGUAGES: &[(&str, &str, &str)] = &[
    ("es", "Español", include_str!("i18n/es.json")),
    ("fr", "Français", include_str!("i18n/fr.json")),
    ("de", "Deutsch", include_str!("i18n/de.json")),
    ("ja", "日本語", include_str!("i18n/ja.json")),
    ("zh-Hans", "简体中文", include_str!("i18n/zh-Hans.json")),
];

/// The file of language `code`, to hand to the Settings window.
pub fn file(code: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|(c, ..)| *c == code)
        .map(|(.., f)| *f)
}

type Words = Arc<HashMap<String, String>>;

/// The language in use (`None`: English) and its words.
static CURRENT: RwLock<Option<(&'static str, Words)>> = RwLock::new(None);
/// Goes up each time the language changes, so the tray knows to relabel its menu.
static CHANGES: AtomicUsize = AtomicUsize::new(0);

/// The language `choice` names (`config.toml`'s `language`): a code from [`LANGUAGES`], `"en"`,
/// or nothing or `"system"` for Windows' own language.
pub fn resolve(choice: Option<&str>) -> &'static str {
    let want = match choice.map(str::trim) {
        None | Some("") | Some("system") => system(),
        Some(c) => c,
    };
    LANGUAGES
        .iter()
        .map(|(c, ..)| *c)
        .find(|c| c.eq_ignore_ascii_case(want))
        .unwrap_or("en")
}

/// Speak the language `choice` names from now on.
pub fn set(choice: Option<&str>) {
    let code = resolve(choice);
    let mut cur = CURRENT.write().unwrap_or_else(|e| e.into_inner());
    if cur.as_ref().map_or("en", |(c, _)| *c) == code {
        return;
    }
    *cur = file(code).map(|f| (code, Arc::new(words(f))));
    CHANGES.fetch_add(1, Ordering::SeqCst);
    log!("language: {code}");
}

/// The code of the language in use: `"en"` or one of [`LANGUAGES`]'.
pub fn current() -> &'static str {
    let cur = CURRENT.read().unwrap_or_else(|e| e.into_inner());
    cur.as_ref().map_or("en", |(c, _)| *c)
}

/// How many times the language has changed.
pub fn changes() -> usize {
    CHANGES.load(Ordering::SeqCst)
}

/// `en` in the language in use.
pub fn tr(en: &str) -> Cow<'_, str> {
    let cur = CURRENT.read().unwrap_or_else(|e| e.into_inner());
    match cur.as_ref().and_then(|(_, w)| w.get(en)) {
        Some(t) => Cow::Owned(t.clone()),
        None => Cow::Borrowed(en),
    }
}

/// `en`, with `{0}`, `{1}`… in it, in the language in use with `parts` put in.
pub fn trf(en: &str, parts: &[&dyn std::fmt::Display]) -> String {
    let mut out = tr(en).into_owned();
    for (i, p) in parts.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), &p.to_string());
    }
    out
}

/// The English → translation map in a language file.
fn words(file: &str) -> HashMap<String, String> {
    let v: serde_json::Value = match serde_json::from_str(file) {
        Ok(v) => v,
        Err(e) => {
            log!("a language file doesn't read: {e}");
            return HashMap::new();
        }
    };
    v.get("strings")
        .and_then(|s| s.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .filter(|(_, v)| !v.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Windows' display language, as one of [`LANGUAGES`]' codes or `"en"`.
#[cfg(windows)]
pub fn system() -> &'static str {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    // SAFETY: no arguments; returns a language id.
    let id = unsafe { GetUserDefaultUILanguage() };
    from_langid(id)
}

#[cfg(not(windows))]
pub fn system() -> &'static str {
    let lang = std::env::var("LANG").unwrap_or_default();
    let lang = lang.split(['.', '@']).next().unwrap_or("");
    match lang.split(['_', '-']).next().unwrap_or("") {
        "es" => "es",
        "fr" => "fr",
        "de" => "de",
        "ja" => "ja",
        "zh" if lang.ends_with("CN") || lang.ends_with("SG") => "zh-Hans",
        _ => "en",
    }
}

/// A Windows language id's language, if MisterHUB speaks it. Chinese only in its simplified
/// writing (China, Singapore).
#[cfg_attr(not(windows), allow(dead_code))]
fn from_langid(id: u16) -> &'static str {
    let (primary, sub) = (id & 0x3ff, id >> 10);
    match primary {
        0x0a => "es",
        0x0c => "fr",
        0x07 => "de",
        0x11 => "ja",
        0x04 if sub == 0x02 || sub == 0x04 => "zh-Hans",
        _ => "en",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_language_ids() {
        assert_eq!(from_langid(0x0407), "de"); // German, Germany
        assert_eq!(from_langid(0x0c0a), "es"); // Spanish, Spain (modern)
        assert_eq!(from_langid(0x080a), "es"); // Spanish, Mexico
        assert_eq!(from_langid(0x040c), "fr");
        assert_eq!(from_langid(0x0411), "ja");
        assert_eq!(from_langid(0x0804), "zh-Hans"); // China
        assert_eq!(from_langid(0x0404), "en"); // Taiwan: traditional writing
        assert_eq!(from_langid(0x0409), "en");
    }

    #[test]
    fn every_file_reads_and_keeps_its_parts() {
        for (code, _, file) in LANGUAGES {
            let v: serde_json::Value =
                serde_json::from_str(file).unwrap_or_else(|e| panic!("{code}: {e}"));
            assert_eq!(v["language"], *code);
            for (en, t) in v["strings"].as_object().unwrap() {
                let t = t.as_str().unwrap();
                if t.is_empty() {
                    continue;
                }
                // Every {n} in the English is in the translation, and nothing else is.
                let holes = |s: &str| {
                    let mut v: Vec<String> = s
                        .match_indices('{')
                        .filter_map(|(i, _)| {
                            let rest = &s[i + 1..];
                            let end = rest.find('}')?;
                            rest[..end].parse::<u8>().ok().map(|n| n.to_string())
                        })
                        .collect();
                    v.sort();
                    v.dedup();
                    v
                };
                assert_eq!(holes(en), holes(t), "{code}: {en:?} → {t:?}");
            }
        }
    }

    #[test]
    fn every_language_has_the_same_strings() {
        let keys = |file: &str| {
            let v: serde_json::Value = serde_json::from_str(file).unwrap();
            let mut k: Vec<String> = v["strings"].as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        let first = keys(LANGUAGES[0].2);
        for (code, _, file) in &LANGUAGES[1..] {
            let these = keys(file);
            let missing: Vec<_> = first
                .iter()
                .filter(|k| !these.contains(k))
                .take(5)
                .collect();
            let extra: Vec<_> = these
                .iter()
                .filter(|k| !first.contains(k))
                .take(5)
                .collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{code} against {}: missing {missing:?}, extra {extra:?}",
                LANGUAGES[0].0
            );
        }
    }

    #[test]
    fn unknown_choices_mean_english() {
        assert_eq!(resolve(Some("de")), "de");
        assert_eq!(resolve(Some("DE")), "de");
        assert_eq!(resolve(Some("en")), "en");
        assert_eq!(resolve(Some("klingon")), "en");
    }
}
