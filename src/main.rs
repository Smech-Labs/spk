//! spk: the SmechOS package manager. Packages are RPMs; dependency solving is libsolv; installation is
//! done by rpm itself, so scriptlets, triggers and signature checks behave exactly as on any RPM system.

mod config;
mod exec;
mod fetch;
mod repo;
mod rpmsolv;
mod util;

use rpmsolv::{Action, Request, RepoSource, Step};
use std::io::{BufRead, Write};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Packages that spk refuses to remove: the system would not boot or could not repair itself.
const PROTECTED: [&str; 8] = ["spk", "rpm", "glibc", "bash", "systemd", "coreutils", "filesystem", "smechos-release"];

#[derive(Default)]
struct Flags {
    yes: bool,
    dry_run: bool,
    cached: bool,
    rest: Vec<String>,
}

fn parse_flags(args: &[String]) -> Flags {
    let mut f = Flags::default();
    for a in args {
        match a.as_str() {
            "-y" | "--yes" | "--assumeyes" => f.yes = true,
            "-n" | "--dry-run" | "--assumeno" => f.dry_run = true,
            "-C" | "--cached" | "--cacheonly" => f.cached = true,
            _ => f.rest.push(a.clone()),
        }
    }
    f
}

fn usage() {
    println!(
        "spk {VERSION}: the SmechOS package manager (RPM)

Usage: spk <command> [options]

Packages
  install <pkg>...     install packages and what they need
  remove <pkg>...      remove packages (and what needs them)
  upgrade [<pkg>...]   upgrade the named packages, or everything
  search <text>        search names and summaries
  info <pkg>           show details of a package
  list [available|all] installed packages (default), or the ones the repositories offer
  update               refresh repository metadata
  clean                delete downloaded packages

Repositories and channels
  channel [name]       show or set the channel: rolling (default) or rolling-testing
  repo list            show the repositories and which are active
  repo enable <name>   enable a repository
  repo disable <name>  disable a repository

Options
  -y, --yes            do not ask for confirmation
  -n, --dry-run        show what would happen, change nothing
  -C, --cached         use the cached metadata without contacting the repositories

Environment: SPK_ROOT (target root, default /), SPK_REPO_CONF, SPK_CACHE_DIR."
    );
}

fn fail(msg: &str) -> ! {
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
            println!("  {:<40} {:<24} {:<10}{}", s.name, s.evr, s.repo, size);
        }
    }
    let dl: u64 = steps.iter().filter(|s| s.action != Action::Erase).map(|s| s.download_size).sum();
    println!("\nDownload size: {}", util::human(dl));
}

fn confirm(flags: &Flags) -> bool {
    if flags.yes {
        return true;
    }
    if !is_terminal() {
        eprintln!("spk: not a terminal and no -y given; nothing was changed");
        return false;
    }
    print!("Proceed? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    matches!(line.trim(), "y" | "Y" | "yes")
}

fn is_terminal() -> bool {
    extern "C" {
        fn isatty(fd: i32) -> i32;
    }
    unsafe { isatty(0) == 1 }
}

fn run_transaction(cfg: &config::Config, root: &str, flags: &Flags, request: Request) -> Result<(), String> {
    let repos = sources(cfg, root, flags.cached)?;
    let steps = rpmsolv::plan(root, true, &util::arch(), &repos, &request)?;
    if steps.is_empty() {
        println!("Nothing to do.");
        return Ok(());
    }
    for s in steps.iter().filter(|s| s.action == Action::Erase) {
        if PROTECTED.contains(&s.name.as_str()) {
            return Err(format!("this would remove '{}', which spk protects; refusing", s.name));
        }
    }
    print_plan(&steps);
    if flags.dry_run {
        return Ok(());
    }
    if root == "/" && !util::is_root() {
        return Err("changing the system needs root; run it with sudo".to_string());
    }
    if !confirm(flags) {
        return Err("cancelled".to_string());
    }
    let cache = util::cache_dir(root);
    println!("\nDownloading:");
    let files = fetch::download(&steps, &cache, false)?;
    let gpgcheck = steps.iter().filter(|s| s.action != Action::Erase).all(|s| cfg.find(&s.repo).map_or(true, |r| r.gpgcheck));
    let mut keys: Vec<String> = cfg.active().iter().filter(|r| r.gpgcheck).filter_map(|r| r.gpgkey.clone()).filter(|k| std::path::Path::new(k).exists()).collect();
    keys.sort();
    keys.dedup();
    println!("\nApplying:");
    exec::apply(root, &steps, &files, gpgcheck, &keys)?;
    println!("\nDone.");
    Ok(())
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
    let mut shown = std::collections::HashSet::new();
    for p in all.iter().filter(|p| matches_ci(&p.name, &text) || matches_ci(&p.summary, &text)) {
        if shown.insert((p.name.clone(), p.arch.clone(), p.evr.clone())) {
            let tag = if p.installed { " [installed]" } else { "" };
            println!("{}.{}  {}{}\n    {}", p.name, p.arch, p.evr, tag, p.summary);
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
    for p in hits {
        println!("Name:        {}\nVersion:     {}\nArch:        {}\nFrom:        {}{}", p.name, p.evr, p.arch, p.repo, if p.installed { " (installed)" } else { "" });
        println!("Size:        {} installed, {} download\nLicense:     {}\nURL:         {}\nSummary:     {}\n\n{}\n", util::human(p.install_size), util::human(p.download_size), p.license, p.url, p.summary, p.description);
    }
    Ok(())
}

fn cmd_list(cfg: &config::Config, root: &str, flags: &Flags) -> Result<(), String> {
    let what = flags.rest.first().map(|s| s.as_str()).unwrap_or("installed");
    match what {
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
            let mut n = 0;
            for p in &all {
                println!("{}-{}.{}  {}", p.name, p.evr, p.arch, p.repo);
                n += 1;
            }
            println!("{n} package(s).");
        }
        other => return Err(format!("list what? 'installed', 'available' or 'all', not '{other}'")),
    }
    Ok(())
}

fn cmd_repo(cfg: &mut config::Config, args: &[String]) -> Result<(), String> {
    match args.first().map(|s| s.as_str()) {
        Some("list") | None => {
            println!("Channel: {}\n", cfg.channel);
            for r in &cfg.repos {
                let state = if !r.enabled {
                    "disabled"
                } else if r.channel == cfg.channel {
                    "active"
                } else {
                    "enabled, other channel"
                };
                println!("{:<26} {:<22} {}", r.name, state, r.baseurl);
            }
            Ok(())
        }
        Some(verb @ ("enable" | "disable")) => {
            let name = args.get(1).ok_or(format!("{verb} which repository?"))?;
            let r = cfg.repos.iter_mut().find(|r| &r.name == name).ok_or(format!("no repository named '{name}'"))?;
            r.enabled = verb == "enable";
            config::save(cfg)?;
            println!("{name}: {verb}d");
            Ok(())
        }
        Some(other) => Err(format!("unknown repo command '{other}'")),
    }
}

fn cmd_channel(cfg: &mut config::Config, args: &[String]) -> Result<(), String> {
    match args.first() {
        None => {
            println!("{}", cfg.channel);
            Ok(())
        }
        Some(c) if config::CHANNELS.contains(&c.as_str()) => {
            cfg.channel = c.clone();
            config::save(cfg)?;
            println!("Channel set to {c}. Run 'spk upgrade' to move to its packages.");
            Ok(())
        }
        Some(c) => Err(format!("unknown channel '{c}' (use one of: {})", config::CHANNELS.join(", "))),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Options may come before or after the command: spk -y install kate == spk install kate -y.
    let mut flags = parse_flags(&args[1..]);
    if flags.rest.is_empty() {
        usage();
        return;
    }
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
                println!("spk {VERSION}");
                Ok(())
            }
            "rpm-plan" => rpmsolv::cmd_plan(&args[args.iter().position(|a| a == "rpm-plan").unwrap() + 1..]),
            "install" | "add" => {
                if flags.rest.is_empty() {
                    return Err("install what? Example: spk install kate".to_string());
                }
                run_transaction(&config::load()?, &root, &flags, Request::Install(flags.rest.clone()))
            }
            "remove" | "del" | "erase" => {
                if flags.rest.is_empty() {
                    return Err("remove what?".to_string());
                }
                run_transaction(&config::load()?, &root, &flags, Request::Erase(flags.rest.clone()))
            }
            "upgrade" | "update-all" => {
                let req = if flags.rest.is_empty() { Request::UpgradeAll } else { Request::Update(flags.rest.clone()) };
                run_transaction(&config::load()?, &root, &flags, req)
            }
            "update" => {
                let cfg = config::load()?;
                let repos = repo::refresh(&cfg, &root)?;
                for r in repos {
                    println!("{}: metadata is current", r.name);
                }
                Ok(())
            }
            "search" => cmd_search(&config::load()?, &root, &flags),
            "info" => cmd_info(&config::load()?, &root, &flags),
            "list" => cmd_list(&config::load()?, &root, &flags),
            "clean" => {
                let bytes = fetch::clean(&util::cache_dir(&root))?;
                println!("Removed {} of downloaded packages.", util::human(bytes));
                Ok(())
            }
            "channel" => cmd_channel(&mut config::load()?, &flags.rest),
            "repo" => cmd_repo(&mut config::load()?, &flags.rest),
            other => Err(format!("unknown command '{other}'. Try: spk help")),
        }
    })();
    if let Err(e) = result {
        fail(&e);
    }
}
