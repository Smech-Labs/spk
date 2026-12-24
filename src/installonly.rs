//! Install-only packages (kernels): a new version is installed next to the old ones, only `installonly_limit`
//! versions are kept and the running kernel is never removed, as DNF does.

use crate::util;

/// DNF's defaults; each is matched against package names and provides.
const DEFAULTS: [&str; 6] = ["kernel", "kernel-PAE", "installonlypkg(kernel)", "installonlypkg(kernel-module)", "installonlypkg(vm)", "multiversion(kernel)"];
const DEFAULT_LIMIT: usize = 3;

#[derive(Debug, PartialEq)]
pub struct Policy {
    pub names: Vec<String>,
    /// How many versions to keep; 0 means all of them.
    pub limit: usize,
}

fn parse(conf: &str) -> Policy {
    let mut p = Policy { names: DEFAULTS.iter().map(|s| s.to_string()).collect(), limit: DEFAULT_LIMIT };
    for line in conf.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "installonlypkgs" => p.names.extend(v.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(str::to_string)),
            // DNF treats 1 as "no limit" too: keeping one version would mean no fallback
            "installonly_limit" => p.limit = v.trim().parse().ok().map_or(DEFAULT_LIMIT, |n: usize| if n < 2 { 0 } else { n }),
            _ => {}
        }
    }
    p
}

/// `etc/dnf/dnf.conf` of the target root, when there is one.
pub fn policy(root: &str) -> Policy {
    parse(&std::fs::read_to_string(util::under(root, "/etc/dnf/dnf.conf")).unwrap_or_default())
}

/// The release of the running kernel. For the running system it is the kernel's own word; only for another root
/// can `SPK_RUNNING_KERNEL` name one (an image that is being serviced, or a test).
fn running(root: &str) -> Option<String> {
    if root != "/" {
        return std::env::var("SPK_RUNNING_KERNEL").ok();
    }
    std::fs::read_to_string("/proc/sys/kernel/osrelease").ok().map(|r| r.trim().to_string())
}

fn matches_release(name: &str, rpmevr: &str, arch: &str, release: &str) -> bool {
    let vr = rpmevr.split_once(':').map_or(rpmevr, |(_, v)| v);
    let own = format!("{vr}.{arch}");
    // debug and other variants append +name to uname -r
    (name.starts_with("kernel") || name.starts_with("smech-linux")) && (release == own || release.strip_prefix(&own).is_some_and(|rest| rest.starts_with('+')))
}

pub fn is_running(root: &str, name: &str, rpmevr: &str, arch: &str) -> bool {
    running(root).is_some_and(|r| matches_release(name, rpmevr, arch, &r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dnf_conf() {
        let p = parse("[main]\ninstallonly_limit=5\ninstallonlypkgs = my-module, other\n");
        assert_eq!(p.limit, 5);
        assert!(p.names.iter().any(|n| n == "my-module") && p.names.iter().any(|n| n == "kernel"));
        assert_eq!(parse("installonly_limit=1").limit, 0);
        assert_eq!(parse("").limit, 3);
    }

    #[test]
    fn knows_the_running_kernel() {
        assert!(matches_release("kernel-core", "6.19.1-200.fc44", "x86_64", "6.19.1-200.fc44.x86_64"));
        assert!(matches_release("smech-linux-core", "7.4.0-59.smech1", "x86_64", "7.4.0-59.smech1.x86_64"));
        assert!(matches_release("kernel-debug", "6.19.1-200.fc44", "x86_64", "6.19.1-200.fc44.x86_64+debug"));
        assert!(!matches_release("kernel-core", "6.19.2-200.fc44", "x86_64", "6.19.1-200.fc44.x86_64"));
        assert!(!matches_release("bash", "6.19.1-200.fc44", "x86_64", "6.19.1-200.fc44.x86_64"));
    }
}
