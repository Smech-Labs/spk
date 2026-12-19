//! Repository configuration: standard `.repo` files (the format dnf, yum and zypper read), by default every
//! `*.repo` in `/etc/yum.repos.d/` (override the directory with `SPK_REPO_DIR`).
//!
//! Any repository described in a `.repo` file works, SmechOS's own or a vendor's. The SmechOS repositories are
//! `rolling` and `rolling-testing`; the channel is simply which of the two is enabled (`spk channel` flips
//! `enabled=` in the file that defines them). When no `.repo` file exists the two built-in definitions are used,
//! and the first change writes them out as `smechos.repo`.
//!
//! Supported keys: `name`, `baseurl` (the first URL), `enabled`, `priority` (lower wins, default 99), `gpgkey`
//! (first entry; `file://` is accepted), `gpgcheck` (default on), `repo_gpgcheck` (default off, as in dnf).
//! `metalink` and `mirrorlist` are not supported: a repository that has only those is refused with a message.

use std::path::{Path, PathBuf};

pub const CHANNELS: [&str; 2] = ["rolling", "rolling-testing"];
pub const DEFAULT_KEY: &str = "/etc/pki/rpm-gpg/RPM-GPG-KEY-smechos";
const DEFAULT_BASE: &str = "https://rpm.smechlabs.org";
const BUILTIN_FILE: &str = "smechos.repo";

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
    /// Check every package signature (rpm refuses unsigned or wrongly signed packages).
    pub gpgcheck: bool,
    /// Check the signature of the repository metadata (`repomd.xml.asc`).
    pub repo_gpgcheck: bool,
    /// The `.repo` file that defines it.
    pub file: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// `rolling`, `rolling-testing`, or `custom` when neither (or both) of them is enabled.
    pub channel: String,
    pub repos: Vec<Repo>,
}

pub fn repo_dir() -> PathBuf {
    match std::env::var("SPK_REPO_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from("/etc/yum.repos.d"),
    }
}

/// The text of the file with the built-in definitions.
pub fn builtin_text() -> String {
    let mut t = String::from("# SmechOS repositories. Follow one channel: `spk channel rolling` or `spk channel rolling-testing`.\n");
    for (i, c) in CHANNELS.iter().enumerate() {
        t += &format!(
            "\n[{c}]\nname=SmechOS {c}\nbaseurl={DEFAULT_BASE}/{c}/$basearch\nenabled={}\ngpgcheck=1\nrepo_gpgcheck=1\ngpgkey=file://{DEFAULT_KEY}\n",
            if i == 0 { 1 } else { 0 }
        );
    }
    t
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
        let baseurl = match get("baseurl").and_then(first) {
            Some(b) => b,
            None if !enabled => String::new(),
            None if get("metalink").is_some() || get("mirrorlist").is_some() => {
                return Err(format!("repository '{id}' ({}) uses metalink or mirrorlist, which spk does not support yet; give it a baseurl", file.display()))
            }
            None => return Err(format!("repository '{id}' ({}) has no baseurl", file.display())),
        };
        out.push(Repo {
            name: id,
            baseurl,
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

fn channel_of(repos: &[Repo]) -> String {
    let on = |c: &str| repos.iter().any(|r| r.name == c && r.enabled);
    match (on("rolling"), on("rolling-testing")) {
        (true, false) => "rolling".to_string(),
        (false, true) => "rolling-testing".to_string(),
        _ => "custom".to_string(),
    }
}

/// Read every `*.repo` file of `dir` (in name order). With no files at all, the built-in definitions apply.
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
    if files.is_empty() {
        repos = parse_file(&builtin_text(), &dir.join(BUILTIN_FILE))?;
    }
    let channel = channel_of(&repos);
    Ok(Config { channel, repos })
}

pub fn load() -> Result<Config, String> {
    load_from(&repo_dir())
}

impl Config {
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

/// Enable or disable a repository by editing the file that defines it. If it only exists as a built-in
/// definition, the built-in file is written first.
pub fn set_enabled(cfg: &Config, name: &str, enabled: bool) -> Result<(), String> {
    let r = cfg.find(name).ok_or(format!("no repository named '{name}'"))?;
    let text = match std::fs::read_to_string(&r.file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && r.file.file_name().map_or(false, |n| n == BUILTIN_FILE) => {
            if let Some(d) = r.file.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
            }
            builtin_text()
        }
        Err(e) => return Err(format!("cannot read {}: {e}", r.file.display())),
    };
    std::fs::write(&r.file, set_enabled_in(&text, name, enabled)).map_err(|e| format!("cannot write {}: {e}", r.file.display()))
}

/// Follow a channel: enable its repository and disable the other one.
pub fn set_channel(cfg: &Config, channel: &str) -> Result<(), String> {
    for c in CHANNELS {
        cfg.find(c).ok_or(format!("the repository '{c}' is not defined in any .repo file"))?;
    }
    for c in CHANNELS {
        set_enabled(&load()?, c, c == channel)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: &str) -> Vec<Repo> {
        parse_file(t, Path::new("/x/a.repo")).unwrap()
    }

    #[test]
    fn builtin_has_two_repositories_and_follows_rolling() {
        let r = p(&builtin_text());
        let names: Vec<&str> = r.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["rolling", "rolling-testing"]);
        assert!(r.iter().all(|r| r.gpgcheck && r.repo_gpgcheck));
        assert_eq!(channel_of(&r), "rolling");
        assert_eq!(r[0].gpgkey.as_deref(), Some(DEFAULT_KEY));
    }

    #[test]
    fn parses_a_vendor_repo_file() {
        let r = p("[google-chrome]\nname=google-chrome\nbaseurl=https://dl.google.com/linux/chrome/rpm/stable/x86_64\nenabled=1\ngpgcheck=1\ngpgkey=https://dl.google.com/linux/linux_signing_key.pub\n");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "google-chrome");
        assert!(r[0].enabled && r[0].gpgcheck && !r[0].repo_gpgcheck);
        assert_eq!(r[0].priority, 99);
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
    fn metalink_only_is_refused_unless_disabled() {
        assert!(parse_file("[a]\nmetalink=https://x/m\n", Path::new("a.repo")).unwrap_err().contains("metalink"));
        assert!(parse_file("[a]\nmetalink=https://x/m\nenabled=0\n", Path::new("a.repo")).is_ok());
    }

    #[test]
    fn channel_follows_the_enabled_repository() {
        let t = set_enabled_in(&set_enabled_in(&builtin_text(), "rolling", false), "rolling-testing", true);
        assert_eq!(channel_of(&p(&t)), "rolling-testing");
        let both = set_enabled_in(&builtin_text(), "rolling-testing", true);
        assert_eq!(channel_of(&p(&both)), "custom");
    }

    #[test]
    fn set_enabled_edits_only_that_section_and_adds_a_missing_key() {
        let t = "[a]\nbaseurl=http://a/\n\n[b]\nbaseurl=http://b/\nenabled=1\n";
        let o = set_enabled_in(t, "a", false);
        assert!(o.contains("[a]\nbaseurl=http://a/\nenabled=0\n"));
        assert!(o.contains("[b]\nbaseurl=http://b/\nenabled=1\n"));
    }

    #[test]
    fn missing_directory_gives_the_builtin_repositories() {
        let c = load_from(Path::new("/nonexistent/spk-test")).unwrap();
        assert_eq!(c.repos.len(), 2);
        assert_eq!(c.channel, "rolling");
    }
}
