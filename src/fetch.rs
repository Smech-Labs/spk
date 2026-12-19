//! Package downloads: parallel, resumable, cached, and verified against the checksum in the repository
//! metadata before anything is installed.

use crate::rpmsolv::{Action, Step};
use crate::util;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

const JOBS: usize = 4;

/// Where a package is cached: `<cache>/packages/<repo>/<file>`.
pub fn package_path(cache: &Path, step: &Step) -> PathBuf {
    cache.join("packages").join(&step.repo).join(util::file_name(&step.location))
}

fn verified(step: &Step, path: &Path) -> Result<bool, String> {
    match &step.checksum {
        None => Err(format!("the repository metadata has no checksum for {}; refusing to install it", step.nevra())),
        Some((algo, want)) => Ok(path.exists() && util::hash_file(algo, path)? == *want),
    }
}

fn download_one(step: &Step, cache: &Path) -> Result<PathBuf, String> {
    let dest = package_path(cache, step);
    if verified(step, &dest)? {
        return Ok(dest);
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let part = PathBuf::from(format!("{}.part", dest.display()));
    let (algo, want) = step.checksum.clone().ok_or_else(|| format!("no checksum for {}", step.nevra()))?;
    let mut last = String::new();
    for attempt in 0..2 {
        // The first attempt resumes an interrupted download; the second starts from scratch.
        if attempt == 1 {
            let _ = std::fs::remove_file(&part);
        }
        let mut cmd = Command::new("curl");
        cmd.args(["-fsSL", "--retry", "2", "--connect-timeout", "20", "-C", "-", "-o"]).arg(&part).arg(step.url());
        let r = util::run(&mut cmd, &format!("downloading {}", step.url()));
        if let Err(e) = r {
            // "-C -" on a finished file answers with a range error; treat a complete file as complete.
            if !part.exists() {
                return Err(e);
            }
            last = e;
        }
        let got = util::hash_file(&algo, &part)?;
        if got == want {
            std::fs::rename(&part, &dest).map_err(|e| format!("cannot move {} into place: {e}", dest.display()))?;
            return Ok(dest);
        }
        last = format!("checksum mismatch for {} (expected {algo}:{want}, got {got}) {last}", step.nevra());
    }
    let _ = std::fs::remove_file(&part);
    Err(last.trim().to_string())
}

/// Download every non-erase step; returns the local paths in the same order as `steps` (None for erases).
pub fn download(steps: &[Step], cache: &Path, quiet: bool) -> Result<Vec<Option<PathBuf>>, String> {
    let todo: VecDeque<usize> = steps.iter().enumerate().filter(|(_, s)| s.action != Action::Erase).map(|(i, _)| i).collect();
    let total = todo.len();
    let queue = Arc::new(Mutex::new(todo));
    let results: Arc<Mutex<Vec<Option<Result<PathBuf, String>>>>> = Arc::new(Mutex::new(vec![None; steps.len()]));
    let done = Arc::new(Mutex::new(0usize));
    std::thread::scope(|scope| {
        for _ in 0..JOBS.min(total.max(1)) {
            let (queue, results, done) = (queue.clone(), results.clone(), done.clone());
            scope.spawn(move || loop {
                let i = match queue.lock().unwrap().pop_front() {
                    Some(i) => i,
                    None => break,
                };
                let r = download_one(&steps[i], cache);
                if crate::json::on() {
                    let mut n = done.lock().unwrap();
                    *n += 1;
                    crate::json::emit(&format!("{{\"event\":\"downloaded\",\"done\":{},\"total\":{},\"name\":{},\"ok\":{}}}", *n, total, crate::json::s(&steps[i].nevra()), r.is_ok()));
                } else if !quiet {
                    let mut n = done.lock().unwrap();
                    *n += 1;
                    match &r {
                        Ok(_) => println!("  [{}/{}] {}", *n, total, steps[i].nevra()),
                        Err(_) => println!("  [{}/{}] {} FAILED", *n, total, steps[i].nevra()),
                    }
                }
                results.lock().unwrap()[i] = Some(r);
            });
        }
    });
    let results = Arc::try_unwrap(results).map_err(|_| "internal error collecting downloads")?.into_inner().unwrap();
    let mut out = Vec::with_capacity(steps.len());
    for r in results {
        match r {
            None => out.push(None),
            Some(Ok(p)) => out.push(Some(p)),
            Some(Err(e)) => return Err(e),
        }
    }
    Ok(out)
}

/// Delete cached packages.
pub fn clean(cache: &Path) -> Result<u64, String> {
    let dir = cache.join("packages");
    let mut bytes = 0u64;
    fn walk(p: &Path, bytes: &mut u64) {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(&path, bytes);
                } else if let Ok(m) = e.metadata() {
                    *bytes += m.len();
                }
            }
        }
    }
    walk(&dir, &mut bytes);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("cannot remove {}: {e}", dir.display()))?;
    }
    Ok(bytes)
}
