//! Minimal JSON output for `spk --json` (no crates). Queries print one JSON array; transactions print one JSON
//! object per line ("JSON lines") as events: plan, downloaded, applying, done, error.

use crate::rpmsolv::{Pkg, Step};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn on() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// A JSON string literal.
pub fn s(v: &str) -> String {
    let mut o = String::with_capacity(v.len() + 2);
    o.push('"');
    for c in v.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Print one event line and flush, so a reader sees it at once.
pub fn emit(line: &str) {
    use std::io::Write;
    println!("{line}");
    let _ = std::io::stdout().flush();
}

pub fn pkg(p: &Pkg) -> String {
    format!(
        "{{\"name\":{},\"arch\":{},\"rpmevr\":{},\"repo\":{},\"installed\":{},\"summary\":{},\"description\":{},\"url\":{},\"license\":{},\"download_size\":{},\"install_size\":{}}}",
        s(&p.name), s(&p.arch), s(&p.rpmevr), s(&p.repo), p.installed, s(&p.summary), s(&p.description), s(&p.url), s(&p.license), p.download_size, p.install_size
    )
}

pub fn step(st: &Step) -> String {
    format!(
        "{{\"action\":{},\"name\":{},\"rpmevr\":{},\"arch\":{},\"repo\":{},\"download_size\":{},\"install_size\":{}}}",
        s(st.action.word()), s(&st.name), s(&st.rpmevr), s(&st.arch), s(&st.repo), st.download_size, st.install_size
    )
}

pub fn array(items: &[String]) -> String {
    format!("[{}]", items.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_escaped() {
        assert_eq!(s("a\"b\\c\nd\te\u{1}"), "\"a\\\"b\\\\c\\nd\\te\\u0001\"");
        assert_eq!(s("Größe ✓"), "\"Größe ✓\"");
    }

    #[test]
    fn arrays_join_with_commas() {
        assert_eq!(array(&[]), "[]");
        assert_eq!(array(&["1".into(), "2".into()]), "[1,2]");
    }
}
