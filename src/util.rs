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
    #[test]
    fn epoch_defaults_to_zero() {
        assert_eq!(super::epoch("1.0-1"), 0);
        assert_eq!(super::epoch("2:1.0-1"), 2);
        assert_eq!(super::epoch("x:1.0-1"), 0);
    }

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

/// RPM's version comparison (`rpmvercmp`) for one version or release string.
pub fn rpmvercmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    if a == b {
        return Equal;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    let alnum = |c: u8| c.is_ascii_alphanumeric();
    loop {
        while i < a.len() && !alnum(a[i]) && a[i] != b'~' && a[i] != b'^' {
            i += 1;
        }
        while j < b.len() && !alnum(b[j]) && b[j] != b'~' && b[j] != b'^' {
            j += 1;
        }
        // tilde sorts before everything, even the end of the string
        match (a.get(i) == Some(&b'~'), b.get(j) == Some(&b'~')) {
            (true, true) => {
                i += 1;
                j += 1;
                continue;
            }
            (true, false) => return Less,
            (false, true) => return Greater,
            _ => {}
        }
        // caret sorts after the end of the string but before anything else
        match (a.get(i) == Some(&b'^'), b.get(j) == Some(&b'^')) {
            (true, true) => {
                i += 1;
                j += 1;
                continue;
            }
            (true, false) => return if j >= b.len() { Greater } else { Less },
            (false, true) => return if i >= a.len() { Less } else { Greater },
            _ => {}
        }
        if i >= a.len() || j >= b.len() {
            break;
        }
        let digits = a[i].is_ascii_digit();
        let (si, sj) = (i, j);
        if digits {
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
        } else {
            while i < a.len() && a[i].is_ascii_alphabetic() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_alphabetic() {
                j += 1;
            }
        }
        let (mut x, mut y) = (&a[si..i], &b[sj..j]);
        if y.is_empty() {
            return if digits { Greater } else { Less };
        }
        if digits {
            x = &x[x.iter().position(|c| *c != b'0').unwrap_or(x.len())..];
            y = &y[y.iter().position(|c| *c != b'0').unwrap_or(y.len())..];
            if x.len() != y.len() {
                return x.len().cmp(&y.len());
            }
        }
        match x.cmp(y) {
            Equal => {}
            o => return o,
        }
    }
    match (i >= a.len(), j >= b.len()) {
        (true, true) => Equal,
        (true, false) => Less,
        (false, true) => Greater,
        _ => Equal,
    }
}

/// Compare two `[epoch:]version-release` strings the way rpm does.
/// The epoch of an `[epoch:]version-release` string (0 when there is none).
pub fn epoch(rpmevr: &str) -> u64 {
    match rpmevr.split_once(':') {
        Some((e, _)) => e.trim().parse().unwrap_or(0),
        None => 0,
    }
}

pub fn rpmevr_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |s: &str| -> (u64, String, String) {
        let (epoch, rest) = s.split_once(':').map_or((0, s), |(e, r)| (e.parse().unwrap_or(0), r));
        let (v, r) = rest.rsplit_once('-').map_or((rest.to_string(), String::new()), |(v, r)| (v.to_string(), r.to_string()));
        (epoch, v, r)
    };
    let (ea, va, ra) = split(a);
    let (eb, vb, rb) = split(b);
    ea.cmp(&eb).then_with(|| rpmvercmp(&va, &vb)).then_with(|| rpmvercmp(&ra, &rb))
}

#[cfg(test)]
mod vercmp_tests {
    use super::*;
    use std::cmp::Ordering::*;

    #[test]
    fn rpm_version_ordering() {
        assert_eq!(rpmvercmp("1.0", "1.0"), Equal);
        assert_eq!(rpmvercmp("1.0", "1.1"), Less);
        assert_eq!(rpmvercmp("1.10", "1.9"), Greater);
        assert_eq!(rpmvercmp("1.0a", "1.0"), Greater);
        assert_eq!(rpmvercmp("1.0~rc1", "1.0"), Less);
        assert_eq!(rpmvercmp("1.0^git1", "1.0"), Greater);
        assert_eq!(rpmvercmp("1.0", "1.0.1"), Less);
        assert_eq!(rpmvercmp("010", "10"), Equal);
        assert_eq!(rpmvercmp("5a", "5.1"), Less);
    }

    #[test]
    fn rpmevr_ordering_uses_epoch_then_version_then_release() {
        assert_eq!(rpmevr_cmp("1:1.0-1", "2.0-1"), Greater);
        assert_eq!(rpmevr_cmp("1.0-1.smech1", "1.0-1.fc46"), Greater);
        assert_eq!(rpmevr_cmp("1.0-2", "1.0-10"), Less);
        assert_eq!(rpmevr_cmp("2.0-1", "2.0-1"), Equal);
    }
}
