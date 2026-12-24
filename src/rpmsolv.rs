//! RPM mode of libsolv for spk 2.7.
//!
//! Loads RPM repository metadata (`primary.xml` and, optionally, `filelists.xml`, plain or compressed:
//! gzip, zstd, xz, zchunk) and the installed RPM database, solves install, erase and upgrade requests,
//! and reports the transaction together with what is needed to download each package.
//!
//! Hand-written FFI on purpose, like the rest of spk: no crate dependencies. All
//! version comparison, rich dependency handling, obsoletes and weak dependencies are libsolv's, in its RPM
//! mode, so spk and `rpm` agree.

// The libsolv declarations here deliberately duplicate the ones in the 2.6 backend (own opaque types);
// the old backend goes away with .spkg support. The module is still being wired in.
#![allow(clashing_extern_declarations, dead_code)]

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

type Id = c_int;

#[repr(C)]
struct Queue {
    elements: *mut Id,
    count: c_int,
    alloc: *mut Id,
    left: c_int,
}

#[repr(C)]
struct Pool {
    _opaque: [u8; 0],
}

/// Public prefix of libsolv's `struct s_Repo` (repo.h), enough to read the solvable range and set the priority.
#[repr(C)]
struct Repo {
    name: *const c_char,
    repoid: Id,
    appdata: *mut c_void,
    pool: *mut Pool,
    start: c_int,
    end: c_int,
    nsolvables: c_int,
    disabled: c_int,
    priority: c_int,
    subpriority: c_int,
}

#[repr(C)]
struct Solver {
    _opaque: [u8; 0],
}

/// Public prefix of libsolv's `struct s_Transaction` (transaction.h).
#[repr(C)]
struct Transaction {
    pool: *mut Pool,
    steps: Queue,
}

const DISTTYPE_RPM: c_int = 0;
const SOLVER_SOLVABLE_NAME: Id = 0x02;
const SOLVER_SOLVABLE_PROVIDES: Id = 0x03;
const SOLVER_SOLVABLE_ALL: Id = 0x06;
const SOLVER_SOLVABLE: Id = 0x01;
const SOLVER_BLACKLIST: Id = 0x0e00;
const SOLVER_MULTIVERSION: Id = 0x0500;
const SOLVER_INSTALL: Id = 0x0100;
const SOLVER_ERASE: Id = 0x0200;
const SOLVER_UPDATE: Id = 0x0300;
const SOLVER_DISTUPGRADE: Id = 0x0700;
const SOLVER_FLAG_ALLOW_DOWNGRADE: c_int = 1;
const SOLVER_FLAG_ALLOW_ARCHCHANGE: c_int = 2;
const SOLVER_FLAG_ALLOW_VENDORCHANGE: c_int = 3;
const SOLVER_FLAG_ALLOW_UNINSTALL: c_int = 4;

static ALLOW_ERASING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static BANNED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Builds withdrawn by an `evert` marker: hidden from the solver (see evert.rs).
pub fn set_banned(list: Vec<String>) {
    *BANNED.lock().unwrap() = list;
}

/// `--allowerasing`: let the solver remove installed packages to resolve a conflict.
pub fn set_allow_erasing(on: bool) {
    ALLOW_ERASING.store(on, std::sync::atomic::Ordering::Relaxed);
}
const REPO_EXTEND_SOLVABLES: c_int = 1 << 4;
const REPO_USE_ROOTDIR: c_int = 1 << 5;
const TESTCASE_RESULT_PROBLEMS: c_int = 1 << 1;
const SOLVER_TRANSACTION_SHOW_ACTIVE: c_int = 1 << 0;
const SOLVER_TRANSACTION_SHOW_OBSOLETES: c_int = 1 << 2;

#[link(name = "solv")]
extern "C" {
    fn pool_create() -> *mut Pool;
    fn pool_free(pool: *mut Pool);
    fn pool_setdisttype(pool: *mut Pool, disttype: c_int) -> c_int;
    fn pool_set_rootdir(pool: *mut Pool, rootdir: *const c_char);
    fn pool_setarch(pool: *mut Pool, arch: *const c_char);
    fn pool_set_installed(pool: *mut Pool, repo: *mut Repo);
    fn pool_createwhatprovides(pool: *mut Pool);
    fn pool_str2id(pool: *mut Pool, s: *const c_char, create: c_int) -> Id;
    fn pool_evrcmp_str(pool: *mut Pool, evr1: *const c_char, evr2: *const c_char, mode: c_int) -> c_int;
    fn pool_lookup_str(pool: *mut Pool, entry: Id, keyname: Id) -> *const c_char;
    fn pool_lookup_num(pool: *mut Pool, entry: Id, keyname: Id, notfound: u64) -> u64;
    fn pool_lookup_checksum(pool: *mut Pool, entry: Id, keyname: Id, typep: *mut Id) -> *const c_char;
    fn repo_create(pool: *mut Pool, name: *const c_char) -> *mut Repo;
    fn solver_create(pool: *mut Pool) -> *mut Solver;
    fn solver_free(solv: *mut Solver);
    fn solver_set_flag(solv: *mut Solver, flag: c_int, value: c_int) -> c_int;
    fn solver_solve(solv: *mut Solver, job: *mut Queue) -> c_int;
    fn solver_create_transaction(solv: *mut Solver) -> *mut Transaction;
    fn transaction_order(trans: *mut Transaction, flags: c_int);
    fn transaction_type(trans: *mut Transaction, p: Id, mode: c_int) -> c_int;
    fn transaction_free(trans: *mut Transaction);
    fn queue_init(q: *mut Queue);
    fn queue_free(q: *mut Queue);
    fn queue_insert2(q: *mut Queue, pos: c_int, id1: Id, id2: Id);
    fn solv_chksum_type2str(t: Id) -> *const c_char;
    fn pool_lookup_idarray(pool: *mut Pool, entry: Id, keyname: Id, q: *mut Queue) -> c_int;
    fn pool_dep2str(pool: *mut Pool, id: Id) -> *const c_char;
}

#[link(name = "solvext")]
extern "C" {
    fn repo_add_rpmmd(repo: *mut Repo, fp: *mut c_void, language: *const c_char, flags: c_int) -> c_int;
    fn repo_add_rpmdb(repo: *mut Repo, reference: *mut Repo, flags: c_int) -> c_int;
    fn solv_xfopen(name: *const c_char, mode: *const c_char) -> *mut c_void;
    fn testcase_str2dep(pool: *mut Pool, s: *const c_char) -> Id;
    fn testcase_solverresult(solv: *mut Solver, flags: c_int) -> *mut c_char;
}

extern "C" {
    fn fclose(fp: *mut c_void) -> c_int;
    fn free(p: *mut c_void);
}

/// One RPM repository: where its metadata lives on disk (already downloaded and verified by the caller)
/// and the base URL its package locations are relative to.
#[derive(Clone, Debug)]
pub struct RepoSource {
    pub name: String,
    pub baseurl: String,
    pub primary: String,
    pub filelists: Option<String>,
    /// libsolv priority: when several repositories offer a package, the higher number wins.
    pub priority: i32,
    /// The verified `evert` marker of the repository, when it publishes one (see evert.rs).
    pub evert: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Install,
    Upgrade,
    Downgrade,
    Reinstall,
    Erase,
}

impl Action {
    pub fn word(&self) -> &'static str {
        match self {
            Action::Install => "install",
            Action::Upgrade => "upgrade",
            Action::Downgrade => "downgrade",
            Action::Reinstall => "reinstall",
            Action::Erase => "erase",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Request {
    Install(Vec<String>),
    Erase(Vec<String>),
    Update(Vec<String>),
    UpgradeAll,
    /// Make the named packages (all when empty) match the repositories exactly, downgrading where the
    /// repositories offer an older version (dnf distro-sync).
    DistroSync(Vec<String>),
    /// Move the named packages to the next older version the repositories offer.
    Downgrade(Vec<String>),
}

/// One step of a solved transaction, in a safe install order.
#[derive(Clone, Debug)]
pub struct Step {
    pub action: Action,
    pub name: String,
    pub rpmevr: String,
    pub arch: String,
    /// The repository the package comes from; empty for erases.
    pub repo: String,
    pub baseurl: String,
    /// Path of the .rpm relative to the repository base URL.
    pub location: String,
    /// (algorithm, lowercase hex) of the package file, when the metadata has one.
    pub checksum: Option<(String, String)>,
    pub download_size: u64,
    pub install_size: u64,
    /// Installed next to other versions rather than replacing them (kernels).
    pub installonly: bool,
}

impl Step {
    pub fn nevra(&self) -> String {
        format!("{}-{}.{}", self.name, self.rpmevr, self.arch)
    }
    pub fn url(&self) -> String {
        format!("{}/{}", self.baseurl.trim_end_matches('/'), self.location)
    }
}

fn cstr(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| format!("'{s}' contains a NUL byte"))
}

unsafe fn lookup(pool: *mut Pool, id: Id, key: &str) -> Option<String> {
    let k = pool_str2id(pool, cstr(key).ok()?.as_ptr(), 0);
    if k == 0 {
        return None;
    }
    let p = pool_lookup_str(pool, id, k);
    if p.is_null() {
        None
    } else {
        Some(CStr::from_ptr(p).to_string_lossy().into_owned())
    }
}

/// Whether the package's name or one of its provides is on the install-only list.
unsafe fn is_installonly(pool: *mut Pool, id: Id, names: &[String]) -> bool {
    if lookup(pool, id, "solvable:name").is_some_and(|n| names.contains(&n)) {
        return true;
    }
    let key = pool_str2id(pool, c"solvable:provides".as_ptr(), 0);
    let mut q = Queue { elements: std::ptr::null_mut(), count: 0, alloc: std::ptr::null_mut(), left: 0 };
    queue_init(&mut q);
    pool_lookup_idarray(pool, id, key, &mut q);
    let found = (0..q.count.max(0) as usize).any(|i| {
        let dep = pool_dep2str(pool, *q.elements.add(i));
        !dep.is_null() && CStr::from_ptr(dep).to_str().is_ok_and(|d| names.iter().any(|n| n == d.split(' ').next().unwrap_or(d)))
    });
    queue_free(&mut q);
    found
}

unsafe fn load_file(pool: *mut Pool, repo: *mut Repo, path: &str, language: *const c_char, flags: c_int) -> Result<(), String> {
    let _ = pool;
    let c = cstr(path)?;
    let fp = solv_xfopen(c.as_ptr(), c"r".as_ptr());
    if fp.is_null() {
        return Err(format!("cannot open repository metadata {path}"));
    }
    let rc = repo_add_rpmmd(repo, fp, language, flags);
    fclose(fp);
    if rc != 0 {
        return Err(format!("cannot read repository metadata {path}"));
    }
    Ok(())
}

fn util_join(root: &str, path: &str) -> String {
    format!("{}/{}", root.trim_end_matches('/'), path.trim_start_matches('/'))
}

type Loaded =(*mut Pool, Vec<(c_int, c_int, usize)>, Option<(c_int, c_int)>);

/// libsolv looks in `/var/lib/rpm` whenever that directory exists. A freshly built root can have it empty, with
/// the database in `/usr/lib/sysimage/rpm` and the usual symlink not yet made: make it.
fn link_rpmdb(root: &str) {
    let old = crate::util::under(root, "/var/lib/rpm");
    let new = crate::util::under(root, "/usr/lib/sysimage/rpm");
    let empty_dir = std::fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir()) && std::fs::read_dir(&old).is_ok_and(|mut d| d.next().is_none());
    let has_db = ["rpmdb.sqlite", "Packages.db", "Packages"].iter().any(|f| new.join(f).exists());
    if empty_dir && has_db && std::fs::remove_dir(&old).is_ok() {
        let _ = std::os::unix::fs::symlink("../../usr/lib/sysimage/rpm", &old);
    }
}

/// Create a pool holding the installed database (when asked) and every repository. Returns the pool, the
/// solvable-id range of each repository, and the range of the installed repository.
unsafe fn load_pool(root: &str, read_installed: bool, arch: &str, repos: &[RepoSource]) -> Result<Loaded, String> {
    let pool = pool_create();
    pool_setdisttype(pool, DISTTYPE_RPM);
    pool_setarch(pool, cstr(arch)?.as_ptr());
    let mut inst = None;
    if read_installed {
        let installed = repo_create(pool, c"@System".as_ptr());
        // REPO_USE_ROOTDIR makes libsolv read the database of the pool's root instead of the running system's.
        pool_set_rootdir(pool, cstr(root)?.as_ptr());
        link_rpmdb(root);
        // A root without an RPM database simply has nothing installed yet; one that has packages must be readable.
        let rc = repo_add_rpmdb(installed, std::ptr::null_mut(), REPO_USE_ROOTDIR);
        if rc != 0 && !crate::exec::installed(root)?.is_empty() {
            pool_free(pool);
            return Err(format!("cannot read the RPM database under {root}, although rpm lists installed packages; refusing to continue"));
        }
        if std::env::var("SPK_DEBUG").is_ok() {
            eprintln!("spk: read RPM database under {root}: rc={rc}, {} installed package(s)", (*installed).nsolvables);
        }
        pool_set_installed(pool, installed);
        inst = Some(((*installed).start, (*installed).end));
    }
    let mut ranges: Vec<(c_int, c_int, usize)> = Vec::new();
    for (i, r) in repos.iter().enumerate() {
        let repo = repo_create(pool, cstr(&r.name)?.as_ptr());
        (*repo).priority = r.priority;
        if let Err(e) = load_file(pool, repo, &r.primary, std::ptr::null(), 0) {
            pool_free(pool);
            return Err(e);
        }
        if let Some(fl) = &r.filelists {
            if let Err(e) = load_file(pool, repo, fl, c"FL".as_ptr(), REPO_EXTEND_SOLVABLES) {
                pool_free(pool);
                return Err(e);
            }
        }
        ranges.push(((*repo).start, (*repo).end, i));
    }
    pool_createwhatprovides(pool);
    Ok((pool, ranges, inst))
}

/// A package as the query commands show it.
#[derive(Clone, Debug)]
pub struct Pkg {
    pub name: String,
    pub rpmevr: String,
    pub arch: String,
    pub repo: String,
    pub installed: bool,
    pub summary: String,
    pub description: String,
    pub url: String,
    pub license: String,
    pub download_size: u64,
    pub install_size: u64,
}

/// Every package of the installed database (when asked) and the repositories.
pub fn query(root: &str, read_installed: bool, arch: &str, repos: &[RepoSource]) -> Result<Vec<Pkg>, String> {
    // Nothing shown here comes from the file lists, and they are most of the metadata: only the solver needs them.
    let repos: Vec<RepoSource> = repos.iter().map(|r| RepoSource { filelists: None, ..r.clone() }).collect();
    unsafe {
        let (pool, ranges, inst) = load_pool(root, read_installed, arch, &repos)?;
        let key = |k: &str| pool_str2id(pool, cstr(k).unwrap().as_ptr(), 0);
        let mut out = Vec::new();
        let mut spans: Vec<(c_int, c_int, String, bool)> = ranges.iter().map(|(s, e, i)| (*s, *e, repos[*i].name.clone(), false)).collect();
        if let Some((s, e)) = inst {
            spans.push((s, e, "@System".to_string(), true));
        }
        for (s, e, repo, installed) in spans {
            for id in s..e {
                let name = match lookup(pool, id, "solvable:name") {
                    Some(n) if !n.is_empty() => n,
                    _ => continue,
                };
                if installed && name == "gpg-pubkey" {
                    continue;
                }
                out.push(Pkg {
                    name,
                    rpmevr: lookup(pool, id, "solvable:evr").unwrap_or_default(),
                    arch: lookup(pool, id, "solvable:arch").unwrap_or_default(),
                    repo: repo.clone(),
                    installed,
                    summary: lookup(pool, id, "solvable:summary").unwrap_or_default(),
                    description: lookup(pool, id, "solvable:description").unwrap_or_default(),
                    url: lookup(pool, id, "solvable:url").unwrap_or_default(),
                    license: lookup(pool, id, "solvable:license").unwrap_or_default(),
                    download_size: pool_lookup_num(pool, id, key("solvable:downloadsize"), 0),
                    install_size: pool_lookup_num(pool, id, key("solvable:installsize"), 0),
                });
            }
        }
        pool_free(pool);
        Ok(out)
    }
}

/// Every (name, rpmevr, id) of the repositories (`installed` false) or of the installed database (true).
unsafe fn solvables(pool: *mut Pool, spans: &[(c_int, c_int)]) -> Vec<(String, String, Id)> {
    let mut out = Vec::new();
    for (s, e) in spans {
        for id in *s..*e {
            if let Some(n) = lookup(pool, id, "solvable:name").filter(|n| !n.is_empty()) {
                out.push((n, lookup(pool, id, "solvable:evr").unwrap_or_default(), id));
            }
        }
    }
    out
}

/// Turn what the user typed into a libsolv dependency: a name, a capability, or `name-version[-release]`.
/// The second value says that a version was named (so an older package may be wanted).
unsafe fn resolve_spec(pool: *mut Pool, available: &std::collections::HashSet<String>, token: &str) -> Result<(Id, bool), String> {
    let plain = !token.contains(['(', '/', ' ', '=', '<', '>']);
    if plain && !available.contains(token) {
        // name-version or name-version-release: try the split points from the right
        for (i, _) in token.match_indices('-').collect::<Vec<_>>().into_iter().rev() {
            let (name, ver) = (&token[..i], &token[i + 1..]);
            if available.contains(name) {
                let dep = format!("{name} = {ver}");
                return Ok((testcase_str2dep(pool, cstr(&dep)?.as_ptr()), true));
            }
        }
    }
    Ok((testcase_str2dep(pool, cstr(token)?.as_ptr()), false))
}

/// Keep at most `installonly_limit` versions of each install-only package that gets a new one: remove the oldest,
/// never the running kernel.
unsafe fn trim_installonly(pool: *mut Pool, start: c_int, end: c_int, root: &str, policy: &crate::installonly::Policy, out: &mut Vec<Step>) {
    let mut names: Vec<String> = out.iter().filter(|s| s.installonly && s.action != Action::Erase).map(|s| s.name.clone()).collect();
    names.sort();
    names.dedup();
    for name in names {
        let adding = out.iter().filter(|s| s.name == name && s.action == Action::Install).count();
        let removing: Vec<String> = out.iter().filter(|s| s.name == name && s.action == Action::Erase).map(|s| s.nevra()).collect();
        let mut kept: Vec<(String, String)> = solvables(pool, &[(start, end)])
            .into_iter()
            .filter(|(n, _, _)| *n == name)
            .map(|(_, v, id)| (v, lookup(pool, id, "solvable:arch").unwrap_or_default()))
            .filter(|(v, a)| !removing.contains(&format!("{name}-{v}.{a}")))
            .collect();
        kept.sort_by(|a, b| crate::util::rpmevr_cmp(&a.0, &b.0));
        let mut excess = (kept.len() + adding).saturating_sub(policy.limit);
        for (rpmevr, arch) in kept {
            if excess == 0 {
                break;
            }
            if crate::installonly::is_running(root, &name, &rpmevr, &arch) {
                continue;
            }
            out.push(Step { action: Action::Erase, name: name.clone(), rpmevr, arch, repo: String::new(), baseurl: String::new(), location: String::new(), checksum: None, download_size: 0, install_size: 0, installonly: true });
            excess -= 1;
        }
    }
}

/// Solve `request` against `repos` and the RPM database under `root` (when `read_installed`), for `arch`.
pub fn plan(root: &str, read_installed: bool, arch: &str, repos: &[RepoSource], request: &Request) -> Result<Vec<Step>, String> {
    unsafe {
        let (pool, ranges, inst) = load_pool(root, read_installed, arch, repos)?;
        let repo_spans: Vec<(c_int, c_int)> = ranges.iter().map(|(s, e, _)| (*s, *e)).collect();
        let available: std::collections::HashSet<String> = solvables(pool, &repo_spans).into_iter().map(|(n, _, _)| n).collect();
        let mut allow_downgrade = false;

        let mut job = Queue { elements: std::ptr::null_mut(), count: 0, alloc: std::ptr::null_mut(), left: 0 };
        queue_init(&mut job);
        let policy = crate::installonly::policy(root);
        for n in &policy.names {
            let id = pool_str2id(pool, cstr(n)?.as_ptr(), 1);
            queue_insert2(&mut job, job.count, SOLVER_MULTIVERSION | SOLVER_SOLVABLE_PROVIDES, id);
        }
        match request {
            Request::Install(names) => {
                for n in names {
                    let (id, versioned) = resolve_spec(pool, &available, n)?;
                    allow_downgrade |= versioned;
                    queue_insert2(&mut job, job.count, SOLVER_INSTALL | SOLVER_SOLVABLE_PROVIDES, id);
                }
            }
            Request::Erase(names) => {
                for n in names {
                    let id = pool_str2id(pool, cstr(n)?.as_ptr(), 1);
                    queue_insert2(&mut job, job.count, SOLVER_ERASE | SOLVER_SOLVABLE_NAME, id);
                }
            }
            Request::Update(names) => {
                for n in names {
                    let id = pool_str2id(pool, cstr(n)?.as_ptr(), 1);
                    queue_insert2(&mut job, job.count, SOLVER_UPDATE | SOLVER_SOLVABLE_NAME, id);
                }
            }
            Request::UpgradeAll => queue_insert2(&mut job, job.count, SOLVER_UPDATE | SOLVER_SOLVABLE_ALL, 0),
            Request::DistroSync(names) => {
                allow_downgrade = true;
                if names.is_empty() {
                    queue_insert2(&mut job, job.count, SOLVER_DISTUPGRADE | SOLVER_SOLVABLE_ALL, 0);
                }
                for n in names {
                    let id = pool_str2id(pool, cstr(n)?.as_ptr(), 1);
                    queue_insert2(&mut job, job.count, SOLVER_DISTUPGRADE | SOLVER_SOLVABLE_NAME, id);
                }
            }
            Request::Downgrade(names) => {
                allow_downgrade = true;
                let installed: Vec<(String, String, Id)> = inst.map(|(s, e)| solvables(pool, &[(s, e)])).unwrap_or_default();
                let offered = solvables(pool, &repo_spans);
                for n in names {
                    let cur = installed.iter().find(|(name, _, _)| name == n).ok_or(format!("{n} is not installed"))?;
                    let mut older: Vec<&(String, String, Id)> = offered
                        .iter()
                        .filter(|(name, rpmevr, _)| name == n && pool_evrcmp_str(pool, cstr(rpmevr).unwrap().as_ptr(), cstr(&cur.1).unwrap().as_ptr(), 0) < 0)
                        .collect();
                    older.sort_by(|a, b| pool_evrcmp_str(pool, cstr(&a.1).unwrap().as_ptr(), cstr(&b.1).unwrap().as_ptr(), 0).cmp(&0));
                    let target = older.last().ok_or(format!("no older version of {n} is available"))?;
                    let dep = format!("{n} = {}", target.1);
                    let id = testcase_str2dep(pool, cstr(&dep)?.as_ptr());
                    queue_insert2(&mut job, job.count, SOLVER_INSTALL | SOLVER_SOLVABLE_PROVIDES, id);
                }
            }
        }

        let banned = BANNED.lock().unwrap().clone();
        if !banned.is_empty() {
            let arch_of = |id: Id| lookup(pool, id, "solvable:arch").unwrap_or_default();
            for (name, rpmevr, id) in solvables(pool, &repo_spans) {
                if crate::evert::is_banned(&banned, &name, &rpmevr, &arch_of(id)) {
                    queue_insert2(&mut job, job.count, SOLVER_BLACKLIST | SOLVER_SOLVABLE, id);
                }
            }
            // An installed build that is withdrawn is not replaced by distro-sync on its own (it still matches the
            // repository entry), so ask for the best remaining version of that name, when there is one.
            if let Some((s, e)) = inst {
                let mut done: std::collections::HashSet<String> = std::collections::HashSet::new();
                for id in s..e {
                    let Some(name) = lookup(pool, id, "solvable:name").filter(|n| !n.is_empty()) else { continue };
                    let rpmevr = lookup(pool, id, "solvable:evr").unwrap_or_default();
                    if !crate::evert::is_banned(&banned, &name, &rpmevr, &arch_of(id)) || !done.insert(name.clone()) {
                        continue;
                    }
                    // Name the exact build: asking by name is already satisfied by the installed, withdrawn one.
                    let installed_arch = arch_of(id);
                    let replacement = solvables(pool, &repo_spans)
                        .into_iter()
                        .filter(|(n, v, rid)| *n == name && arch_of(*rid) == installed_arch && !crate::evert::is_banned(&banned, n, v, &installed_arch))
                        .max_by(|a, b| crate::util::rpmevr_cmp(&a.1, &b.1));
                    if let Some((_, _, rid)) = replacement {
                        allow_downgrade = true;
                        queue_insert2(&mut job, job.count, SOLVER_INSTALL | SOLVER_SOLVABLE, rid);
                    } else {
                        eprintln!("spk: warning: the installed {name}-{rpmevr} is withdrawn and the repositories offer nothing to replace it");
                    }
                }
            }
        }

        let solv = solver_create(pool);
        // Rebuilt packages may carry a different vendor string than the ones installed from elsewhere.
        solver_set_flag(solv, SOLVER_FLAG_ALLOW_VENDORCHANGE, 1);
        if allow_downgrade {
            solver_set_flag(solv, SOLVER_FLAG_ALLOW_DOWNGRADE, 1);
            solver_set_flag(solv, SOLVER_FLAG_ALLOW_ARCHCHANGE, 1);
        }
        if ALLOW_ERASING.load(std::sync::atomic::Ordering::Relaxed) {
            solver_set_flag(solv, SOLVER_FLAG_ALLOW_UNINSTALL, 1);
        }
        let problems = solver_solve(solv, &mut job);
        if problems != 0 {
            let raw = testcase_solverresult(solv, TESTCASE_RESULT_PROBLEMS);
            let text = if raw.is_null() { String::from("the request cannot be satisfied") } else { CStr::from_ptr(raw).to_string_lossy().trim().to_string() };
            if !raw.is_null() {
                free(raw as *mut c_void);
            }
            queue_free(&mut job);
            solver_free(solv);
            pool_free(pool);
            return Err(text);
        }

        let trans = solver_create_transaction(solv);
        transaction_order(trans, 0);
        let mut out: Vec<Step> = Vec::new();
        let steps = &(*trans).steps;
        for i in 0..steps.count.max(0) as usize {
            let id = *steps.elements.add(i);
            let t = transaction_type(trans, id, SOLVER_TRANSACTION_SHOW_ACTIVE | SOLVER_TRANSACTION_SHOW_OBSOLETES);
            let action = match t {
                0x10 => Action::Erase,
                0x20 | 0x25 | 0x30 => Action::Install,
                0x21 | 0x31 => Action::Reinstall,
                0x22 => Action::Downgrade,
                0x23 | 0x24 => Action::Upgrade,
                _ => continue,
            };
            let name = lookup(pool, id, "solvable:name").unwrap_or_default();
            let rpmevr = lookup(pool, id, "solvable:evr").unwrap_or_default();
            let arch = lookup(pool, id, "solvable:arch").unwrap_or_default();
            let (mut repo_name, mut baseurl) = (String::new(), String::new());
            if action != Action::Erase {
                if let Some((_, _, idx)) = ranges.iter().find(|(s, e, _)| id >= *s && id < *e) {
                    repo_name = repos[*idx].name.clone();
                    baseurl = repos[*idx].baseurl.clone();
                }
            }
            let key = |k: &str| pool_str2id(pool, cstr(k).unwrap().as_ptr(), 0);
            let checksum = {
                let mut ty: Id = 0;
                let p = pool_lookup_checksum(pool, id, key("solvable:checksum"), &mut ty);
                if p.is_null() {
                    None
                } else {
                    let tn = solv_chksum_type2str(ty);
                    let tn = if tn.is_null() { String::from("unknown") } else { CStr::from_ptr(tn).to_string_lossy().into_owned() };
                    Some((tn, CStr::from_ptr(p).to_string_lossy().to_lowercase()))
                }
            };
            // libsolv does not store the file name when it is the standard name-version-release.arch.rpm;
            // it keeps only the directory. Rebuild the location the same way solvable_lookup_location does.
            let location = if action == Action::Erase {
                String::new()
            } else {
                let file = lookup(pool, id, "solvable:mediafile")
                    .unwrap_or_else(|| format!("{}-{}.{}.rpm", name, rpmevr.split_once(':').map_or(rpmevr.as_str(), |(_, v)| v), arch));
                match lookup(pool, id, "solvable:mediadir") {
                    Some(dir) if !dir.is_empty() => format!("{dir}/{file}"),
                    _ => file,
                }
            };
            out.push(Step {
                action,
                name,
                rpmevr,
                arch,
                repo: repo_name,
                baseurl,
                location,
                checksum,
                download_size: pool_lookup_num(pool, id, key("solvable:downloadsize"), 0),
                install_size: pool_lookup_num(pool, id, key("solvable:installsize"), 0),
                installonly: is_installonly(pool, id, &policy.names),
            });
        }
        if let (Some((s, e)), true) = (inst, policy.limit > 0) {
            trim_installonly(pool, s, e, root, &policy, &mut out);
        }
        transaction_free(trans);
        queue_free(&mut job);
        solver_free(solv);
        pool_free(pool);
        Ok(out)
    }
}

/// Developer command: solve a request against local metadata files and print the transaction.
///
/// spk rpm-plan --primary FILE [--filelists FILE] [--baseurl URL] [--root DIR] [--arch ARCH]
///              [--erase | --update | --upgrade-all] [pkg...]
pub fn cmd_plan(args: &[String]) -> Result<(), String> {
    let (mut primary, mut filelists, mut baseurl, mut root) = (None, None, String::from("https://repo.example.invalid"), None);
    let mut arch = std::env::consts::ARCH.to_string();
    let (mut erase, mut update, mut all) = (false, false, false);
    let mut names: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--primary" => primary = it.next().cloned(),
            "--filelists" => filelists = it.next().cloned(),
            "--baseurl" => baseurl = it.next().cloned().unwrap_or(baseurl),
            "--root" => root = it.next().cloned(),
            "--arch" => arch = it.next().cloned().unwrap_or(arch),
            "--erase" => erase = true,
            "--update" => update = true,
            "--upgrade-all" => all = true,
            other => names.push(other.to_string()),
        }
    }
    let primary = primary.ok_or("specify --primary <primary.xml[.gz|.zst|.zck]>")?;
    let request = if all {
        Request::UpgradeAll
    } else if names.is_empty() {
        return Err("specify at least one package".to_string());
    } else if erase {
        Request::Erase(names)
    } else if update {
        Request::Update(names)
    } else {
        Request::Install(names)
    };
    let repo = RepoSource { name: "repo".to_string(), baseurl, primary, filelists, priority: 0, evert: None };
    let steps = plan(root.as_deref().unwrap_or("/"), root.is_some(), &arch, &[repo], &request)?;
    let (mut dl, mut inst) = (0u64, 0u64);
    for s in &steps {
        println!(
            "{:<9} {}  {}",
            s.action.word(),
            s.nevra(),
            s.checksum.as_ref().map(|(t, h)| format!("{t}:{h}")).unwrap_or_default()
        );
        if s.action != Action::Erase {
            dl += s.download_size;
            inst += s.install_size;
        }
    }
    println!("{} step(s); download {} MiB, installed size {} MiB", steps.len(), dl / (1 << 20), inst / (1 << 20));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn entry(name: &str, flags: &str, ver: &str) -> String {
        if flags.is_empty() {
            format!("<rpm:entry name=\"{name}\"/>")
        } else {
            format!("<rpm:entry name=\"{name}\" flags=\"{flags}\" epoch=\"0\" ver=\"{ver}\"/>")
        }
    }

    fn pkg(name: &str, ver: &str, rel: &str, requires: &[(&str, &str, &str)], provides: &[&str]) -> String {
        let req: String = requires.iter().map(|(n, f, v)| entry(n, f, v)).collect();
        let mut prov = format!("<rpm:entry name=\"{name}\" flags=\"EQ\" epoch=\"0\" ver=\"{ver}\" rel=\"{rel}\"/>");
        for p in provides {
            prov += &entry(p, "", "");
        }
        format!(
            "<package type=\"rpm\"><name>{name}</name><arch>x86_64</arch><version epoch=\"0\" ver=\"{ver}\" rel=\"{rel}\"/>\
             <checksum type=\"sha256\" pkgid=\"YES\">{}</checksum><summary>{name}</summary><description>{name}</description>\
             <packager/><url/><time file=\"1\" build=\"1\"/><size package=\"1000\" installed=\"2000\" archive=\"2000\"/>\
             <location href=\"Packages/{name}-{ver}-{rel}.x86_64.rpm\"/><format><rpm:license>MIT</rpm:license><rpm:vendor/>\
             <rpm:group/><rpm:buildhost/><rpm:sourcerpm>{name}-{ver}-{rel}.src.rpm</rpm:sourcerpm>\
             <rpm:header-range start=\"1\" end=\"2\"/><rpm:provides>{prov}</rpm:provides><rpm:requires>{req}</rpm:requires>\
             </format></package>",
            "ab".repeat(32)
        )
    }

    fn repo_file(tag: &str, pkgs: &[String]) -> String {
        let dir = std::env::temp_dir().join(format!("spk-rpmsolv-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("primary.xml");
        let mut f = std::fs::File::create(&path).unwrap();
        write!(
            f,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><metadata xmlns=\"http://linux.duke.edu/metadata/common\" \
             xmlns:rpm=\"http://linux.duke.edu/metadata/rpm\" packages=\"{}\">{}</metadata>",
            pkgs.len(),
            pkgs.concat()
        )
        .unwrap();
        path.to_string_lossy().into_owned()
    }

    fn repo(primary: String) -> RepoSource {
        RepoSource { name: "test".into(), baseurl: "https://example.invalid/repo".into(), primary, filelists: None, priority: 0, evert: None }
    }

    fn names(r: Result<Vec<Step>, String>) -> Vec<String> {
        r.expect("plan failed").into_iter().map(|s| s.name).collect()
    }

    #[test]
    fn installs_dependencies_first() {
        let p = repo_file("deps", &[pkg("app", "1.0", "1", &[("lib", "GE", "1.0")], &[]), pkg("lib", "1.2", "3", &[], &[])]);
        let r = plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["app".into()]));
        assert_eq!(names(r), vec!["lib", "app"]);
    }

    #[test]
    fn resolves_virtual_provides() {
        let p = repo_file("virt", &[pkg("app", "1", "1", &[("webclient", "", "")], &[]), pkg("browser", "1", "1", &[], &["webclient"])]);
        let r = plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["app".into()]));
        assert_eq!(names(r), vec!["browser", "app"]);
    }

    #[test]
    fn reports_download_details() {
        let p = repo_file("dl", &[pkg("lib", "1.2", "3", &[], &[])]);
        let r = plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["lib".into()])).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].rpmevr, "1.2-3");
        assert_eq!(r[0].location, "Packages/lib-1.2-3.x86_64.rpm");
        assert_eq!(r[0].url(), "https://example.invalid/repo/Packages/lib-1.2-3.x86_64.rpm");
        assert_eq!(r[0].checksum.as_ref().map(|c| c.0.as_str()), Some("sha256"));
        assert_eq!((r[0].download_size, r[0].install_size), (1000, 2000));
    }

    #[test]
    fn picks_the_newest_version() {
        let p = repo_file("newest", &[pkg("lib", "1.0", "1", &[], &[]), pkg("lib", "2.0", "1", &[], &[])]);
        let r = plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["lib".into()])).unwrap();
        assert_eq!(r[0].rpmevr, "2.0-1");
    }

    #[test]
    fn missing_dependency_is_an_error() {
        let p = repo_file("missing", &[pkg("app", "1", "1", &[("ghost", "", "")], &[])]);
        let r = plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["app".into()]));
        assert!(r.is_err());
    }

    #[test]
    fn name_version_and_name_version_release_select_a_version() {
        let p = repo_file("versions", &[pkg("lib", "1.0", "1", &[], &[]), pkg("lib", "1.1", "1", &[], &[]), pkg("my-tool", "2.0", "3", &[], &[])]);
        let one = |spec: &str| {
            plan("/", false, "x86_64", &[repo(p.clone())], &Request::Install(vec![spec.into()])).expect("plan failed").remove(0).rpmevr
        };
        assert_eq!(one("lib"), "1.1-1");
        assert_eq!(one("lib-1.0"), "1.0-1");
        assert_eq!(one("lib-1.0-1"), "1.0-1");
        // a dash in the package name must not confuse the split
        assert_eq!(one("my-tool"), "2.0-3");
        assert_eq!(one("my-tool-2.0"), "2.0-3");
    }

    #[test]
    fn several_packages_install_in_one_transaction() {
        let p = repo_file("several", &[pkg("a", "1", "1", &[("lib", "GE", "1")], &[]), pkg("b", "1", "1", &[("lib", "GE", "1")], &[]), pkg("lib", "1", "1", &[], &[])]);
        let r = names(plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["a".into(), "b".into()])));
        assert_eq!(r.len(), 3);
        assert_eq!(r.iter().filter(|n| *n == "lib").count(), 1);
    }

    #[test]
    fn one_unknown_name_fails_the_whole_request() {
        let p = repo_file("one-bad", &[pkg("a", "1", "1", &[], &[])]);
        assert!(plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["a".into(), "nothing".into()])).is_err());
    }

    #[test]
    fn unknown_package_is_an_error() {
        let p = repo_file("unknown", &[pkg("lib", "1", "1", &[], &[])]);
        assert!(plan("/", false, "x86_64", &[repo(p)], &Request::Install(vec!["nothing".into()])).is_err());
    }
}
