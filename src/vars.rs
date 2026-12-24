//! The variables of `.repo` files (`$releasever`, `$basearch`, ...), found the way DNF finds them.

use crate::util;
use std::process::Command;
use std::sync::OnceLock;

static RELEASEVER: OnceLock<String> = OnceLock::new();

/// `--releasever=X`.
pub fn set_releasever(v: &str) {
    let _ = RELEASEVER.set(v.to_string());
}

/// From `rpm -q --qf '%{VERSION}\t[%{PROVIDENAME}=%{PROVIDEVERSION}\t]\n' --whatprovides system-release`: the
/// version of the provide `system-release(releasever)` (RHEL: 9 while VERSION_ID is 9.4), else the package version.
fn from_provides(text: &str) -> Option<String> {
    let mut fields = text.lines().next()?.split('\t');
    let version = fields.next()?.trim().to_string();
    let provided = fields.find_map(|f| f.strip_prefix("system-release(releasever)=")).filter(|v| !v.is_empty());
    provided.map(str::to_string).or(Some(version)).filter(|v| !v.is_empty())
}

fn from_system(root: &str) -> Option<String> {
    let mut c = Command::new("rpm");
    c.args(["--root", root, "-q", "--qf", "%{VERSION}\t[%{PROVIDENAME}=%{PROVIDEVERSION}\t]\n", "--whatprovides", "system-release"]);
    if let Ok(out) = c.output() {
        if out.status.success() {
            if let Some(v) = from_provides(&String::from_utf8_lossy(&out.stdout)) {
                return Some(v);
            }
        }
    }
    let text = std::fs::read_to_string(util::under(root, "/etc/os-release")).ok()?;
    text.lines().find_map(|l| l.strip_prefix("VERSION_ID=")).map(|v| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
}

/// All variables of the target root: `etc/dnf/vars` and `etc/spk/vars` (one value per file), then the built-in ones.
pub fn load(root: &str) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    let set = |vars: &mut Vec<(String, String)>, k: &str, v: String| {
        vars.retain(|(n, _)| n != k);
        vars.push((k.to_string(), v));
    };
    for dir in ["/etc/dnf/vars", "/etc/spk/vars"] {
        let Ok(rd) = std::fs::read_dir(util::under(root, dir)) else { continue };
        for f in rd.flatten() {
            let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
            set(&mut vars, &f.file_name().to_string_lossy(), text.lines().next().unwrap_or("").trim().to_string());
        }
    }
    let releasever = RELEASEVER
        .get()
        .cloned()
        .or_else(|| vars.iter().find(|(n, _)| n == "releasever").map(|(_, v)| v.clone()))
        // an empty root that is being bootstrapped takes the release of the running system
        .or_else(|| from_system(root))
        .or_else(|| from_system("/"))
        .unwrap_or_else(|| "rolling".to_string());
    let (major, minor) = releasever.split_once('.').map_or((releasever.clone(), String::new()), |(a, b)| (a.to_string(), b.to_string()));
    set(&mut vars, "releasever", releasever);
    set(&mut vars, "releasever_major", major);
    set(&mut vars, "releasever_minor", minor);
    set(&mut vars, "basearch", util::arch());
    set(&mut vars, "arch", util::arch());
    // longest name first, so that $releasever_major is not read as $releasever
    vars.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
    vars
}

pub fn expand(text: &str, vars: &[(String, String)]) -> String {
    vars.iter().fold(text.to_string(), |t, (k, v)| t.replace(&format!("${{{k}}}"), v).replace(&format!("${k}"), v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasever_prefers_the_releasever_provide() {
        assert_eq!(from_provides("9.4\tsystem-release=9.4-1\tsystem-release(releasever)=9\t\n").as_deref(), Some("9"));
        assert_eq!(from_provides("46\tsystem-release=46-1\t\n").as_deref(), Some("46"));
        assert_eq!(from_provides(""), None);
    }

    #[test]
    fn longer_names_win_and_braces_work() {
        let v = vec![("releasever_major".to_string(), "9".to_string()), ("releasever".to_string(), "9.4".to_string())];
        assert_eq!(expand("a/$releasever_major/${releasever}/$other", &v), "a/9/9.4/$other");
    }
}
