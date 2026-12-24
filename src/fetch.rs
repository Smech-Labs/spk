//! Package downloads: parallel, resumable, cached, and verified against the checksum in the repository
//! metadata before anything is installed.

use crate::rpmsolv::{Action, Step};
use crate::util;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

const JOBS: usize = 4;

/// One slot per step, filled when its download ends.
type Downloads = Vec<Option<Result<PathBuf, String>>>;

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
    let results: Arc<Mutex<Downloads>> = Arc::new(Mutex::new(vec![None; steps.len()]));
    let done = Arc::new(Mutex::new(0usize));
    let live = !quiet && crate::progress::wanted() && total > 0;
    let bar = Arc::new(Mutex::new(crate::progress::Bar::new("downloading", live)));
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for _ in 0..JOBS.min(total.max(1)) {
            let (queue, results, done, bar) = (queue.clone(), results.clone(), done.clone(), bar.clone());
            workers.push(scope.spawn(move || loop {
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
                    let failed = if r.is_err() { " FAILED" } else { "" };
                    bar.lock().unwrap().line(&format!("  [{}/{}] {}{failed}", *n, total, steps[i].nevra()));
                }
                results.lock().unwrap()[i] = Some(r);
            }));
        }
        if live {
            watch(steps, cache, &bar, || workers.iter().all(|w| w.is_finished()));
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

/// Redraw the download bar from the sizes of the files on disk until `finished`.
fn watch(steps: &[Step], cache: &Path, bar: &Mutex<crate::progress::Bar>, finished: impl Fn() -> bool) {
    let wanted = || steps.iter().filter(|s| s.action != Action::Erase);
    let total: u64 = wanted().map(|s| s.download_size).sum();
    let on_disk = || -> u64 {
        wanted()
            .map(|s| {
                let dest = package_path(cache, s);
                let size = std::fs::metadata(&dest).or_else(|_| std::fs::metadata(format!("{}.part", dest.display())));
                size.map_or(0, |m| m.len().min(s.download_size))
            })
            .sum()
    };
    let (start, before) = (std::time::Instant::now(), on_disk());
    loop {
        let last = finished();
        let have = on_disk();
        let speed = (have.saturating_sub(before) as f64 / start.elapsed().as_secs_f64().max(0.5)) as u64;
        let detail = format!("{} of {}  {}/s", util::human(have), util::human(total), util::human(speed));
        bar.lock().unwrap().set("downloading", have as f64 / total.max(1) as f64, &detail);
        if last {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    bar.lock().unwrap().finish();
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
