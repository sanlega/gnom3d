//! User-facing text in English and Spanish.
//!
//! The English text is the key: code writes `t!("Save")` (a `&'static str`) or
//! `tf!("{n} objects", n = count)` (a `String`, `{name}` placeholders), and in Spanish the text is
//! looked up in the catalogue under `src/es/`, one file per area of the code. Text missing from the
//! catalogue shows in English; the `catalogue_covers_every_text` test fails for it, and for
//! catalogue entries no code uses any more.
//!
//! The language is process-wide: [`init`] at start-up picks the saved choice or the system's,
//! [`set_language`] changes it (and saves it) from the UI.

mod es;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// A language GNOM3D speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    English,
    Spanish,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::English, Language::Spanish];

    /// ISO 639-1 code, as saved in the settings file.
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Spanish => "es",
        }
    }

    /// Name in its own language, for language pickers.
    pub fn native_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Spanish => "Español",
        }
    }

    /// Parses a code or a locale tag such as `es`, `es-ES`, `es_AR.UTF-8`; `None` for others.
    pub fn from_tag(tag: &str) -> Option<Language> {
        let primary = tag.trim().split(['-', '_', '.', '@']).next()?.to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Language::English),
            "es" => Some(Language::Spanish),
            _ => None,
        }
    }
}

/// What the user chose: follow the system, or one language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
    System,
    Fixed(Language),
}

static CURRENT: AtomicU8 = AtomicU8::new(0);
static PREFERENCE: AtomicU8 = AtomicU8::new(0);

fn encode(l: Language) -> u8 {
    match l {
        Language::English => 0,
        Language::Spanish => 1,
    }
}

fn decode(v: u8) -> Language {
    if v == 1 { Language::Spanish } else { Language::English }
}

/// The language text is shown in now.
pub fn language() -> Language {
    decode(CURRENT.load(Ordering::Relaxed))
}

/// The user's choice (system or a fixed language).
pub fn preference() -> Preference {
    match PREFERENCE.load(Ordering::Relaxed) {
        0 => Preference::System,
        v => Preference::Fixed(decode(v - 1)),
    }
}

/// Shows text in `lang` for this process only (tests, the CLI's `--lang`); nothing is saved.
pub fn use_language(lang: Language) {
    CURRENT.store(encode(lang), Ordering::Relaxed);
}

/// The system's language when GNOM3D speaks it, else English. `GNOM3D_LANG` overrides it.
pub fn system_language() -> Language {
    if let Some(l) = std::env::var("GNOM3D_LANG").ok().as_deref().and_then(Language::from_tag) {
        return l;
    }
    sys_locale::get_locales().find_map(|tag| Language::from_tag(&tag)).unwrap_or(Language::English)
}

/// Settings file holding the choice (`en`, `es`; missing = follow the system), next to the report
/// logo: `%APPDATA%\GNOM3D\language`, `$XDG_CONFIG_HOME/GNOM3D/language` or `~/.config/GNOM3D/language`.
pub fn settings_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("GNOM3D").join("language"))
}

/// Start-up: the saved choice if there is one, else the system's language. `GNOM3D_LANG` wins.
pub fn init() -> Language {
    let saved = settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| Language::from_tag(&s))
        .map_or(Preference::System, Preference::Fixed);
    apply(saved);
    if let Some(l) = std::env::var("GNOM3D_LANG").ok().as_deref().and_then(Language::from_tag) {
        use_language(l);
    }
    language()
}

fn apply(p: Preference) {
    PREFERENCE.store(
        match p {
            Preference::System => 0,
            Preference::Fixed(l) => encode(l) + 1,
        },
        Ordering::Relaxed,
    );
    use_language(match p {
        Preference::System => system_language(),
        Preference::Fixed(l) => l,
    });
}

/// Changes the language from the UI and remembers it for the next start.
pub fn set_preference(p: Preference) -> Result<(), String> {
    apply(p);
    let path = settings_path().ok_or("no settings folder")?;
    match p {
        Preference::System => match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
        Preference::Fixed(l) => {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, l.code()).map_err(|e| e.to_string())
        }
    }
}

fn spanish() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| es::CATALOGUES.iter().flat_map(|c| c.iter().copied()).collect())
}

/// `en` in the current language. Use the [`t!`] macro, which the catalogue test can find.
pub fn tr(en: &'static str) -> &'static str {
    match language() {
        Language::English => en,
        Language::Spanish => spanish().get(en).copied().unwrap_or(en),
    }
}

/// Fills `{name}` placeholders of an already translated template.
pub fn fill(template: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = template.to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

/// Translated text: `t!("Save")`.
#[macro_export]
macro_rules! t {
    ($en:literal) => {
        $crate::tr($en)
    };
}

/// Translated text with `{name}` placeholders: `tf!("{n} objects", n = count)`. Format numbers
/// first when they need a precision: `tf!("{v} m", v = format!("{x:.2}"))`.
#[macro_export]
macro_rules! tf {
    ($en:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::fill($crate::tr($en), &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*])
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    #[test]
    fn tags_parse() {
        assert_eq!(Language::from_tag("es-ES"), Some(Language::Spanish));
        assert_eq!(Language::from_tag("es_AR.UTF-8"), Some(Language::Spanish));
        assert_eq!(Language::from_tag("en-GB"), Some(Language::English));
        assert_eq!(Language::from_tag("fr-FR"), None);
    }

    #[test]
    fn placeholders_are_filled() {
        assert_eq!(fill("{n} of {total}", &[("n", &3), ("total", &"7")]), "3 of 7");
    }

    /// Every `t!`/`tf!` literal in the workspace's Rust code.
    fn texts_in_code() -> BTreeMap<String, String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut found = BTreeMap::new();
        let mut stack = vec![root.join("apps"), root.join("crates")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    if !p.ends_with("target") && !p.ends_with("i18n") {
                        stack.push(p);
                    }
                } else if p.extension().is_some_and(|e| e == "rs") {
                    let src = std::fs::read_to_string(&p).unwrap();
                    for lit in macro_literals(&src) {
                        found.entry(lit).or_insert_with(|| p.display().to_string());
                    }
                }
            }
        }
        found
    }

    /// String literals right after `t!(` or `tf!(` (plain and raw `r#"…"#` literals).
    fn macro_literals(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        for m in ["t!(", "tf!("] {
            let mut rest = src;
            while let Some(i) = rest.find(m) {
                let before = rest[..i].chars().last();
                rest = &rest[i + m.len()..];
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let s = rest.trim_start();
                if let Some(body) = s.strip_prefix("r#\"") {
                    if let Some(end) = body.find("\"#") {
                        out.push(body[..end].to_string());
                    }
                } else if let Some(body) = s.strip_prefix('"') {
                    let mut lit = String::new();
                    let mut chars = body.chars();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => match chars.next() {
                                Some('n') => lit.push('\n'),
                                Some('t') => lit.push('\t'),
                                Some('\n') => {
                                    // line continuation: skip the next line's indentation
                                    let rest: String = chars.clone().collect();
                                    let skipped = rest.len() - rest.trim_start().len();
                                    for _ in 0..rest[..skipped].chars().count() {
                                        chars.next();
                                    }
                                }
                                Some(o) => lit.push(o),
                                None => {}
                            },
                            c => lit.push(c),
                        }
                    }
                    out.push(lit);
                }
            }
        }
        out
    }

    #[test]
    fn catalogue_covers_every_text() {
        let code = texts_in_code();
        let mut seen = BTreeMap::new();
        let mut dupes = Vec::new();
        for (en, es) in es::CATALOGUES.iter().flat_map(|c| c.iter()) {
            if let Some(prev) = seen.insert(*en, *es)
                && prev != *es
            {
                dupes.push(format!("{en:?}: {prev:?} vs {es:?}"));
            }
        }
        let missing: Vec<_> =
            code.iter().filter(|(en, _)| !seen.contains_key(en.as_str())).map(|(en, f)| format!("{en:?} ({f})")).collect();
        let used: BTreeSet<&str> = code.keys().map(String::as_str).collect();
        let unused: Vec<_> = seen.keys().filter(|en| !used.contains(*en)).collect();
        let bad_placeholders: Vec<_> =
            seen.iter().filter(|(en, es)| placeholders(en) != placeholders(es)).map(|(en, es)| format!("{en:?} -> {es:?}")).collect();
        assert!(dupes.is_empty(), "one English text, two translations:\n{}", dupes.join("\n"));
        assert!(missing.is_empty(), "no Spanish for:\n{}", missing.join("\n"));
        assert!(unused.is_empty(), "catalogue entries no code uses: {unused:?}");
        assert!(bad_placeholders.is_empty(), "placeholders differ:\n{}", bad_placeholders.join("\n"));
    }

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(i) = rest.find('{') {
            rest = &rest[i + 1..];
            if let Some(j) = rest.find('}') {
                let name = &rest[..j];
                if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    out.insert(name.to_string());
                }
                rest = &rest[j + 1..];
            }
        }
        out
    }

    #[test]
    fn spanish_lookup_and_fallback() {
        use_language(Language::Spanish);
        assert_eq!(tr("text no catalogue has"), "text no catalogue has");
        use_language(Language::English);
    }
}
