//! Checks that every i18n key used in code exists in ko.ftl and that no key is unused.
use std::collections::BTreeSet;
use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(std::fs::read_to_string(p).unwrap());
        }
    }
}

/// Quoted "abc-def"-like strings used as tr!/get/label arguments.
fn used_keys() -> BTreeSet<String> {
    let mut texts = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut texts);
    let mut keys = BTreeSet::new();
    let defined: BTreeSet<String> = npc_connect::i18n::default_keys().into_iter().collect();
    for t in &texts {
        let mut i = 0;
        while let Some(off) = t[i..].find('"') {
            let s = i + off + 1;
            let Some(len) = t[s..].find('"') else { break };
            let lit = &t[s..s + len];
            i = s + len + 1;
            let looks =
                !lit.is_empty() && lit.contains('-') && lit.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
            if looks && (defined.contains(lit) || ["tr!(\"", "i18n::get(\"", "title: \"", "desc: \""].iter().any(|p| t[..s].ends_with(p))) {
                keys.insert(lit.to_string());
            }
        }
    }
    keys
}

#[test]
fn all_keys_defined() {
    let defined: BTreeSet<String> = npc_connect::i18n::default_keys().into_iter().collect();
    let used = used_keys();
    let missing: Vec<_> = used.difference(&defined).collect();
    assert!(missing.is_empty(), "keys missing in src/i18n/ko.ftl: {missing:?}");
    let unused: Vec<_> = defined.iter().filter(|k| !used.contains(*k) && *k != "lang-name").collect();
    assert!(unused.is_empty(), "unused keys in src/i18n/ko.ftl: {unused:?}");
}

#[test]
fn every_line_is_key_comment_or_blank() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/i18n/ko.ftl")).unwrap();
    for (i, l) in text.lines().enumerate() {
        let ok = l.trim().is_empty()
            || l.starts_with('#')
            || l.split_once(" = ")
                .is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'));
        assert!(ok, "ko.ftl line {}: not `key = value` (use \\n for line breaks): {l}", i + 1);
    }
}
