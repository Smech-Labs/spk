//! Repository configuration (`/etc/spk-repo-conf.yaml`, override with `SPK_REPO_CONF`).
//!
//! A system follows one channel: `rolling` (the default) or `rolling-testing`. Each channel is published as
//! two separate repositories, a free one and a `-nonfree` one, so four repositories exist by default. Only the
//! repositories of the followed channel are active.

use crate::util;
use yaml_rust2::{Yaml, YamlLoader};

pub const CHANNELS: [&str; 2] = ["rolling", "rolling-testing"];
pub const DEFAULT_KEY: &str = "/etc/pki/rpm-gpg/RPM-GPG-KEY-smechos";
const DEFAULT_BASE: &str = "https://rpm.smechlabs.org";

#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    pub name: String,
    /// Base URL of the repository; `$basearch` is replaced by the CPU architecture.
    pub baseurl: String,
    pub enabled: bool,
    /// Lower number wins when several repositories offer the same package (default 50).
    pub priority: i32,
    pub channel: String,
    pub nonfree: bool,
    pub gpgkey: Option<String>,
    /// Check every package signature (rpm refuses unsigned or wrongly signed packages).
    pub gpgcheck: bool,
    /// Check the signature of the repository metadata (`repomd.xml.asc`).
    pub repo_gpgcheck: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub channel: String,
    pub repos: Vec<Repo>,
}

fn builtin(name: &str, channel: &str, nonfree: bool) -> Repo {
    Repo {
        name: name.to_string(),
        baseurl: format!("{DEFAULT_BASE}/{name}/$basearch"),
        enabled: true,
        priority: 50,
        channel: channel.to_string(),
        nonfree,
        gpgkey: Some(DEFAULT_KEY.to_string()),
        gpgcheck: true,
        repo_gpgcheck: true,
    }
}

/// The repositories every system starts with: both channels, each in a free and a nonfree repository.
pub fn default_config() -> Config {
    Config {
        channel: "rolling".to_string(),
        repos: vec![
            builtin("rolling", "rolling", false),
            builtin("rolling-nonfree", "rolling", true),
            builtin("rolling-testing", "rolling-testing", false),
            builtin("rolling-testing-nonfree", "rolling-testing", true),
        ],
    }
}

impl Config {
    /// Repositories that are enabled and belong to the followed channel.
    pub fn active(&self) -> Vec<&Repo> {
        self.repos.iter().filter(|r| r.enabled && r.channel == self.channel).collect()
    }

    pub fn find(&self, name: &str) -> Option<&Repo> {
        self.repos.iter().find(|r| r.name == name)
    }
}

fn s(y: &Yaml, key: &str) -> Option<String> {
    y[key].as_str().map(|v| v.to_string())
}

fn b(y: &Yaml, key: &str, default: bool) -> bool {
    y[key].as_bool().unwrap_or(default)
}

/// Parse the configuration text. An empty or missing document gives the defaults.
pub fn parse(text: &str) -> Result<Config, String> {
    let docs = YamlLoader::load_from_str(text).map_err(|e| format!("bad repository configuration: {e}"))?;
    let doc = match docs.first() {
        Some(d) if !d["repos"].is_badvalue() || !d["channel"].is_badvalue() => d,
        _ => return Ok(default_config()),
    };
    let channel = s(doc, "channel").unwrap_or_else(|| "rolling".to_string());
    if !CHANNELS.contains(&channel.as_str()) {
        return Err(format!("unknown channel '{channel}' (use one of: {})", CHANNELS.join(", ")));
    }
    let mut repos = Vec::new();
    match doc["repos"].as_vec() {
        None => return Ok(Config { channel, repos: default_config().repos }),
        Some(list) => {
            for r in list {
                let name = s(r, "name").ok_or("a repository entry has no name")?;
                let baseurl = s(r, "baseurl").or_else(|| s(r, "url")).ok_or(format!("repository '{name}' has no baseurl"))?;
                let default_channel = if name.contains("testing") { "rolling-testing" } else { "rolling" };
                repos.push(Repo {
                    nonfree: b(r, "nonfree", name.ends_with("nonfree")),
                    channel: s(r, "channel").unwrap_or_else(|| default_channel.to_string()),
                    enabled: b(r, "enabled", true),
                    priority: r["priority"].as_i64().unwrap_or(50) as i32,
                    gpgkey: s(r, "gpgkey").or_else(|| s(r, "key")),
                    gpgcheck: b(r, "gpgcheck", true),
                    repo_gpgcheck: b(r, "repo_gpgcheck", true),
                    name,
                    baseurl,
                });
            }
        }
    }
    Ok(Config { channel, repos })
}

pub fn to_yaml(cfg: &Config) -> String {
    let mut out = String::from("# spk repositories. The system follows one channel; only its repositories are active.\n");
    out += &format!("channel: {}\nrepos:\n", cfg.channel);
    for r in &cfg.repos {
        out += &format!("  - name: {}\n    baseurl: \"{}\"\n    channel: {}\n    nonfree: {}\n    enabled: {}\n    priority: {}\n", r.name, r.baseurl, r.channel, r.nonfree, r.enabled, r.priority);
        if let Some(k) = &r.gpgkey {
            out += &format!("    gpgkey: \"{k}\"\n");
        }
        out += &format!("    gpgcheck: {}\n    repo_gpgcheck: {}\n", r.gpgcheck, r.repo_gpgcheck);
    }
    out
}

pub fn load() -> Result<Config, String> {
    let path = util::conf_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(default_config()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

pub fn save(cfg: &Config) -> Result<(), String> {
    let path = util::conf_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, to_yaml(cfg)).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_four_repositories_in_two_channels() {
        let c = default_config();
        assert_eq!(c.channel, "rolling");
        let names: Vec<&str> = c.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["rolling", "rolling-nonfree", "rolling-testing", "rolling-testing-nonfree"]);
        assert_eq!(c.repos.iter().filter(|r| r.nonfree).count(), 2);
        assert!(c.repos.iter().all(|r| r.gpgcheck && r.repo_gpgcheck));
    }

    #[test]
    fn only_the_followed_channel_is_active() {
        let mut c = default_config();
        let a: Vec<&str> = c.active().iter().map(|r| r.name.as_str()).collect();
        assert_eq!(a, ["rolling", "rolling-nonfree"]);
        c.channel = "rolling-testing".to_string();
        let a: Vec<&str> = c.active().iter().map(|r| r.name.as_str()).collect();
        assert_eq!(a, ["rolling-testing", "rolling-testing-nonfree"]);
    }

    #[test]
    fn round_trips_through_yaml() {
        let c = default_config();
        assert_eq!(parse(&to_yaml(&c)).unwrap(), c);
    }

    #[test]
    fn empty_document_gives_defaults() {
        assert_eq!(parse("").unwrap(), default_config());
        assert_eq!(parse("# nothing\n").unwrap(), default_config());
    }

    #[test]
    fn parses_a_custom_repository() {
        let c = parse("repos:\n  - name: mine\n    baseurl: file:///srv/repo\n    gpgcheck: false\n    repo_gpgcheck: false\n    priority: 10\n").unwrap();
        assert_eq!(c.repos.len(), 1);
        let r = &c.repos[0];
        assert_eq!((r.name.as_str(), r.priority, r.gpgcheck, r.repo_gpgcheck, r.channel.as_str(), r.nonfree), ("mine", 10, false, false, "rolling", false));
    }

    #[test]
    fn unknown_channel_is_refused() {
        assert!(parse("channel: stable\nrepos: []\n").is_err());
    }

    #[test]
    fn repository_without_a_url_is_refused() {
        assert!(parse("repos:\n  - name: broken\n").is_err());
    }
}
