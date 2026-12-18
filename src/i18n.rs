//! Tiny i18n. Language files hold one `key = value` per line (src/i18n/<code>.ftl).
//!
//! - The default (Korean) file is embedded in the binary.
//! - Language: NPC_LANG → first two letters of LANG/LC_ALL → default (also if the file is missing).
//! - To add a language, copy src/i18n/ko.ftl to <code>.ftl and translate the values (i18n/ next to the executable also works).
//! - `\n` in values is a newline; `{0}` `{1}` … are placeholders.
//! - Missing keys fall back to the default language, then to the key itself.

use std::collections::HashMap;
use std::sync::OnceLock;

const DEFAULT_FTL: &str = include_str!("i18n/ko.ftl");
const DEFAULT_LANG: &str = "ko";

struct Catalog {
    strings: HashMap<String, String>,
    fallback: HashMap<String, String>,
}

static CATALOG: OnceLock<Catalog> = OnceLock::new();

pub fn parse(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            m.insert(k.trim().to_string(), v.trim().replace("\\n", "\n"));
        }
    }
    m
}

fn wanted_lang() -> String {
    for var in ["NPC_LANG", "LC_ALL", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            let code: String = v.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_lowercase();
            if code.len() >= 2 && code != "c" && code != "posix" {
                return code;
            }
        }
    }
    DEFAULT_LANG.to_string()
}

fn load() -> Catalog {
    let fallback = parse(DEFAULT_FTL);
    let lang = wanted_lang();
    if lang != DEFAULT_LANG
        && let Some(text) = find_lang_file(&lang)
    {
        return Catalog { strings: parse(&text), fallback };
    }
    Catalog { strings: HashMap::new(), fallback }
}

fn find_lang_file(lang: &str) -> Option<String> {
    if !lang.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let name = format!("{lang}.ftl");
    let root = &crate::paths::get().root;
    let mut dirs = vec![root.join("src/i18n"), root.join("i18n")];
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        dirs.push(dir.join("i18n"));
    }
    dirs.iter().find_map(|d| std::fs::read_to_string(d.join(&name)).ok())
}

fn catalog() -> &'static Catalog {
    CATALOG.get_or_init(load)
}

/// Key → string.
pub fn get(key: &str) -> &'static str {
    let c = catalog();
    match c.strings.get(key).or_else(|| c.fallback.get(key)) {
        Some(s) => s.as_str(),
        None => Box::leak(key.to_string().into_boxed_str()),
    }
}

/// Fills {0} {1} … placeholders.
pub fn format(key: &str, args: &[&str]) -> String {
    let mut s = get(key).to_string();
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), a);
    }
    s
}

/// All keys of the default language file (for tests).
pub fn default_keys() -> Vec<String> {
    parse(DEFAULT_FTL).into_keys().collect()
}

/// `tr!("key")` → &'static str, `tr!("key", a, b)` → String
#[macro_export]
macro_rules! tr {
    ($key:expr) => { $crate::i18n::get($key) };
    ($key:expr, $($arg:expr),+ $(,)?) => { $crate::i18n::format($key, &[$(&*$arg),+]) };
}
