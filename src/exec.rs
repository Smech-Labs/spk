//! Executing a solved transaction with the `rpm` command: one `rpm -U` for everything that is installed,
//! upgraded, downgraded or reinstalled, then one `rpm -e` for removals. `rpm` runs scriptlets, triggers and
//! file handling, and enforces the signature policy. `--root` is passed whenever `SPK_ROOT` is not `/`.

use crate::rpmsolv::{Action, Step};
use std::os::fd::AsFd;
use crate::progress;
use crate::util;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::Duration;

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

/// Run rpm and report every action it takes; on a terminal with the progress bar. `count` is the number of packages.
fn run(c: &mut Command, verb: &'static str, count: usize) -> Result<ExitStatus, String> {
    let cannot = |e: std::io::Error| format!("cannot run rpm: {e}");
    if crate::json::on() {
        return c.status().map_err(cannot);
    }
    // -vv names each scriptlet and trigger as it runs. One pipe for both streams keeps the order.
    let (from, to) = std::io::pipe().map_err(cannot)?;
    c.arg("-vv").arg("--percent").stdout(to.try_clone().map_err(cannot)?).stderr(to);
    let mut child = c.spawn().map_err(cannot)?;
    // the command still holds the writing ends
    c.stdout(Stdio::null()).stderr(Stdio::null());
    let (send, lines) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(from).split(b'\n').map_while(Result::ok) {
            if send.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                break;
            }
        }
    });
    let live = progress::wanted();
    let mut bar = progress::Bar::new(verb, live);
    let mut parser = progress::RpmProgress::new(count);
    let mut exited = None;
    loop {
        match lines.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => match parser.read(&line, verb) {
                progress::Line::Bar(what, fraction, detail) => bar.set(what, fraction, &detail),
                progress::Line::Say(text) => bar.line(&text),
                progress::Line::Pass => bar.line(&line),
                progress::Line::Ignore => {}
            },
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            // A scriptlet may leave a process behind that keeps the pipes open; do not wait for it.
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if exited.is_some() {
                    break;
                }
                exited = child.try_wait().map_err(cannot)?;
            }
        }
    }
    let status = match exited {
        Some(s) => s,
        None => child.wait().map_err(cannot)?,
    };
    if status.success() {
        bar.set(verb, 1.0, &format!("{count}/{count}"));
    }
    bar.finish();
    Ok(status)
}

/// The scriptlets a package (a file, or an installed one) brings for `tags`, such as " %pre %post".
fn scriptlets(root: &str, query: &[&str], tags: &[(&str, &str)]) -> String {
    let format: String = tags.iter().map(|(tag, name)| format!("%|{tag}?{{ %%{name}}}|")).collect();
    let mut c = rpm_with_root("rpm", root);
    c.args(query).args(["--nosignature", "--qf", &format]);
    c.output().map_or_else(|_| String::new(), |o| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Say what applying the transaction would do and let rpm test it. Nothing on the system changes.
pub fn simulate(root: &str, steps: &[Step], files: &[Option<PathBuf>]) -> Result<(), String> {
    println!("\nSimulating; nothing will be changed:");
    for (s, f) in steps.iter().zip(files) {
        match f {
            Some(f) if s.action != Action::Erase => {
                println!("  would {} {}", s.action.word(), s.nevra());
                let runs = scriptlets(root, &["-qp", &f.to_string_lossy()], &[("PRETRANS", "pretrans"), ("PREIN", "pre"), ("POSTIN", "post"), ("POSTTRANS", "posttrans")]);
                if !runs.is_empty() {
                    println!("    would run{runs}");
                }
                if matches!(s.action, Action::Upgrade | Action::Downgrade | Action::Reinstall) && !s.installonly {
                    println!("    would remove the version of {} that is installed now", s.name);
                }
            }
            _ => {
                println!("  would remove {}", s.nevra());
                let runs = scriptlets(root, &["-q", &nevra_for_erase(s)], &[("PREUN", "preun"), ("POSTUN", "postun")]);
                if !runs.is_empty() {
                    println!("    would run{runs}");
                }
            }
        }
    }
    println!("Triggers of other packages are not predicted. Signatures are checked at the real installation.");
    let installs: Vec<(&Step, &PathBuf)> = steps.iter().zip(files).filter_map(|(s, f)| f.as_ref().filter(|_| s.action != Action::Erase).map(|f| (s, f))).collect();
    let mut tests = Vec::new();
    for (mode, keep) in [("-U", false), ("-i", true)] {
        let set: Vec<_> = installs.iter().filter(|(s, _)| s.installonly == keep).collect();
        if !set.is_empty() {
            let mut c = rpm_with_root("rpm", root);
            c.args([mode, "--test", "--nosignature", "--oldpackage", "--replacepkgs"]).args(set.iter().map(|(_, f)| f));
            tests.push(c);
        }
    }
    let erases: Vec<String> = steps.iter().filter(|s| s.action == Action::Erase).map(nevra_for_erase).collect();
    if !erases.is_empty() {
        let mut c = rpm_with_root("rpm", root);
        c.args(["-e", "--test"]).args(&erases);
        tests.push(c);
    }
    for mut c in tests {
        if !c.status().map_err(|e| format!("cannot run rpm: {e}"))?.success() {
            return Err("rpm's test found a problem (above)".to_string());
        }
    }
    println!("rpm's test passed.");
    Ok(())
}

/// Apply the transaction. `files[i]` is the downloaded package for `steps[i]` (None for erases).
/// With `gpgcheck`, rpm itself refuses packages whose digests or signatures are missing or invalid.
pub fn apply(root: &str, steps: &[Step], files: &[Option<PathBuf>], gpgcheck: bool, keys: &[String]) -> Result<(), String> {
    for k in keys {
        if !crate::json::on() {
            println!("  importing the key {k}");
        }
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
        if !test.output().is_ok_and(|o| o.status.success()) {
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
        let st = run(&mut c, "installing", set.len())?;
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
        let st = run(&mut c, "removing", erases.len())?;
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
