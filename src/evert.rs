//! The `evert` marker of a repository: repomd.xml data type `evert`, a small text file that says an Evert
//! (Emergency Revert) is in effect and lists the withdrawn builds. Format, one item per line:
//!
//! ```text
//! evert: 20261219            the known-good snapshot to go back to (optional)
//! reason: text for the user  (optional)
//! ban: name-[epoch:]version-release.arch
//! ```
//!
//! Lines starting with `#` and blank lines are ignored. A banned build is hidden from the solver even when a
//! mirror, a cache or another repository still carries it (libsolv BLACKLIST), so it cannot come back.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Evert {
    pub target: Option<String>,
    pub reason: Option<String>,
    pub banned: Vec<String>,
}

pub fn parse(text: &str) -> Evert {
    let mut e = Evert::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "evert" => e.target = Some(value.to_string()),
            "reason" => e.reason = Some(value.to_string()),
            "ban" => e.banned.push(normalize(value)),
            _ => {}
        }
    }
    e
}

/// Read a marker file, decompressing it when the name says gz, zst or xz (repository metadata is usually compressed).
pub fn read(path: &str) -> Result<String, String> {
    let tool = match path.rsplit('.').next() {
        Some("gz") => Some("gzip"),
        Some("zst") => Some("zstd"),
        Some("xz") => Some("xz"),
        _ => None,
    };
    match tool {
        None => std::fs::read_to_string(path).map_err(|e| format!("cannot read the Evert marker {path}: {e}")),
        Some(t) => {
            let out = std::process::Command::new(t).arg("-dc").arg(path).output().map_err(|e| format!("cannot run {t} to read the Evert marker: {e}"))?;
            if !out.status.success() {
                return Err(format!("cannot decompress the Evert marker {path}"));
            }
            String::from_utf8(out.stdout).map_err(|_| format!("the Evert marker {path} is not text"))
        }
    }
}

/// `name-0:1.0-1.x86_64` and `name-1.0-1.x86_64` are the same build: drop an epoch of 0.
fn normalize(nevra: &str) -> String {
    nevra.replacen("-0:", "-", 1)
}

/// Is the build `name`, `rpmevr` (as libsolv prints it: `[epoch:]version-release`), `arch` banned?
pub fn is_banned(banned: &[String], name: &str, rpmevr: &str, arch: &str) -> bool {
    if banned.is_empty() {
        return false;
    }
    let nevra = normalize(&format!("{name}-{rpmevr}.{arch}"));
    banned.iter().any(|b| *b == nevra)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_marker() {
        let e = parse("# comment\nevert: 20261219\nreason: bad glibc\n\nban: glibc-2.43-1.smech1.x86_64\nban: foo-1:2.0-3.smech1.noarch\nnonsense\n");
        assert_eq!(e.target.as_deref(), Some("20261219"));
        assert_eq!(e.reason.as_deref(), Some("bad glibc"));
        assert_eq!(e.banned, vec!["glibc-2.43-1.smech1.x86_64", "foo-1:2.0-3.smech1.noarch"]);
    }

    #[test]
    fn a_missing_marker_is_an_error() {
        assert!(read("/nonexistent/evert.txt").is_err());
    }

    #[test]
    fn an_empty_or_unknown_file_bans_nothing() {
        assert_eq!(parse(""), Evert::default());
        assert_eq!(parse("whatever: x\n"), Evert::default());
    }

    #[test]
    fn banned_builds_match_with_or_without_a_zero_epoch() {
        let e = parse("ban: foo-0:1.0-1.smech1.noarch\nban: bar-1:1.0-1.smech1.noarch\n");
        assert!(is_banned(&e.banned, "foo", "1.0-1.smech1", "noarch"));
        assert!(is_banned(&e.banned, "foo", "0:1.0-1.smech1", "noarch"));
        assert!(is_banned(&e.banned, "bar", "1:1.0-1.smech1", "noarch"));
        assert!(!is_banned(&e.banned, "bar", "1.0-1.smech1", "noarch"));
        assert!(!is_banned(&e.banned, "foo", "1.0-2.smech1", "noarch"));
    }
}
