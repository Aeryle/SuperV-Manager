//! Translations.
//!
//! The English text is the key: `t!("Start")` shows "Start" unless the
//! active language has something else for it. A language is one JSON file,
//! named after its code:
//!
//! ```json
//! {
//!   "language": "Français",
//!   "strings": {
//!     "Start": "Démarrer",
//!     "Delete {name}?": "Supprimer {name} ?"
//!   }
//! }
//! ```
//!
//! Files are looked for in a `lang` folder next to the program and in the
//! settings folder, and are laid over the built-in ones string by string:
//! a file with three entries changes three texts and leaves the rest alone.
//! Anything a language does not translate stays English.
//!
//! The list of every text in the program is collected at build time (see
//! `build.rs`), so a complete, empty template can be written out for
//! translators at any time.

use std::collections::HashMap;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Looks up the translation of a text: `t!("Start")`. With arguments, fills
/// in the `{name}` places and gives a `String`: `t!("Delete {name}?", name = vm)`.
#[macro_export]
macro_rules! t {
    ($text:literal) => {
        $crate::i18n::tr($text)
    };
    ($text:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::tr($text),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+],
        )
    };
}

// Every text passed to `t!`, sorted: `pub static STRINGS: &[&str]`.
include!(concat!(env!("OUT_DIR"), "/strings.rs"));

/// Languages that are part of the program itself.
const BUILT_IN: &[(&str, &str)] = &[("fr", include_str!("lang/fr.json"))];

type Table = HashMap<String, &'static str>;

static ACTIVE: RwLock<Option<&'static Table>> = RwLock::new(None);

/// The translation of `text` in the active language, or `text` itself.
pub fn tr(text: &'static str) -> &'static str {
    match ACTIVE.read() {
        Ok(active) => match *active {
            Some(table) => table.get(text).copied().unwrap_or(text),
            None => text,
        },
        Err(_) => text,
    }
}

/// Replaces each `{name}` in `template` with the argument of that name.
/// Places without an argument are left as they are.
pub fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let known = after.find('}').and_then(|close| {
            let name = &after[..close];
            args.iter().find(|(key, _)| *key == name).map(|(_, value)| (close, value))
        });
        match known {
            Some((close, value)) => {
                use std::fmt::Write;
                let _ = write!(out, "{value}");
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The `{name}` places of a text, sorted.
pub fn placeholders(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if after[..close].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && close > 0 => {
                found.push(&after[..close]);
                rest = &after[close + 1..];
            }
            _ => rest = after,
        }
    }
    found.sort_unstable();
    found
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct LanguageFile {
    language: String,
    strings: HashMap<String, String>,
}

/// A language that can be chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Language {
    /// The file name without `.json`: "fr", "pt-BR".
    pub code: String,
    /// What the language calls itself: "Français".
    pub name: String,
}

fn valid_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 16
        && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !code.eq_ignore_ascii_case("template")
}

fn files_in(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let is_json = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            let code = path.file_stem()?.to_str()?.to_owned();
            (is_json && valid_code(&code)).then_some((code, path))
        })
        .collect();
    found.sort();
    found
}

fn parse(text: &str) -> Result<LanguageFile, String> {
    // Editors on Windows like to put a byte order mark in front.
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
}

/// Every language there is: English, the built-in ones, and those found in
/// `dirs`. A file that cannot be read is listed with its problem in `.1`.
pub fn available(dirs: &[PathBuf]) -> (Vec<Language>, Vec<String>) {
    let mut languages = vec![Language {
        code: "en".to_owned(),
        name: "English".to_owned(),
    }];
    let mut problems = Vec::new();
    let mut add = |code: &str, name: &str| {
        match languages.iter_mut().find(|l| l.code.eq_ignore_ascii_case(code)) {
            Some(existing) if !name.is_empty() => existing.name = name.to_owned(),
            Some(_) => {}
            None => languages.push(Language {
                code: code.to_owned(),
                name: if name.is_empty() { code.to_owned() } else { name.to_owned() },
            }),
        }
    };
    for (code, text) in BUILT_IN {
        if let Ok(file) = parse(text) {
            add(code, &file.language);
        }
    }
    for dir in dirs {
        for (code, path) in files_in(dir) {
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
                Ok(file) => add(&code, &file.language),
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
    }
    (languages, problems)
}

/// A translation is only used if it keeps the `{name}` places of the
/// original; otherwise a typo in a language file could hide a value.
fn usable(original: &str, translated: &str) -> bool {
    !translated.is_empty() && placeholders(original) == placeholders(translated)
}

fn load(code: &str, dirs: &[PathBuf]) -> Table {
    let mut table = Table::new();
    let mut lay = |file: LanguageFile| {
        for (original, translated) in file.strings {
            if usable(&original, &translated) {
                // Lives as long as the program; languages are switched rarely.
                table.insert(original, Box::leak(translated.into_boxed_str()));
            }
        }
    };
    for (built_in, text) in BUILT_IN {
        if built_in.eq_ignore_ascii_case(code)
            && let Ok(file) = parse(text)
        {
            lay(file);
        }
    }
    for dir in dirs {
        for (found, path) in files_in(dir) {
            if found.eq_ignore_ascii_case(code)
                && let Ok(file) = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t))
            {
                lay(file);
            }
        }
    }
    table
}

/// Makes `code` the language of the interface. "en" (or a code nothing is
/// known about) gives English.
pub fn activate(code: &str, dirs: &[PathBuf]) {
    let table = if code.eq_ignore_ascii_case("en") {
        Table::new()
    } else {
        load(code, dirs)
    };
    let table: Option<&'static Table> = if table.is_empty() {
        None
    } else {
        Some(Box::leak(Box::new(table)))
    };
    if let Ok(mut active) = ACTIVE.write() {
        *active = table;
    }
}

/// Picks the language for a setting: the setting itself if there is such a
/// language, otherwise the first language of the system that there is,
/// otherwise English. "fr-CA" falls back to "fr".
pub fn resolve(setting: &str, system: &[String], languages: &[Language]) -> String {
    let find = |wanted: &str| {
        let exact = languages.iter().find(|l| l.code.eq_ignore_ascii_case(wanted));
        let primary = wanted.split(['-', '_']).next().unwrap_or(wanted);
        exact
            .or_else(|| languages.iter().find(|l| l.code.eq_ignore_ascii_case(primary)))
            .map(|l| l.code.clone())
    };
    if !setting.is_empty() {
        return find(setting).unwrap_or_else(|| "en".to_owned());
    }
    system.iter().find_map(|wanted| find(wanted)).unwrap_or_else(|| "en".to_owned())
}

/// The display languages the user has set up in the operating system, most
/// wanted first.
#[cfg(windows)]
pub fn system_languages() -> Vec<String> {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let mut count = 0u32;
    let mut length = 0u32;
    // SAFETY: the first call only asks for the size; the second one gets a
    // buffer of exactly that size.
    unsafe {
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut length) == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u16; length as usize];
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut length) == 0 {
            return Vec::new();
        }
        buffer
            .split(|unit| *unit == 0)
            .filter(|name| !name.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }
}

#[cfg(not(windows))]
pub fn system_languages() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter_map(|value| value.split(['.', '@']).next().map(|code| code.replace('_', "-")))
        .filter(|code| !code.is_empty() && code != "C" && code != "POSIX")
        .collect()
}

/// A language file with every text of the program and nothing translated,
/// or with the translations of `code` filled in where there are any.
pub fn template(code: &str, dirs: &[PathBuf]) -> String {
    let known = if code.is_empty() { Table::new() } else { load(code, dirs) };
    let strings: serde_json::Map<String, serde_json::Value> = STRINGS
        .iter()
        .map(|text| {
            let translated = known.get(*text).copied().unwrap_or("");
            ((*text).to_owned(), serde_json::Value::String(translated.to_owned()))
        })
        .collect();
    let file = serde_json::json!({
        "language": "",
        "strings": strings,
    });
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

const README: &str = "\
Translations of Super-V Manager
===============================

Each language is one file in this folder, named after its code:
fr.json, de.json, pt-BR.json ...

  {
    \"language\": \"Deutsch\",
    \"strings\": {
      \"Start\": \"Starten\",
      \"Delete {name}?\": \"{name} löschen?\"
    }
  }

- \"language\" is the name shown in the menu.
- On the left is the English text exactly as the program has it, on the
  right your text. Keep the {places} in braces as they are; they are filled
  in by the program. A translation that drops or renames one is ignored.
- Leave a text out (or empty) to keep it in English.
- template.json lists every text. Copy it, rename the copy, fill it in.
- A file here is laid over a built-in language of the same code, so a file
  with a few entries is enough to change a few texts.
- Choose the language in the menu (Language). After editing a file, choose
  \"Reload translations\" there.
";

/// Creates the translations folder with its instructions and a fresh
/// template. Existing language files are left alone.
pub fn prepare_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(dir.join("README.txt"), README).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("template.json"), template("", &[])).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_filled_in_by_name() {
        assert_eq!(fill("Delete {name}?", &[("name", &"Box")]), "Delete Box?");
        assert_eq!(fill("{a} of {b}", &[("b", &2), ("a", &1)]), "1 of 2");
        // In another language the order may differ.
        assert_eq!(fill("{b} : {a}", &[("a", &1), ("b", &2)]), "2 : 1");
        // Unknown places and stray braces are left alone.
        assert_eq!(fill("{x} {name} } {", &[("name", &"n")]), "{x} n } {");
        assert_eq!(fill("no places", &[]), "no places");
        assert_eq!(fill("{name}{name}", &[("name", &"é")]), "éé");
    }

    #[test]
    fn places_are_found_for_comparison() {
        assert_eq!(placeholders("Delete {name} from {folder}?"), ["folder", "name"]);
        assert_eq!(placeholders("{ not one } {} {a b}"), Vec::<&str>::new());
        assert!(usable("Delete {name}?", "Supprimer {name} ?"));
        assert!(!usable("Delete {name}?", "Supprimer {nom} ?"));
        assert!(!usable("Delete {name}?", "Supprimer ?"));
        assert!(!usable("Start", ""));
    }

    #[test]
    fn without_a_language_the_text_itself_is_shown() {
        // The tests never activate a language, so this holds for all of them.
        assert_eq!(tr("Some text nobody translated"), "Some text nobody translated");
        assert_eq!(t!("Hello {who}", who = "you"), "Hello you");
    }

    #[test]
    fn the_language_is_chosen_from_the_setting_or_the_system() {
        let languages = [
            Language { code: "en".into(), name: "English".into() },
            Language { code: "fr".into(), name: "Français".into() },
            Language { code: "pt-BR".into(), name: "Português".into() },
        ];
        let system = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(resolve("fr", &system(&["de-DE"]), &languages), "fr");
        assert_eq!(resolve("", &system(&["fr-CA", "en-US"]), &languages), "fr");
        assert_eq!(resolve("", &system(&["de-DE", "pt-BR"]), &languages), "pt-BR");
        assert_eq!(resolve("", &system(&["de-DE"]), &languages), "en");
        assert_eq!(resolve("", &system(&[]), &languages), "en");
        // A language that has gone away falls back to English, not to the system's.
        assert_eq!(resolve("xx", &system(&["fr-FR"]), &languages), "en");
    }

    #[test]
    fn files_in_a_folder_add_and_override_languages() {
        let dir = std::env::temp_dir().join(format!("superv-lang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        prepare_folder(&dir).unwrap();
        std::fs::write(
            dir.join("xx.json"),
            "\u{feff}{\"language\": \"Test\", \"strings\": {\"Start\": \"Go\", \"Delete {name}?\": \"Gone\"}}",
        )
        .unwrap();
        std::fs::write(dir.join("broken.json"), "{ not json").unwrap();
        let dirs = [dir.clone()];
        let (languages, problems) = available(&dirs);
        assert_eq!(languages[0].code, "en");
        assert!(languages.iter().any(|l| l.code == "xx" && l.name == "Test"));
        assert!(languages.iter().any(|l| l.code == "fr"));
        // The template is not a language, and the broken file is reported.
        assert!(!languages.iter().any(|l| l.code == "template"));
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("broken.json"));

        let table = load("xx", &dirs);
        assert_eq!(table.get("Start").copied(), Some("Go"));
        // Dropped its place, so it is not used.
        assert_eq!(table.get("Delete {name}?"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_template_lists_every_text_once() {
        assert!(STRINGS.len() > 50, "the build script found only {} texts", STRINGS.len());
        assert!(STRINGS.windows(2).all(|pair| pair[0] < pair[1]), "sorted and unique");
        let template: LanguageFile = parse(&template("", &[])).unwrap();
        assert_eq!(template.strings.len(), STRINGS.len());
        assert!(template.strings.values().all(String::is_empty));
    }

    #[test]
    fn built_in_languages_are_complete_and_sound() {
        for (code, text) in BUILT_IN {
            let file = parse(text).unwrap_or_else(|e| panic!("{code}: {e}"));
            assert!(!file.language.is_empty(), "{code} has no name");
            let mut stale = Vec::new();
            let mut broken = Vec::new();
            for (original, translated) in &file.strings {
                if !STRINGS.contains(&original.as_str()) {
                    stale.push(original.clone());
                } else if !usable(original, translated) {
                    broken.push(original.clone());
                }
            }
            assert!(stale.is_empty(), "{code} translates texts the program no longer has: {stale:#?}");
            assert!(broken.is_empty(), "{code} loses a {{place}} in: {broken:#?}");
            let missing: Vec<_> = STRINGS.iter().filter(|s| !file.strings.contains_key(**s)).collect();
            assert!(missing.is_empty(), "{code} does not translate: {missing:#?}");
        }
    }
}
