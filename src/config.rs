//! Repository configuration: standard `.repo` files (the format dnf, yum and zypper read), by default every
//! `*.repo` in `/etc/yum.repos.d/` (override the directory with `SPK_REPO_DIR`).
//!
//! spk has no built-in repositories and no notion of channels or of any particular distribution: whatever the
//! `.repo` files describe is what it uses, so any repository layout works. Which repositories are used is
//! decided by `enabled=` (edited by `spk repo enable|disable`) and, for one run, by `--enablerepo` and
//! `--disablerepo`.
//!
//! Supported keys: `name`, `baseurl` (the first URL), `enabled`, `priority` (lower wins, default 99), `gpgkey`
//! (first entry; `file://` is accepted), `gpgcheck` (default on), `repo_gpgcheck` (default off, as in dnf).
//! `metalink` and `mirrorlist` are followed when there is no `baseurl`.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    /// The section id (`[rolling]`); also the name of its cache directory.
    pub name: String,
    /// Base URL of the repository; `$basearch` and `$releasever` are replaced.
    pub baseurl: String,
    pub enabled: bool,
    /// Lower number wins when several repositories offer the same package (default 99, as in dnf).
    pub priority: i32,
    pub gpgkey: Option<String>,
    pub metalink: Option<String>,
    pub mirrorlist: Option<String>,
    /// Further `baseurl` entries, tried when the first one fails.
    pub more_baseurls: Vec<String>,
    /// Check every package signature (rpm refuses unsigned or wrongly signed packages).
    pub gpgcheck: bool,
    /// Check the signature of the repository metadata (`repomd.xml.asc`).
    pub repo_gpgcheck: bool,
    /// The `.repo` file that defines it.
    pub file: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub repos: Vec<Repo>,
}

pub fn repo_dir() -> PathBuf {
    match std::env::var("SPK_REPO_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from("/etc/yum.repos.d"),
    }
}

fn truthy(v: &str) -> bool {
    matches!(v.trim(), "1" | "true" | "yes" | "on")
}

/// Parse one `.repo` file. Sections without a usable baseurl are an error unless they are disabled.
pub fn parse_file(text: &str, file: &Path) -> Result<Vec<Repo>, String> {
    let mut out: Vec<Repo> = Vec::new();
    let mut cur: Option<(String, Vec<(String, String)>)> = None;
    let mut sections = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(s) = cur.take() {
                sections.push(s);
            }
            cur = Some((line[1..line.len() - 1].trim().to_string(), Vec::new()));
        } else if let (Some((_, kv)), Some((k, v))) = (cur.as_mut(), line.split_once('=')) {
            kv.push((k.trim().to_lowercase(), v.trim().to_string()));
        }
    }
    if let Some(s) = cur.take() {
        sections.push(s);
    }
    for (id, kv) in sections {
        let get = |k: &str| kv.iter().rev().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        let enabled = get("enabled").map_or(true, |v| truthy(&v));
        let first = |v: String| v.split(|c: char| c.is_whitespace() || c == ',').find(|x| !x.is_empty()).map(|x| x.to_string());
        let mut bases: Vec<String> = get("baseurl").unwrap_or_default().split(|c: char| c.is_whitespace() || c == ',').filter(|x| !x.is_empty()).map(str::to_string).collect();
        let baseurl = if bases.is_empty() { String::new() } else { bases.remove(0) };
        let (metalink, mirrorlist) = (get("metalink").and_then(first), get("mirrorlist").and_then(first));
        if enabled && baseurl.is_empty() && metalink.is_none() && mirrorlist.is_none() {
            return Err(format!("repository '{id}' ({}) has no baseurl, metalink or mirrorlist", file.display()));
        }
        out.push(Repo {
            name: id,
            baseurl,
            metalink,
            mirrorlist,
            more_baseurls: bases,
            enabled,
            priority: get("priority").and_then(|v| v.trim().parse().ok()).unwrap_or(99),
            gpgkey: get("gpgkey").and_then(first).map(|k| k.strip_prefix("file://").map(|p| p.to_string()).unwrap_or(k)),
            gpgcheck: get("gpgcheck").map_or(true, |v| truthy(&v)),
            repo_gpgcheck: get("repo_gpgcheck").map_or(false, |v| truthy(&v)),
            file: file.to_path_buf(),
        });
    }
    Ok(out)
}

/// Read every `*.repo` file of `dir` (in name order).
pub fn load_from(dir: &Path) -> Result<Config, String> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().map_or(false, |x| x == "repo")).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    };
    files.sort();
    let mut repos = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).map_err(|e| format!("cannot read {}: {e}", f.display()))?;
        repos.extend(parse_file(&text, f)?);
    }
    Ok(Config { repos })
}

/// The repositories, with the variables of the target root filled in.
pub fn load(root: &str) -> Result<Config, String> {
    let mut cfg = load_from(&repo_dir())?;
    cfg.expand(root);
    Ok(cfg)
}

impl Config {
    fn expand(&mut self, root: &str) {
        let needed = self.repos.iter().any(|r| [Some(&r.baseurl), r.metalink.as_ref(), r.mirrorlist.as_ref(), r.gpgkey.as_ref()].into_iter().flatten().chain(&r.more_baseurls).any(|u| u.contains('$')));
        if !needed {
            return;
        }
        let vars = crate::vars::load(root);
        for r in &mut self.repos {
            let fill = |s: &mut String| *s = crate::vars::expand(s, &vars);
            fill(&mut r.baseurl);
            r.more_baseurls.iter_mut().for_each(fill);
            [&mut r.metalink, &mut r.mirrorlist, &mut r.gpgkey].into_iter().flatten().for_each(fill);
        }
    }

    /// Enable or disable repositories for this run only. `*` matches every repository; names may be
    /// comma-separated. Disabling is applied first, then enabling (so `--disablerepo=* --enablerepo=x` works).
    pub fn override_enabled(&mut self, disable: &[String], enable: &[String]) -> Result<(), String> {
        for (list, on) in [(disable, false), (enable, true)] {
            for pat in list.iter().flat_map(|p| p.split(',')).filter(|p| !p.is_empty()) {
                let mut hit = false;
                for r in self.repos.iter_mut().filter(|r| pat == "*" || r.name == pat) {
                    r.enabled = on;
                    hit = true;
                }
                if !hit && pat != "*" {
                    return Err(format!("no repository named '{pat}'"));
                }
            }
        }
        Ok(())
    }

    /// Repositories that are enabled.
    pub fn active(&self) -> Vec<&Repo> {
        self.repos.iter().filter(|r| r.enabled).collect()
    }

    pub fn find(&self, name: &str) -> Option<&Repo> {
        self.repos.iter().find(|r| r.name == name)
    }
}

/// Set `enabled=` of one section in the text of a `.repo` file (the rest of the file is left as it is).
pub fn set_enabled_in(text: &str, id: &str, enabled: bool) -> String {
    let want = format!("enabled={}", if enabled { 1 } else { 0 });
    let mut out: Vec<String> = Vec::new();
    let mut in_sec = false;
    let mut done = false;
    let mut last_in_sec = None;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            if in_sec && !done {
                out.insert(last_in_sec.map_or(out.len(), |i: usize| i + 1), want.clone());
                done = true;
            }
            in_sec = t[1..t.len() - 1].trim() == id;
            out.push(line.to_string());
            if in_sec {
                last_in_sec = Some(out.len() - 1);
            }
            continue;
        }
        if in_sec && !done && t.split_once('=').map_or(false, |(k, _)| k.trim().eq_ignore_ascii_case("enabled")) {
            out.push(want.clone());
            done = true;
            continue;
        }
        out.push(line.to_string());
        if in_sec && !t.is_empty() {
            last_in_sec = Some(out.len() - 1);
        }
    }
    if in_sec && !done {
        out.insert(last_in_sec.map_or(out.len(), |i| i + 1), want);
    }
    out.join("\n") + "\n"
}

/// Enable or disable a repository by editing the file that defines it.
pub fn set_enabled(cfg: &Config, name: &str, enabled: bool) -> Result<(), String> {
    let r = cfg.find(name).ok_or(format!("no repository named '{name}'"))?;
    let text = std::fs::read_to_string(&r.file).map_err(|e| format!("cannot read {}: {e}", r.file.display()))?;
    std::fs::write(&r.file, set_enabled_in(&text, name, enabled)).map_err(|e| format!("cannot write {}: {e}", r.file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[main]\nname=Main\nbaseurl=https://example.org/main/$basearch\nenabled=1\ngpgcheck=1\nrepo_gpgcheck=1\ngpgkey=file:///etc/pki/key\n\n[extra]\nname=Extra\nbaseurl=https://example.org/extra\nenabled=0\n";

    fn p(t: &str) -> Vec<Repo> {
        parse_file(t, Path::new("/x/a.repo")).unwrap()
    }

    #[test]
    fn parses_any_repo_file() {
        let r = p(SAMPLE);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "main");
        assert!(r[0].enabled && r[0].gpgcheck && r[0].repo_gpgcheck);
        assert_eq!(r[0].gpgkey.as_deref(), Some("/etc/pki/key"));
        assert!(!r[1].enabled);
        assert_eq!(r[1].priority, 99);
    }

    #[test]
    fn parses_a_vendor_repo_file() {
        let r = p("[google-chrome]\nname=google-chrome\nbaseurl=https://dl.google.com/linux/chrome/rpm/stable/x86_64\nenabled=1\ngpgcheck=1\ngpgkey=https://dl.google.com/linux/linux_signing_key.pub\n");
        assert_eq!(r.len(), 1);
        assert!(r[0].enabled && r[0].gpgcheck && !r[0].repo_gpgcheck);
        assert_eq!(r[0].gpgkey.as_deref(), Some("https://dl.google.com/linux/linux_signing_key.pub"));
    }

    #[test]
    fn first_baseurl_wins_and_comments_are_skipped() {
        let r = p("# c\n[a]\nbaseurl=http://one/x http://two/x\n; c2\n[b]\nbaseurl = http://b/\nenabled = 0\npriority=10\n");
        assert_eq!(r[0].baseurl, "http://one/x");
        assert!(!r[1].enabled);
        assert_eq!(r[1].priority, 10);
    }

    #[test]
    fn metalink_or_mirrorlist_is_enough() {
        let r = parse_file("[a]\nmetalink=https://x/m\n[b]\nmirrorlist=https://x/l\n", Path::new("a.repo")).unwrap();
        assert_eq!(r[0].metalink.as_deref(), Some("https://x/m"));
        assert_eq!(r[1].mirrorlist.as_deref(), Some("https://x/l"));
        assert!(parse_file("[a]\nname=x\n", Path::new("a.repo")).is_err());
    }

    #[test]
    fn set_enabled_edits_only_that_section_and_adds_a_missing_key() {
        let t = "[a]\nbaseurl=http://a/\n\n[b]\nbaseurl=http://b/\nenabled=1\n";
        let o = set_enabled_in(t, "a", false);
        assert!(o.contains("[a]\nbaseurl=http://a/\nenabled=0\n"));
        assert!(o.contains("[b]\nbaseurl=http://b/\nenabled=1\n"));
    }

    #[test]
    fn overrides_apply_for_one_run() {
        let mut c = Config { repos: p(SAMPLE) };
        c.override_enabled(&["*".to_string()], &["extra".to_string()]).unwrap();
        let on: Vec<&str> = c.active().iter().map(|r| r.name.as_str()).collect();
        assert_eq!(on, ["extra"]);
        assert!(c.override_enabled(&["nope".to_string()], &[]).is_err());
    }

    #[test]
    fn missing_directory_means_no_repositories() {
        let c = load_from(Path::new("/nonexistent/spk-test")).unwrap();
        assert!(c.repos.is_empty());
    }
}
