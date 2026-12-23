//! Executing a solved transaction with the `rpm` command: one `rpm -U` for everything that is installed,
//! upgraded, downgraded or reinstalled, then one `rpm -e` for removals. `rpm` runs scriptlets, triggers and
//! file handling, and enforces the signature policy. `--root` is passed whenever `SPK_ROOT` is not `/`.

use crate::rpmsolv::{Action, Step};
use std::os::fd::AsFd;
use crate::util;
use std::path::PathBuf;
use std::process::Command;

fn rpm_with_root(program: &str, root: &str) -> Command {
    let mut c = Command::new(program);
    if root != "/" {
        c.arg("--root").arg(root);
    }
    c
}

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub name: String,
    pub rpmevr: String,
    pub arch: String,
    pub summary: String,
}

impl Installed {
    pub fn nevra(&self) -> String {
        format!("{}-{}.{}", self.name, self.rpmevr, self.arch)
    }
}

/// Parse `rpm -qa` output in the format used by `installed()`.
pub fn parse_installed(text: &str) -> Vec<Installed> {
    let mut out: Vec<Installed> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(5, '\t').collect();
            if f.len() < 5 || f[0] == "gpg-pubkey" {
                return None;
            }
            let epoch = f[1];
            let ver_rel = format!("{}-{}", f[2], f[3]);
            let rpmevr = if epoch == "0" || epoch.is_empty() || epoch == "(none)" { ver_rel } else { format!("{epoch}:{ver_rel}") };
            Some(Installed { name: f[0].to_string(), rpmevr, arch: f[4].split('\t').next().unwrap_or("").to_string(), summary: String::new() })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// What the RPM database of the target root holds. A root without a database holds nothing.
pub fn installed(root: &str) -> Result<Vec<Installed>, String> {
    let mut c = rpm_with_root("rpm", root);
    c.args(["-qa", "--qf", "%{NAME}\t%{EPOCHNUM}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\n"]);
    let out = c.output().map_err(|e| format!("cannot run rpm: {e}"))?;
    Ok(parse_installed(&String::from_utf8_lossy(&out.stdout)))
}

pub fn import_key(root: &str, keyfile: &str) -> Result<(), String> {
    let mut c = rpm_with_root("rpmkeys", root);
    c.arg("--import").arg(keyfile);
    util::run(&mut c, &format!("importing the key {keyfile}")).map(|_| ())
}

fn nevra_for_erase(s: &Step) -> String {
    let rpmevr = s.rpmevr.split_once(':').map_or(s.rpmevr.as_str(), |(_, v)| v);
    format!("{}-{}.{}", s.name, rpmevr, s.arch)
}

/// Apply the transaction. `files[i]` is the downloaded package for `steps[i]` (None for erases).
/// With `gpgcheck`, rpm itself refuses packages whose digests or signatures are missing or invalid.
pub fn apply(root: &str, steps: &[Step], files: &[Option<PathBuf>], gpgcheck: bool, keys: &[String]) -> Result<(), String> {
    for k in keys {
        import_key(root, k)?;
    }
    let installs: Vec<(&Step, &PathBuf)> = steps.iter().zip(files).filter_map(|(s, f)| f.as_ref().filter(|_| s.action != Action::Erase).map(|f| (s, f))).collect();
    // Two rpm runs: `-U` replaces older versions, `-i` adds install-only packages next to them.
    let (keep, replace): (Vec<_>, Vec<_>) = installs.iter().copied().partition(|(s, _)| s.installonly);
    let command = |mode: &str, set: &[(&Step, &PathBuf)]| {
        let mut c = rpm_with_root("rpm", root);
        c.arg(mode).arg("-v");
        c.arg("--define").arg(format!("_pkgverify_level {}", if gpgcheck { "all" } else { "digest" }));
        // an older kernel may be added next to a newer one
        if mode == "-i" || set.iter().any(|(s, _)| s.action == Action::Downgrade) {
            c.arg("--oldpackage");
        }
        if set.iter().any(|(s, _)| s.action == Action::Reinstall) {
            c.arg("--replacepkgs");
        }
        for (_, f) in set {
            c.arg(f);
        }
        c
    };
    let mut runs = vec![("-U", replace), ("-i", keep)];
    runs.retain(|(_, set)| !set.is_empty());
    // If the replacements need one of the new install-only packages, those go first.
    if runs.len() == 2 {
        let mut test = command("-U", &runs[0].1);
        test.arg("--test");
        if !test.output().map_or(false, |o| o.status.success()) {
            runs.reverse();
        }
    }
    for (mode, set) in &runs {
        let mut c = command(mode, set);
        if crate::json::on() {
            // rpm's own output must not mix with the JSON events on stdout
            if let Ok(fd) = std::io::stderr().as_fd().try_clone_to_owned() {
                c.stdout(std::process::Stdio::from(fd));
            }
        }
        let st = c.status().map_err(|e| format!("cannot run rpm: {e}"))?;
        if !st.success() {
            return Err(format!("rpm could not complete the installation ({st}); nothing after this point was done"));
        }
    }
    let erases: Vec<String> = steps.iter().filter(|s| s.action == Action::Erase).map(nevra_for_erase).collect();
    if !erases.is_empty() {
        let mut c = rpm_with_root("rpm", root);
        c.arg("-e").arg("-v");
        for e in &erases {
            c.arg(e);
        }
        if crate::json::on() {
            // rpm's own output must not mix with the JSON events on stdout
            if let Ok(fd) = std::io::stderr().as_fd().try_clone_to_owned() {
                c.stdout(std::process::Stdio::from(fd));
            }
        }
        let st = c.status().map_err(|e| format!("cannot run rpm: {e}"))?;
        if !st.success() {
            return Err(format!("rpm could not complete the removal ({st})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rpm_query_output() {
        let text = "bash\t0\t5.3.0\t2.fc46\tx86_64\nfonts-filesystem\t1\t5.0.0\t4.fc45\tnoarch\ngpg-pubkey\t0\tabc\t123\t(none)\n";
        let v = parse_installed(text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].nevra(), "bash-5.3.0-2.fc46.x86_64");
        assert_eq!(v[1].rpmevr, "1:5.0.0-4.fc45");
    }

    #[test]
    fn erase_names_drop_the_epoch() {
        let s = Step { action: Action::Erase, name: "fonts-filesystem".into(), rpmevr: "1:5.0.0-4".into(), arch: "noarch".into(), repo: String::new(), baseurl: String::new(), location: String::new(), checksum: None, download_size: 0, install_size: 0, installonly: false };
        assert_eq!(nevra_for_erase(&s), "fonts-filesystem-5.0.0-4.noarch");
    }
}
