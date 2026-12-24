//! spk: a package manager for RPM systems, meant to replace DNF. Packages are RPMs; dependency solving is libsolv; installation is
//! done by rpm itself, so scriptlets, triggers and signature checks behave exactly as on any RPM system.

mod config;
mod exec;
mod fetch;
mod json;
mod progress;
mod repo;
mod evert;
mod installonly;
mod mirrors;
mod vars;
mod rpmsolv;
mod util;

use rpmsolv::{Action, Request, RepoSource, Step};
use std::io::{BufRead, Write};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Cargo wants three-part versions; a fourth part is written as build metadata (2.7.0+1 is shown as 2.7.0.1).
fn version() -> String {
    VERSION.replace('+', ".")
}

/// Packages that spk refuses to remove on any system: it would not boot or could not repair itself.
const PROTECTED: [&str; 7] = ["spk", "rpm", "glibc", "bash", "systemd", "coreutils", "filesystem"];

/// The built-in list, plus what the distribution protects: the names in `etc/spk/protected.d/*.conf` and DNF's
/// `etc/dnf/protected.d/*.conf`, and the installed package that provides `system-release`. DNF's own entries are
/// left out, so that DNF can be removed by the tool that replaces it.
fn protected_names(root: &str) -> Vec<String> {
    let mut names: Vec<String> = PROTECTED.iter().map(|s| s.to_string()).collect();
    for dir in ["/etc/spk/protected.d", "/etc/dnf/protected.d"] {
        let Ok(rd) = std::fs::read_dir(util::under(root, dir)) else { continue };
        for path in rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "conf")) {
            let Ok(text) = std::fs::read_to_string(path) else { continue };
            names.extend(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
                .filter(|l| !l.contains("dnf")).map(str::to_string));
        }
    }
    let mut query = std::process::Command::new("rpm");
    query.args(["--root", root, "-q", "--qf", "%{NAME}\\n", "--whatprovides", "system-release"]);
    if let Ok(out) = query.output() {
        if out.status.success() {
            names.extend(String::from_utf8_lossy(&out.stdout).lines().map(str::to_string));
        }
    }
    names
}

#[derive(Default)]
struct Flags {
    yes: bool,
    dry_run: bool,
    cached: bool,
    json: bool,
    allow_erasing: bool,
    only_repo: Option<String>,
    enable: Vec<String>,
    disable: Vec<String>,
    rest: Vec<String>,
}

fn parse_flags(args: &[String]) -> Flags {
    let mut f = Flags::default();
    for a in args {
        match a.as_str() {
            "-y" | "--yes" | "--assumeyes" => f.yes = true,
            "-n" | "--dry-run" | "--assumeno" => f.dry_run = true,
            "-C" | "--cached" | "--cacheonly" => f.cached = true,
            "--json" => f.json = true,
            "--allowerasing" => f.allow_erasing = true,
            _ if a.starts_with("--releasever=") => vars::set_releasever(&a[13..]),
            _ if a.starts_with("--only-repo=") => f.only_repo = Some(a[12..].to_string()),
            _ if a.starts_with("--enablerepo=") => f.enable.push(a[13..].to_string()),
            _ if a.starts_with("--disablerepo=") => f.disable.push(a[14..].to_string()),
            _ => f.rest.push(a.clone()),
        }
    }
    f
}

fn usage() {
    println!(
        "spk {}: a package manager for RPM systems

Usage: spk <command> [options]

Packages
  install <pkg>...     install packages and what they need (name, name-version or name-version-release)
  remove <pkg>...      remove packages (and what needs them)
  upgrade [<pkg>...]   upgrade the named packages, or everything
  distro-sync [<pkg>...] make the packages (default: all) match the repositories exactly, downgrading if needed
  downgrade <pkg>...   move packages to the next older version the repositories offer
  search <text>        search names and summaries
  info <pkg>           show details of a package
  list [available|all|updates] installed packages (default), the ones the repositories offer, or the upgrades
  update               refresh repository metadata
  clean                delete downloaded packages

Repositories
  repo list            show the repositories and which are active
  repo enable <name>   enable a repository
  repo disable <name>  disable a repository

Options
  -y, --yes            do not ask for confirmation
  -n, --dry-run        show what would happen, change nothing
  -C, --cached         use the cached metadata without contacting the repositories
  --json               machine-readable output (arrays for queries, JSON lines for transactions)
  --enablerepo=<id>    enable a repository for this run (comma-separated ids)
  --disablerepo=<id>   disable a repository for this run (* means all)
  --only-repo=<id>     solve against this repository alone (for a snapshot: spk distro-sync --only-repo=snappy)
  --allowerasing       let the solver remove installed packages to resolve a conflict

Repositories are standard .repo files in /etc/yum.repos.d/ (override: SPK_REPO_DIR).
Environment: SPK_ROOT (target root, default /), SPK_REPO_DIR, SPK_CACHE_DIR.",
        version()
    );
}

fn fail(msg: &str) -> ! {
    if json::on() {
        json::emit(&format!("{{\"event\":\"error\",\"message\":{}}}", json::s(msg)));
    }
    eprintln!("spk: {msg}");
    std::process::exit(1);
}

fn sources(cfg: &config::Config, root: &str, cached: bool) -> Result<Vec<RepoSource>, String> {
    if cached {
        repo::cached(cfg, root)
    } else {
        repo::refresh(cfg, root)
    }
}

fn print_plan(steps: &[Step]) {
    for action in [Action::Erase, Action::Downgrade, Action::Upgrade, Action::Reinstall, Action::Install] {
        let group: Vec<&Step> = steps.iter().filter(|s| s.action == action).collect();
        if group.is_empty() {
            continue;
        }
        let title = match action {
            Action::Erase => "Removing",
            Action::Downgrade => "Downgrading",
            Action::Upgrade => "Upgrading",
            Action::Reinstall => "Reinstalling",
            Action::Install => "Installing",
        };
        println!("{title} ({}):", group.len());
        for s in group {
            let size = if s.action == Action::Erase { String::new() } else { format!("  {}", util::human(s.download_size)) };
            println!("  {:<40} {:<24} {:<10}{}", s.name, s.rpmevr, s.repo, size);
        }
    }
    let dl: u64 = steps.iter().filter(|s| s.action != Action::Erase).map(|s| s.download_size).sum();
    println!("\nDownload size: {}", util::human(dl));
}

#[derive(Debug, PartialEq)]
enum Answer {
    Yes,
    No,
    Simulate,
}

/// Anything that is not clearly yes or simulate means no.
fn answer(line: &str) -> Answer {
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Answer::Yes,
        "s" | "simulate" => Answer::Simulate,
        _ => Answer::No,
    }
}

fn confirm(flags: &Flags) -> Answer {
    if flags.yes {
        return Answer::Yes;
    }
    if !is_terminal() {
        eprintln!("spk: not a terminal and no -y given; nothing was changed");
        return Answer::No;
    }
    print!("Proceed? [Y/N/S] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    answer(&line)
}

fn is_terminal() -> bool {
    extern "C" {
        fn isatty(fd: i32) -> i32;
    }
    unsafe { isatty(0) == 1 }
}

/// What the repositories say about an Evert: the builds to hide and, when an Evert is in effect, the
/// explanation to show. An `upgrade` then becomes a distro-sync, so the system really goes back.
fn apply_evert(repos: &[RepoSource], request: Request) -> Result<Request, String> {
    let mut banned = Vec::new();
    let mut active = false;
    for r in repos {
        let Some(path) = &r.evert else { continue };
        let e = evert::parse(&evert::read(path)?);
        active = true;
        let target = e.target.as_deref().map(|t| format!(" (back to {t})")).unwrap_or_default();
        let reason = e.reason.as_deref().map(|t| format!(": {t}")).unwrap_or_default();
        if json::on() {
            json::emit(&format!("{{\"event\":\"evert\",\"repo\":{},\"target\":{},\"reason\":{},\"banned\":{}}}",
                json::s(&r.name), json::s(e.target.as_deref().unwrap_or("")), json::s(e.reason.as_deref().unwrap_or("")), e.banned.len()));
        } else {
            eprintln!("spk: repository '{}' announces an Evert{target}{reason}; {} build(s) are withdrawn", r.name, e.banned.len());
        }
        banned.extend(e.banned);
    }
    rpmsolv::set_banned(banned);
    Ok(match request {
        Request::UpgradeAll if active => {
            if !json::on() {
                eprintln!("spk: upgrading as a distro-sync, so that the system goes back to what the repositories offer");
            }
            Request::DistroSync(Vec::new())
        }
        other => other,
    })
}

/// With `--only-repo`: tell the user when a repository that is otherwise enabled still offers a build with a
/// higher epoch than the one chosen (it would win in a normal solve, and would undo the revert).
fn warn_higher_epoch(flags: &Flags, root: &str, steps: &[Step]) {
    let Some(only) = &flags.only_repo else { return };
    let Ok(mut cfg) = config::load(&util::root()) else { return };
    if cfg.override_enabled(&flags.disable, &flags.enable).is_err() || cfg.override_enabled(std::slice::from_ref(only), &[]).is_err() {
        return;
    }
    let Ok(others) = sources(&cfg, root, flags.cached) else { return };
    let Ok(all) = rpmsolv::query(root, false, &util::arch(), &others) else { return };
    for s in steps.iter().filter(|s| s.action != Action::Erase) {
        let chosen = util::epoch(&s.rpmevr);
        if let Some(p) = all.iter().filter(|p| p.name == s.name && util::epoch(&p.rpmevr) > chosen).max_by(|a, b| util::rpmevr_cmp(&a.rpmevr, &b.rpmevr)) {
            if json::on() {
                json::emit(&format!("{{\"event\":\"warning\",\"kind\":\"higher-epoch\",\"name\":{},\"chosen\":{},\"offered\":{},\"repo\":{}}}",
                    json::s(&s.name), json::s(&s.rpmevr), json::s(&p.rpmevr), json::s(&p.repo)));
            } else {
                eprintln!("spk: warning: repository '{}' still offers {}-{} (a higher epoch than {}); it would win if that repository is used", p.repo, p.name, p.rpmevr, s.rpmevr);
            }
        }
    }
}

fn run_transaction(cfg: &config::Config, root: &str, flags: &Flags, request: Request) -> Result<(), String> {
    let repos = sources(cfg, root, flags.cached)?;
    let request = apply_evert(&repos, request)?;
    let steps = rpmsolv::plan(root, true, &util::arch(), &repos, &request)?;
    if steps.is_empty() {
        if json::on() {
            json::emit("{\"event\":\"plan\",\"steps\":[],\"download_size\":0}");
            json::emit("{\"event\":\"done\"}");
        } else {
            println!("Nothing to do.");
        }
        return Ok(());
    }
    warn_higher_epoch(flags, root, &steps);
    let protected = protected_names(root);
    for s in steps.iter().filter(|s| s.action == Action::Erase) {
        if s.installonly && installonly::is_running(root, &s.name, &s.rpmevr, &s.arch) {
            return Err(format!("this would remove the running kernel ({}); refusing", s.nevra()));
        }
        if protected.contains(&s.name) {
            return Err(format!("this would remove '{}', which spk protects; refusing", s.name));
        }
    }
    if json::on() {
        let dl: u64 = steps.iter().filter(|s| s.action != Action::Erase).map(|s| s.download_size).sum();
        json::emit(&format!("{{\"event\":\"plan\",\"steps\":{},\"download_size\":{dl}}}", json::array(&steps.iter().map(json::step).collect::<Vec<_>>())));
    } else {
        print_plan(&steps);
    }
    if flags.dry_run {
        return Ok(());
    }
    if json::on() && !flags.yes {
        return Err("--json needs -y (to run) or -n (to only show the plan)".to_string());
    }
    if root == "/" && !util::is_root() {
        return Err("changing the system needs root; run it with sudo".to_string());
    }
    let cache = util::cache_dir(root);
    let download = || {
        if !json::on() && steps.iter().any(|s| s.action != Action::Erase) {
            println!("\nDownloading:");
        }
        fetch::download(&steps, &cache, false)
    };
    let mut downloaded = None;
    loop {
        match confirm(flags) {
            Answer::Yes => break,
            Answer::No => return Err("canceled".to_string()),
            Answer::Simulate => {
                let files = match downloaded.take() {
                    Some(files) => files,
                    None => download()?,
                };
                if let Err(e) = exec::simulate(root, &steps, &files) {
                    eprintln!("spk: {e}");
                }
                downloaded = Some(files);
                println!();
            }
        }
    }
    let files = match downloaded {
        Some(files) => files,
        None => download()?,
    };
    let gpgcheck = steps.iter().filter(|s| s.action != Action::Erase).all(|s| cfg.find(&s.repo).is_none_or(|r| r.gpgcheck));
    let mut keys: Vec<String> = cfg.active().iter().filter(|r| r.gpgcheck).filter_map(|r| r.gpgkey.clone()).filter(|k| std::path::Path::new(k).exists()).collect();
    keys.sort();
    keys.dedup();
    if json::on() {
        json::emit("{\"event\":\"applying\"}");
    } else {
        println!("\nApplying:");
    }
    exec::apply(root, &steps, &files, gpgcheck, &keys)?;
    if json::on() {
        json::emit("{\"event\":\"done\"}");
    } else {
        println!("\nDone.");
    }
    Ok(())
}

/// Keep the newest version of each package (per name, architecture and installed state): the repositories keep
/// several versions, and a front end wants one entry per package.
fn newest_only(all: Vec<rpmsolv::Pkg>) -> Vec<rpmsolv::Pkg> {
    let mut best: std::collections::HashMap<(String, String, bool), rpmsolv::Pkg> = std::collections::HashMap::new();
    for p in all {
        let key = (p.name.clone(), p.arch.clone(), p.installed);
        match best.get(&key) {
            Some(cur) if util::rpmevr_cmp(&cur.rpmevr, &p.rpmevr) != std::cmp::Ordering::Less => {}
            _ => {
                best.insert(key, p);
            }
        }
    }
    let mut out: Vec<rpmsolv::Pkg> = best.into_values().collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.installed.cmp(&b.installed).reverse()));
    out
}

fn matches_ci(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

fn cmd_search(cfg: &config::Config, root: &str, flags: &Flags) -> Result<(), String> {
    let text = flags.rest.join(" ");
    if text.is_empty() {
        return Err("search what? Example: spk search kate".to_string());
    }
    let repos = sources(cfg, root, flags.cached)?;
    let mut all = rpmsolv::query(root, true, &util::arch(), &repos)?;
    all.sort_by(|a, b| a.name.cmp(&b.name).then(a.installed.cmp(&b.installed).reverse()));
    if json::on() {
        let hits: Vec<String> = newest_only(all.clone()).iter().filter(|p| matches_ci(&p.name, &text) || matches_ci(&p.summary, &text)).map(json::pkg).collect();
        println!("{}", json::array(&hits));
        return Ok(());
    }
    let mut shown = std::collections::HashSet::new();
    for p in all.iter().filter(|p| matches_ci(&p.name, &text) || matches_ci(&p.summary, &text)) {
        if shown.insert((p.name.clone(), p.arch.clone(), p.rpmevr.clone())) {
            let tag = if p.installed { " [installed]" } else { "" };
            println!("{}.{}  {}{}\n    {}", p.name, p.arch, p.rpmevr, tag, p.summary);
        }
    }
    if shown.is_empty() {
        println!("No package matches '{text}'.");
    }
    Ok(())
}

fn cmd_info(cfg: &config::Config, root: &str, flags: &Flags) -> Result<(), String> {
    let name = flags.rest.first().ok_or("info on which package?")?;
    let repos = sources(cfg, root, flags.cached)?;
    let all = rpmsolv::query(root, true, &util::arch(), &repos)?;
    let hits: Vec<_> = all.iter().filter(|p| &p.name == name).collect();
    if hits.is_empty() {
        return Err(format!("no package named '{name}'"));
    }
    if json::on() {
        println!("{}", json::array(&hits.iter().map(|p| json::pkg(p)).collect::<Vec<_>>()));
        return Ok(());
    }
    for p in hits {
        println!("Name:        {}\nVersion:     {}\nArch:        {}\nFrom:        {}{}", p.name, p.rpmevr, p.arch, p.repo, if p.installed { " (installed)" } else { "" });
        println!("Size:        {} installed, {} download\nLicense:     {}\nURL:         {}\nSummary:     {}\n\n{}\n", util::human(p.install_size), util::human(p.download_size), p.license, p.url, p.summary, p.description);
    }
    Ok(())
}

fn cmd_list(cfg: &config::Config, root: &str, flags: &Flags) -> Result<(), String> {
    let what = flags.rest.first().map(|s| s.as_str()).unwrap_or("installed");
    match what {
        "updates" => {
            let repos = sources(cfg, root, flags.cached)?;
            let steps = rpmsolv::plan(root, true, &util::arch(), &repos, &Request::UpgradeAll)?;
            let ups: Vec<&Step> = steps.iter().filter(|s| s.action == Action::Upgrade).collect();
            if json::on() {
                println!("{}", json::array(&ups.iter().map(|s| json::step(s)).collect::<Vec<_>>()));
            } else {
                for s in &ups {
                    println!("{}-{}.{}  {}", s.name, s.rpmevr, s.arch, s.repo);
                }
                println!("{} upgrade(s) available.", ups.len());
            }
        }
        "installed" if json::on() => {
            let repos = sources(cfg, root, true).unwrap_or_default();
            let all = rpmsolv::query(root, true, &util::arch(), &repos)?;
            println!("{}", json::array(&all.iter().filter(|p| p.installed).map(json::pkg).collect::<Vec<_>>()));
        }
        "installed" => {
            let list = exec::installed(root)?;
            for p in &list {
                println!("{}", p.nevra());
            }
            println!("{} package(s) installed.", list.len());
        }
        "available" | "all" => {
            let repos = sources(cfg, root, flags.cached)?;
            let all = rpmsolv::query(root, what == "all", &util::arch(), &repos)?;
            if json::on() {
                println!("{}", json::array(&newest_only(all).iter().map(json::pkg).collect::<Vec<_>>()));
                return Ok(());
            }
            let mut n = 0;
            for p in &all {
                println!("{}-{}.{}  {}", p.name, p.rpmevr, p.arch, p.repo);
                n += 1;
            }
            println!("{n} package(s).");
        }
        other => return Err(format!("list what? 'installed', 'available', 'all' or 'updates', not '{other}'")),
    }
    Ok(())
}

/// What a repository is read from, for listings.
fn address(r: &config::Repo) -> &str {
    [Some(r.baseurl.as_str()).filter(|b| !b.is_empty()), r.metalink.as_deref(), r.mirrorlist.as_deref()].into_iter().flatten().next().unwrap_or("")
}

fn cmd_repo(cfg: &mut config::Config, args: &[String]) -> Result<(), String> {
    match args.first().map(|s| s.as_str()) {
        Some("list") | None if json::on() => {
            let items: Vec<String> = cfg.repos.iter().map(|r| format!("{{\"id\":{},\"enabled\":{},\"baseurl\":{},\"priority\":{},\"gpgcheck\":{},\"repo_gpgcheck\":{}}}", json::s(&r.name), r.enabled, json::s(address(r)), r.priority, r.gpgcheck, r.repo_gpgcheck)).collect();
            println!("{}", json::array(&items));
            Ok(())
        }
        Some("list") | None => {
            for r in &cfg.repos {
                println!("{:<26} {:<10} {}", r.name, if r.enabled { "active" } else { "disabled" }, address(r));
            }
            Ok(())
        }
        Some(verb @ ("enable" | "disable")) => {
            let name = args.get(1).ok_or(format!("{verb} which repository?"))?;
            config::set_enabled(cfg, name, verb == "enable")?;
            println!("{name}: {verb}d");
            Ok(())
        }
        Some(other) => Err(format!("unknown repo command '{other}'")),
    }
}

/// Read the repository files and apply --enablerepo/--disablerepo for this run.
fn load(flags: &Flags) -> Result<config::Config, String> {
    let mut cfg = config::load(&util::root())?;
    match &flags.only_repo {
        Some(id) => cfg.override_enabled(&["*".to_string()], std::slice::from_ref(id))?,
        None => cfg.override_enabled(&flags.disable, &flags.enable)?,
    }
    rpmsolv::set_allow_erasing(flags.allow_erasing);
    Ok(cfg)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Options may come before or after the command: spk -y install kate == spk install kate -y.
    let mut flags = parse_flags(&args[1..]);
    if flags.rest.is_empty() {
        usage();
        return;
    }
    json::set(flags.json);
    let cmd = flags.rest.remove(0);
    let cmd = cmd.as_str();
    let root = util::root();
    let result = (|| -> Result<(), String> {
        match cmd {
            "-h" | "--help" | "help" => {
                usage();
                Ok(())
            }
            "-V" | "--version" | "version" => {
                println!("spk {}", version());
                Ok(())
            }
            "rpm-plan" => rpmsolv::cmd_plan(&args[args.iter().position(|a| a == "rpm-plan").unwrap() + 1..]),
            "install" | "add" => {
                if flags.rest.is_empty() {
                    return Err("install what? Example: spk install kate".to_string());
                }
                run_transaction(&load(&flags)?, &root, &flags, Request::Install(flags.rest.clone()))
            }
            "remove" | "del" | "erase" => {
                if flags.rest.is_empty() {
                    return Err("remove what?".to_string());
                }
                run_transaction(&load(&flags)?, &root, &flags, Request::Erase(flags.rest.clone()))
            }
            "upgrade" | "update-all" => {
                let req = if flags.rest.is_empty() { Request::UpgradeAll } else { Request::Update(flags.rest.clone()) };
                run_transaction(&load(&flags)?, &root, &flags, req)
            }
            "distro-sync" | "distrosync" | "sync" => run_transaction(&load(&flags)?, &root, &flags, Request::DistroSync(flags.rest.clone())),
            "downgrade" => {
                if flags.rest.is_empty() {
                    return Err("downgrade what?".to_string());
                }
                run_transaction(&load(&flags)?, &root, &flags, Request::Downgrade(flags.rest.clone()))
            }
            "update" => {
                let cfg = load(&flags)?;
                let repos = repo::refresh(&cfg, &root)?;
                for r in repos {
                    println!("{}: metadata is current", r.name);
                }
                Ok(())
            }
            "search" => cmd_search(&load(&flags)?, &root, &flags),
            "info" => cmd_info(&load(&flags)?, &root, &flags),
            "list" => cmd_list(&load(&flags)?, &root, &flags),
            "clean" => {
                let bytes = fetch::clean(&util::cache_dir(&root))?;
                println!("Removed {} of downloaded packages.", util::human(bytes));
                Ok(())
            }
            "repo" => cmd_repo(&mut load(&flags)?, &flags.rest),
            other => Err(format!("unknown command '{other}'. Try: spk help")),
        }
    })();
    if let Err(e) = result {
        fail(&e);
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(answer("Y\n"), Answer::Yes);
        assert_eq!(answer(" s "), Answer::Simulate);
        for no in ["n", "", "\n", "sure", "yess"] {
            assert_eq!(answer(no), Answer::No);
        }
    }
}
