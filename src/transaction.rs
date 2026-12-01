//! Plan with libsolv, verify every archive, then apply the transaction.
use super::*;
use std::io::IsTerminal;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::{atomic::{AtomicUsize, Ordering}, mpsc};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Options {
    pub yes: bool,
    pub dry: bool,
    pub force: bool,
    pub names: Vec<String>,
    pub local: Option<PathBuf>,
}

pub(super) fn options(args: &[String], local: bool, force: bool) -> Result<Options, String> {
    let mut out = Options::default();
    let mut iter = args.iter();
    let mut literal = false;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--" if !literal => literal = true,
            "--yes" | "-y" if !literal => out.yes = true,
            "--dry-run" | "-n" if !literal => out.dry = true,
            "--force" if force && !literal => out.force = true,
            "--local-package" if local && !literal && out.local.is_none() => {
                out.local = Some(PathBuf::from(iter.next().ok_or("--local-package requires a path")?));
            }
            s if s.starts_with('-') && !literal => return Err(format!("Unknown option: {s}")),
            _ => out.names.push(arg.clone()),
        }
    }
    let mut seen = BTreeSet::new();
    out.names.retain(|n| seen.insert(n.clone()));
    if out.local.is_some() && !out.names.is_empty() {
        return Err("--local-package cannot be combined with repository package names".into());
    }
    Ok(out)
}

fn terminal() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

fn require_consent(o: &Options) -> Result<(), String> {
    if !o.yes && !o.dry && !terminal() {
        return Err("No terminal: pass --yes to authorize this transaction".into());
    }
    Ok(())
}

fn approved(o: &Options) -> bool {
    if o.dry { return false; }
    if o.yes || confirm("Continue?") { return true; }
    println!("Aborted; no changes made.");
    false
}

pub(super) fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+~-[]".contains(&b))
        && !s.ends_with(".prerm") && !s.ends_with(".postrm")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode { Install, Upgrade, Reinstall }

struct Download {
    package: resolver::Pkg,
    source: Source,
    checksum: String,
    size: Option<u64>,
    installed_size: Option<u64>,
}

enum Source { Local(PathBuf), Repo(String) }

fn exact(p: &resolver::Pkg) -> Vec<resolver::Dep> {
    vec![resolver::Dep { name: p.name.clone(), constraint: Some((resolver::Op::Eq, p.version.clone())) }]
}

fn sizes(text: &str, pkg: &resolver::Pkg) -> (Option<u64>, Option<u64>) {
    for stanza in text.split("\n\n") {
        let fields: HashMap<_, _> = stanza.lines().filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim(), v.trim())).collect();
        if fields.get("name") == Some(&pkg.name.as_str()) && fields.get("version") == Some(&pkg.version.as_str()) {
            let get = |k| fields.get(k).and_then(|v| v.parse::<u64>().ok());
            return (get("size").or_else(|| get("download-size")),
                    get("installed-size").and_then(|n| n.checked_mul(1024)));
        }
    }
    (None, None)
}

fn repo_download(p: resolver::Pkg, repos: &[Repo]) -> Result<Download, String> {
    if !valid_name(&p.name) || is_apt_package(&p.name) {
        return Err(format!("Refusing unsupported package name: {}", p.name));
    }
    let repo = repos.iter().find(|r| r.name == p.repo).ok_or_else(|| format!("No repository for {}", p.name))?;
    let idx = verified_index(repo).map_err(|e| match e { IndexError::Unreachable(m) | IndexError::Untrusted(m) => m })?;
    let checksum = idx.pins.get(&(p.name.clone(), p.version.clone()))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| format!("Missing or invalid SHA-256 checksum in {} index.meta for {} {}; nothing installed", repo.name, p.name, p.version))?
        .to_ascii_lowercase();
    if idx.latest.get(&p.name) != Some(&p.version) {
        return Err(format!("{} {} is indexed but {} serves only its latest archive by name", p.name, p.version, repo.name));
    }
    let (size, installed_size) = sizes(&idx.meta, &p);
    let source = Source::Repo(format!("{}/{}.spkg", repo.url.trim_end_matches('/'), p.name));
    Ok(Download { package: p, source, checksum, size, installed_size })
}

fn format_total(sizes: impl Iterator<Item = Option<u64>>) -> String {
    let (known, missing) = sizes.fold((0u64, 0usize), |(sum, n), item| match item {
        Some(v) => (sum.saturating_add(v), n), None => (sum, n + 1),
    });
    if missing == 0 { format!("{known} B") } else { format!("{known} B known; unavailable for {missing} package(s)") }
}

pub(super) fn execute(o: Options, mode: Mode) -> Result<(), String> {
    execute_with_output(o, mode, true)
}

pub(super) fn execute_with_output(o: Options, mode: Mode, output: bool) -> Result<(), String> {
    require_consent(&o)?;
    if mode == Mode::Install && o.names.is_empty() && o.local.is_none() { return Err("Specify at least one package".into()); }
    if mode == Mode::Reinstall && o.names.is_empty() { return Err("Specify at least one package".into()); }
    DEFER_ROLLBACK.with(|flag| flag.set(true));
    QUIET_TRANSACTION.with(|flag| flag.set(true));
    let root = target_root();
    let records = all_records(root);
    let installed: Vec<_> = records.iter().map(|p| resolver::Pkg::new(&p.name, &p.version, &p.depends, &p.provides, &p.conflicts)).collect();
    let present: BTreeSet<_> = installed.iter().map(|p| p.name.as_str()).collect();
    if mode != Mode::Install && installed.is_empty() { if output { println!("Nothing to do."); } return Ok(()); }
    let held = read_name_set(&spk_state_path(root, "held"));
    let repos = load_repos();
    let local = o.local.as_ref().map(|path| {
        let meta = archive_control(path).ok_or_else(|| format!("Invalid local package: {}",path.display()))?;
        if !valid_name(&meta.name) || is_apt_package(&meta.name) || meta.version.is_empty() { return Err("Invalid or unsupported local package metadata".to_string()); }
        let mut p = resolver::Pkg::new(&meta.name,&meta.version,&meta.depends,&meta.provides,&meta.conflicts);
        p.repo = "".into();
        let checksum = sha256_of_file(path.to_str().ok_or("Local package path is not UTF-8")?).ok_or("Cannot hash local package")?;
        Ok(Download { package:p, source:Source::Local(path.clone()), checksum,
            size:fs::metadata(path).ok().map(|m| m.len()), installed_size:None })
    }).transpose()?;
    let skipped: Vec<_> = if mode == Mode::Install {
        o.names.iter().filter(|n| present.contains(n.as_str())).cloned().collect()
    } else { Vec::new() };
    if output && !skipped.is_empty() { println!("Already installed (skipped): {}", skipped.join(", ")); }
    let requested: Vec<_> = o.names.iter().filter(|n| !skipped.contains(n)).collect();
    if mode == Mode::Install && requested.is_empty() && local.is_none() {
        if output { println!("Nothing to install."); }
        return Ok(());
    }
    let mut available = fetch_index_meta()?.unwrap_or_default();
    if let Some(local) = &local {
        available.retain(|p| p.name != local.package.name || p.version != local.package.version);
        available.push(local.package.clone());
    }
    let unknown: Vec<_> = requested.iter().filter(|n| {
        !valid_name(n) || if mode == Mode::Install {
            let dep = resolver::Dep { name:n.as_str().to_owned(), constraint:None };
            !available.iter().chain(installed.iter()).any(|p| p.satisfies(&dep))
        } else { !present.contains(n.as_str()) }
    }).map(|n| n.as_str()).collect();
    if !unknown.is_empty() { return Err(format!("Unknown packages: {}", unknown.join(", "))); }
    available.retain(|p| !held.contains(&p.name) || installed.iter().any(|q| q.name == p.name && q.version == p.version));
    let mut explicitly_requested: BTreeSet<String> = requested.iter().map(|s| (**s).clone()).collect();
    let mut requests: Vec<Vec<resolver::Dep>> = Vec::new();
    let mut reinstall = Vec::new();
    if let Some(file) = &local { explicitly_requested.insert(file.package.name.clone()); requests.push(exact(&file.package)); }
    if mode == Mode::Install {
        for n in requested { requests.push(vec![resolver::Dep { name:n.clone(), constraint:None }]); }
    } else {
        for old in &installed {
            if (!explicitly_requested.is_empty() && !explicitly_requested.contains(&old.name)) || held.contains(&old.name) { continue; }
            let best = available.iter().filter(|p| p.name == old.name).filter(|p| {
                let cmp = resolver::compare_versions(&p.version,&old.version);
                if mode == Mode::Upgrade { cmp.is_gt() } else { cmp.is_eq() }
            }).max_by(|a,b| resolver::compare_versions(&a.version,&b.version));
            if let Some(p) = best {
                requests.push(exact(p));
                if mode == Mode::Reinstall { reinstall.push(p.clone()); }
            } else if mode == Mode::Reinstall { return Err(format!("Installed version of {} is not available",old.name)); }
        }
    }
    let mut planned = if requests.is_empty() { Vec::new() } else {
        solve_with_backend(&resolver::Universe { available, installed:installed.clone() }, &requests).map_err(|e| e.message())?
    };
    for p in reinstall {
        if !planned.iter().any(|q| q.name == p.name) { planned.push(p); }
    }
    if let Some(file) = &local {
        if !planned.iter().any(|p| p.name == file.package.name) { planned.push(file.package.clone()); }
    }
    if planned.is_empty() { if output { println!("Nothing to do."); } return Ok(()); }
    let mut files = Vec::with_capacity(planned.len());
    let mut local = local;
    for p in resolver::order_packages(&planned) {
        if installed.iter().any(|old| old.name == p.name && resolver::compare_versions(&p.version,&old.version).is_lt()) {
            return Err(format!("Refusing an implicit downgrade of {}",p.name));
        }
        if local.as_ref().is_some_and(|f| f.package.name == p.name && f.package.version == p.version) {
            files.push(local.take().unwrap());
        } else { files.push(repo_download(p,&repos)?); }
    }
    if output {
        println!("Plan: {} package(s)",files.len());
        for f in &files {
            let p=&f.package;
            let old = installed.iter().find(|old| old.name==p.name);
            let action = match old { Some(v) if v.version != p.version => format!("upgrade {} ->",v.version), Some(_) => "reinstall".into(), None => "install".into() };
            let kind = if old.is_none() && !explicitly_requested.contains(&p.name) { " (extra dependency)" } else { "" };
            println!("  {action} {} {}{kind}",p.name,p.version);
        }
        println!("Download size: {}", format_total(files.iter().map(|f| match f.source { Source::Local(_) => Some(0), _ => f.size })));
        println!("Installed size: {}",format_total(files.iter().map(|f| f.installed_size)));
    }
    if !approved(&o) { return Ok(()); }
    let _target_lock = lock_target(root)?;
    if all_records(root) != records { return Err("Installed packages changed while planning; run the command again".into()); }
    let cache = Cache::open(root)?;
    // No package DB, payload, hook, history or signed-index marker is written
    // until the entire set of archives has downloaded and verified.
    download_all(&files, &cache.dir, output)?;
    let snapshot = cache.stage()?;
    let mut staged = Vec::with_capacity(files.len());
    for (i,f) in files.iter().enumerate() {
        let dest = snapshot.0.join(format!("{i}.spkg"));
        fs::hard_link(cache.archive(&f.checksum), &dest).map_err(|e| format!("Cannot stage {}: {e}",f.package.name))?;
        if !checksum_ok(&dest,&f.checksum) { return Err(format!("Invalid checksum for {}",f.package.name)); }
        // Reject malformed outer containers before the first payload or hook.
        let members = Command::new("tar").arg("-tf").arg(&dest).output().map_err(|e| e.to_string())?;
        let mut names: Vec<_> = members.stdout.split(|b| *b == b'\n').filter(|s| !s.is_empty()).collect();
        names.sort_unstable();
        if !members.status.success() || names != [b"control.tar.xz".as_slice(), b"data.tar.xz".as_slice()] {
            return Err(format!("Invalid archive for {}", f.package.name));
        }
        let Some(meta) = archive_control(&dest) else { return Err(format!("Invalid archive for {}",f.package.name)); };
        if meta.name != f.package.name || meta.version != f.package.version
            || resolver::parse_depends(&meta.depends) != f.package.depends
            || resolver::parse_provides(&meta.provides) != f.package.provides
            || resolver::parse_conflicts(&meta.conflicts) != f.package.conflicts {
            return Err(format!("Archive metadata disagrees with the plan for {} {}",f.package.name,f.package.version));
        }
        staged.push(dest);
    }
    let mut progress = Progress::new("Installing",files.len(),output);
    for (i,(f,path)) in files.iter().zip(&staged).enumerate() {
        let p = &f.package;
        progress.show(i,&p.name);
        let path = path.to_str().ok_or("Cache path is not UTF-8")?;
        if !install_spkg_file(path, root, &snapshot.0.join(format!("unpack-{i}"))) {
            return Err(format!("Installation failed for {} (installation stage may have made changes)",p.name));
        }
        if let Some(old) = records.iter().find(|r| r.name==p.name) {
            prune_dropped_files(root,&p.name,&old.files);
        }
        if mode == Mode::Install && explicitly_requested.contains(&p.name) {
            set_auto_mark(root,&p.name,false);
        } else if !present.contains(p.name.as_str()) {
            // A named virtual package may be satisfied by a differently named package.
            let manual = explicitly_requested.iter().any(|n| p.satisfies(&resolver::Dep { name:n.clone(), constraint:None }));
            set_auto_mark(root,&p.name,!manual);
        }
    }
    progress.finish();
    commit_rollback_markers(&repos);
    let detail = files.iter().map(|f|format!("{} {}",f.package.name,f.package.version)).collect::<Vec<_>>().join(", ");
    log_history(root, match mode { Mode::Install=>"install",Mode::Upgrade=>"upgrade",Mode::Reinstall=>"reinstall" }, &detail);
    Ok(())
}

fn lock_target(root: &str) -> Result<fs::File,String> {
    let dir = Path::new(root);
    // SPK_ROOT may name a fresh directory, but it must not be created before
    // downloads verify. In that case the existing parent is the lock target.
    let lock_path = if dir.is_dir() { dir } else { dir.parent().ok_or("Invalid target root")? };
    let lock=fs::File::open(lock_path).map_err(|e|format!("Cannot open target lock: {e}"))?;
    lock.try_lock().map_err(|e|format!("Cannot lock transaction target: {e}"))?;
    Ok(lock)
}

struct Cache { dir: PathBuf, _lock: fs::File }
struct Stage(PathBuf);
impl Drop for Stage { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

pub(super) fn cache_path(root: &str) -> PathBuf {
    env::var_os("SPK_CACHE_DIR").map(PathBuf::from).unwrap_or_else(|| Path::new(root).join("var/cache/spk/archives"))
}

impl Cache {
    fn open(root: &str) -> Result<Self,String> { Self::with_lock(root,false) }
    fn with_lock(root: &str, exclusive: bool) -> Result<Self,String> {
        let dir = cache_path(root);
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| format!("Cannot create cache {}: {e}; run spk as root for system transactions",dir.display()))?;
        let meta = fs::symlink_metadata(&dir).map_err(|e|e.to_string())?;
        let uid = Command::new("id").arg("-u").output().ok().filter(|r|r.status.success())
            .and_then(|r|String::from_utf8(r.stdout).ok()).and_then(|s|s.trim().parse::<u32>().ok());
        if !meta.is_dir() || uid != Some(meta.uid()) || meta.mode() & 0o077 != 0 {
            return Err(format!("Cache {} must be an owner-only directory owned by the current user",dir.display()));
        }
        let lock = fs::File::open(&dir).map_err(|e|e.to_string())?;
        // flock works on a directory descriptor without a writable lock file.
        if exclusive { lock.try_lock().map_err(|e| format!("Cache is in use: {e}"))?; }
        else { lock.lock_shared().map_err(|e|e.to_string())?; }
        Ok(Self { dir, _lock:lock })
    }
    fn archive(&self, hash:&str)->PathBuf { self.dir.join(format!("{hash}.spkg")) }
    fn stage(&self) -> Result<Stage,String> {
        make_private_dir(&self.dir, "transaction")
            .map(Stage)
            .map_err(|e| format!("Cannot create private transaction staging directory in {}: {e}", self.dir.display()))
    }
}

/// Create `<parent>/<prefix>.<random>` with mode 0700, retrying on collisions.
/// Done in-process: the base image does not necessarily ship `mktemp`.
fn make_private_dir(parent: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let mut last = None;
    for _ in 0..64 {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{prefix}.{:08x}", (nanos as u64) ^ ((std::process::id() as u64) << 12) ^ ((n as u64) << 4)));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free staging directory name")))
}

#[cfg(test)]
mod stage_tests {
    use super::*;

    #[test]
    fn private_dir_is_created_without_external_commands_and_is_owner_only() {
        let base = std::env::temp_dir().join(format!("spk-stage-test-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let a = make_private_dir(&base, "transaction").unwrap();
        let b = make_private_dir(&base, "transaction").unwrap();
        assert_ne!(a, b);
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("transaction."));
        assert_eq!(fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_parent_is_reported_not_swallowed() {
        let missing = std::env::temp_dir().join(format!("spk-no-such-{}/x", std::process::id()));
        assert!(make_private_dir(&missing, "transaction").is_err());
    }
}

pub(super) fn clean_cache(root: &str) -> Result<usize,String> {
    if !cache_path(root).exists() { return Ok(0); }
    let cache=Cache::with_lock(root,true)?;
    let mut n=0;
    for e in fs::read_dir(&cache.dir).map_err(|e| e.to_string())? {
        let e=e.map_err(|e|e.to_string())?;
        let filename=e.file_name();
        if let Some(hash)=filename.to_str().and_then(|n|n.strip_suffix(".part")) {
            if hash.len()==64 && hash.bytes().all(|b|b.is_ascii_hexdigit()) {
                fs::remove_file(e.path()).map_err(|e|e.to_string())?;
                n+=1;
            }
        }
    }
    Ok(n)
}

fn checksum_ok(path: &Path, expected: &str) -> bool {
    path.to_str().and_then(sha256_of_file).is_some_and(|s|s.eq_ignore_ascii_case(expected))
}

fn cached_download(f:&Download, dir:&Path)->Result<(),String> {
    let ready=dir.join(format!("{}.spkg",f.checksum));
    let part=dir.join(format!("{}.part",f.checksum));
    let lockpath=dir.join(format!("{}.lock",f.checksum));
    let lock=fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lockpath).map_err(|e|e.to_string())?;
    lock.lock().map_err(|e|e.to_string())?;
    if ready.exists() {
        if checksum_ok(&ready,&f.checksum) { return Ok(()); }
        fs::remove_file(&ready).map_err(|e|e.to_string())?;
    }
    match &f.source {
        Source::Local(path)=>{ fs::copy(path,&part).map_err(|e|e.to_string())?; }
        Source::Repo(url)=>{
            let curl = |resume| {
                let mut cmd=Command::new("curl");
                cmd.args(["--disable","--globoff","--fail","--silent","--location","--connect-timeout","15","--max-time","300"]);
                if resume { cmd.args(["--continue-at","-"]); }
                cmd.arg("--output").arg(&part).arg("--url").arg(url).status()
            };
            let resumed=fs::metadata(&part).is_ok_and(|m|m.len()>0);
            if !checksum_ok(&part,&f.checksum) {
                let r=curl(resumed).map_err(|e|e.to_string())?;
                if resumed && (matches!(r.code(),Some(33|36)) || (r.success() && !checksum_ok(&part,&f.checksum))) {
                    fs::remove_file(&part).map_err(|e|e.to_string())?;
                    if !curl(false).map_err(|e|e.to_string())?.success() { return Err("download failed".into()); }
                } else if !r.success() { return Err(format!("download failed ({r})")); }
            }
        }
    }
    if !checksum_ok(&part,&f.checksum) {
        let _=fs::remove_file(&part);
        return Err("SHA-256 checksum mismatch".into());
    }
    fs::set_permissions(&part,fs::Permissions::from_mode(0o600)).map_err(|e|e.to_string())?;
    fs::rename(&part,&ready).map_err(|e|e.to_string())?;
    Ok(())
}

fn download_all(files:&[Download],dir:&Path,output:bool)->Result<(),String> {
    let next=AtomicUsize::new(0);
    let (tx,rx)=mpsc::channel();
    let mut progress=Progress::new("Downloading",files.len(),output);
    progress.show(0,"packages (0 KiB/s)");
    let start=Instant::now();
    let mut done=0;
    let mut errors=Vec::new();
    std::thread::scope(|scope| {
        for _ in 0..files.len().min(6) {
            let tx=tx.clone(); let next=&next;
            scope.spawn(move || loop {
                let i=next.fetch_add(1,Ordering::Relaxed);
                let Some(f)=files.get(i) else { break };
                let result=cached_download(f,dir);
                if tx.send((i,result)).is_err() { break; }
            });
        }
        drop(tx);
        let sizes = || files.iter().map(|f| {
            fs::metadata(dir.join(format!("{}.part",f.checksum))).or_else(|_|fs::metadata(dir.join(format!("{}.spkg",f.checksum)))).map_or(0,|m|m.len())
        }).sum::<u64>();
        let initial=sizes();
        loop {
            let subject=match rx.recv_timeout(Duration::from_millis(125)) {
                Ok((i,res))=>{ done+=1; if let Err(e)=res {errors.push(format!("{}: {e}",files[i].package.name));} &files[i].package.name },
                Err(mpsc::RecvTimeoutError::Timeout) if progress.tty => "packages",
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected)=>break,
            };
            let speed=(sizes().saturating_sub(initial) as f64/start.elapsed().as_secs_f64().max(0.001)/1024.0) as u64;
            progress.show(done,&format!("{subject} ({speed} KiB/s)"));
        }
    });
    progress.finish();
    if errors.is_empty() {Ok(())} else {Err(format!("Download stage failed; nothing installed:\n  {}",errors.join("\n  ")))}
}

struct Progress { label: &'static str, total: usize, tty: bool, output: bool, shown: bool, width: usize }
impl Progress {
    fn new(label: &'static str, total: usize, output: bool) -> Self {
        let tty = output && terminal() && env::var("TERM").as_deref() != Ok("dumb");
        let width = tty.then(|| Command::new("stty").arg("size").stdin(Stdio::inherit()).output())
            .and_then(Result::ok).filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<usize>().ok())
            .filter(|width| *width > 0).unwrap_or(80);
        Self { label, total, tty, output, shown: false, width }
    }
    fn show(&mut self,n:usize,name:&str) {
        if !self.output {return;}
        let percent=n.saturating_mul(100)/self.total.max(1);
        if self.tty {
            let fill=percent*14/100;
            let line = format!("{}: [{}{}] {:3}% ({}/{}) {}", self.label,
                               "#".repeat(fill), "-".repeat(14-fill), percent, n, self.total, name);
            let line: String = line.chars().take(self.width.saturating_sub(1)).collect();
            print!("\r\x1b[2K{line}");
            let _=std::io::stdout().flush();
        } else { println!("{}: ({}/{}) {}",self.label,n,self.total,name); }
        self.shown=true;
    }
    fn finish(&mut self) {
        if self.label!="Downloading" && self.shown {self.show(self.total,"done");}
        self.end_line();
    }
    fn end_line(&mut self) { if self.tty && self.shown {println!();} self.shown=false; }
}
impl Drop for Progress {fn drop(&mut self){self.end_line();}}

pub(super) fn remove(o: Options) -> Result<(),String> {
    require_consent(&o)?;
    if o.names.is_empty() {return Err("Specify at least one package".into());}
    let root=target_root();
    let all=all_records(root);
    let gone:BTreeSet<_>=o.names.iter().map(String::as_str).collect();
    let unknown:Vec<_>=gone.iter().copied().filter(|n|!valid_name(n)||!all.iter().any(|p|p.name==*n)).collect();
    if !unknown.is_empty(){return Err(format!("Unknown or not installed packages: {}", unknown.join(", ")));}
    let packages:Vec<_>=all.iter().map(|p|resolver::Pkg::new(&p.name,&p.version,&p.depends,&p.provides,&p.conflicts)).collect();
    let mut blockers=Vec::new();
    for p in &packages {
        if gone.contains(p.name.as_str()){continue;}
        for group in &p.depends {
            let matches = |q: &resolver::Pkg| group.iter().any(|d|q.satisfies(d));
            let removed:Vec<_>=packages.iter().filter(|q|gone.contains(q.name.as_str())&&matches(q)).map(|q|q.name.as_str()).collect();
            if !removed.is_empty()&&!packages.iter().any(|q|!gone.contains(q.name.as_str())&&matches(q)){
                blockers.push(format!("{} still requires {}",p.name,removed.join(" or ")));
            }
        }
    }
    if !blockers.is_empty(){
        if !o.force{return Err(format!("Cannot remove requested packages: {}",blockers.join("; ")));}
        println!("Warning (--force): {}",blockers.join("; "));
    }
    let mut order=resolver::order_packages(&packages.into_iter().filter(|p|gone.contains(p.name.as_str())).collect::<Vec<_>>());
    order.reverse();
    let retained:BTreeSet<_>=all.iter().filter(|p|!gone.contains(p.name.as_str())).flat_map(|p|p.files.iter().map(String::as_str)).collect();
    let owned:BTreeSet<_>=all.iter().filter(|p|gone.contains(p.name.as_str())).flat_map(|p|p.files.iter().map(String::as_str)).filter(|f|!retained.contains(f)).collect();
    let size=owned.iter().filter_map(|f|fs::symlink_metadata(Path::new(root).join(f)).ok()).map(|m|m.len()).sum::<u64>();
    println!("Plan: remove {} package(s)",order.len());
    for p in &order {println!("  remove {} {}",p.name,p.version);}
    println!("Download size: 0 B\nInstalled size: {size} B of owned files to remove");
    if !approved(&o){return Ok(());}
    let _target_lock = lock_target(root)?;
    if all_records(root) != all { return Err("Installed packages changed while planning; run the command again".into()); }
    let mut progress=Progress::new("Removing",order.len(),true);
    for (i,p) in order.iter().enumerate(){progress.show(i,&p.name);remove_one(&p.name,root)?;}
    progress.finish();
    Ok(())
}
