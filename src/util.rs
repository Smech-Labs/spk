//! Small helpers shared by the spk modules: paths, environment overrides, running programs, hashing.

use std::path::{Path, PathBuf};
use std::process::Command;

extern "C" {
    fn geteuid() -> u32;
}

pub fn is_root() -> bool {
    unsafe { geteuid() == 0 }
}

/// CPU architecture as RPM names it (x86_64, aarch64, ...).
pub fn arch() -> String {
    std::env::consts::ARCH.to_string()
}

/// The target root. `SPK_ROOT` points spk at a mounted image or a test directory.
pub fn root() -> String {
    match std::env::var("SPK_ROOT") {
        Ok(r) if !r.is_empty() => r,
        _ => "/".to_string(),
    }
}

/// `path` (absolute, as seen inside the target) located under `root`.
pub fn under(root: &str, path: &str) -> PathBuf {
    if root == "/" {
        PathBuf::from(path)
    } else {
        Path::new(root).join(path.trim_start_matches('/'))
    }
}

pub fn cache_dir(root: &str) -> PathBuf {
    match std::env::var("SPK_CACHE_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => under(root, "/var/cache/spk"),
    }
}

/// The value of $releasever in repository URLs: VERSION_ID of the running system, or "rolling".
pub fn releasever() -> String {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("VERSION_ID="))
        .map(|v| v.trim().trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "rolling".to_string())
}

/// Run a program to completion and return its standard output; the error carries its standard error.
pub fn run(cmd: &mut Command, what: &str) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("{what}: cannot run: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        Err(format!("{what} failed ({}){}{}", out.status, if err.is_empty() { "" } else { ": " }, err))
    }
}

/// Hex digest of a file, computed with the coreutils tool for `algo` (sha256, sha512, sha1, md5).
pub fn hash_file(algo: &str, path: &Path) -> Result<String, String> {
    let tool = match algo.to_ascii_lowercase().as_str() {
        "sha256" => "sha256sum",
        "sha512" => "sha512sum",
        "sha384" => "sha384sum",
        "sha224" => "sha224sum",
        "sha1" | "sha" => "sha1sum",
        "md5" => "md5sum",
        other => return Err(format!("unsupported checksum type '{other}'")),
    };
    let out = run(Command::new(tool).arg(path), tool)?;
    out.split_whitespace().next().map(|h| h.to_ascii_lowercase()).ok_or_else(|| format!("{tool} printed nothing"))
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

pub fn file_name(path_or_url: &str) -> &str {
    path_or_url.rsplit('/').next().unwrap_or(path_or_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_joins_below_the_root() {
        assert_eq!(under("/", "/var/cache/spk"), PathBuf::from("/var/cache/spk"));
        assert_eq!(under("/mnt/img", "/var/cache/spk"), PathBuf::from("/mnt/img/var/cache/spk"));
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human(10), "10 B");
        assert_eq!(human(1536), "1.5 KiB");
        assert_eq!(human(5 * 1024 * 1024), "5.0 MiB");
    }

    #[test]
    fn file_name_of_a_url() {
        assert_eq!(file_name("https://x.invalid/a/b/c.rpm"), "c.rpm");
        assert_eq!(file_name("Packages/c.rpm"), "c.rpm");
    }
}
