//! Repository metadata: fetch `repomd.xml`, check its signature, download and verify the metadata it points
//! to (`primary` and `filelists`), and hand the files to the solver.
//!
//! Layout of the cache, per repository: `<cache>/<repo>/meta/{repomd.xml, <checksum>-primary.xml.zst, ...}`.
//! A new `repomd.xml` replaces the cached one only after everything it references has been verified.

use crate::config::{Config, Repo};
use crate::mirrors::{self, Mirrors};
use crate::rpmsolv::RepoSource;
use crate::util;
use std::path::{Path, PathBuf};
use std::process::Command;

const MIRRORS_TRIED: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct DataEntry {
    pub kind: String,
    pub href: String,
    pub checksum_type: String,
    pub checksum: String,
}

/// Read the `<data>` entries of a repomd.xml. Only what spk needs: type, location and checksum.
pub fn parse_repomd(text: &str) -> Vec<DataEntry> {
    let mut out = Vec::new();
    for chunk in text.split("<data type=\"").skip(1) {
        let kind = match chunk.split('"').next() {
            Some(k) => k.to_string(),
            None => continue,
        };
        let block = chunk.split("</data>").next().unwrap_or(chunk);
        let href = attr_after(block, "<location", "href=\"");
        // "<checksum " (with the space) so that "<open-checksum" does not match.
        let (checksum_type, checksum) = match block.find("<checksum ") {
            Some(i) => {
                let rest = &block[i..];
                let ty = attr_after(rest, "<checksum", "type=\"").unwrap_or_default();
                let sum = rest.split_once('>').and_then(|(_, r)| r.split('<').next()).unwrap_or("").trim().to_string();
                (ty, sum)
            }
            None => (String::new(), String::new()),
        };
        if let Some(href) = href {
            out.push(DataEntry { kind, href, checksum_type, checksum: checksum.to_ascii_lowercase() });
        }
    }
    out
}

fn attr_after(text: &str, tag: &str, attr: &str) -> Option<String> {
    let t = text.find(tag)?;
    let rest = &text[t..];
    let a = rest.find(attr)?;
    let v = &rest[a + attr.len()..];
    Some(v.split('"').next()?.to_string())
}

/// Download `url` to `dest` (through a `.part` file). `curl` handles https, http and file URLs.
pub fn fetch(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let part = PathBuf::from(format!("{}.part", dest.display()));
    let _ = std::fs::remove_file(&part);
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", "--retry", "2", "--connect-timeout", "20", "-o"]).arg(&part).arg(url);
    util::run(&mut cmd, &format!("downloading {url}")).inspect_err(|_e| {
        let _ = std::fs::remove_file(&part);
    })?;
    std::fs::rename(&part, dest).map_err(|e| format!("cannot move {} into place: {e}", dest.display()))
}

/// Check `repomd.xml.asc` against `repomd.xml` with the repository key (gpgv).
fn verify_signature(keyfile: &str, dir: &Path, repomd: &Path, asc: &Path) -> Result<(), String> {
    let key = std::fs::read(keyfile).map_err(|e| format!("cannot read the repository key {keyfile}: {e}"))?;
    let ring = dir.join("keyring.gpg");
    if key.starts_with(b"-----BEGIN") {
        let home = dir.join("gnupg");
        std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let _ = std::fs::remove_file(&ring);
        let mut c = Command::new("gpg");
        c.args(["--batch", "--yes", "--homedir"]).arg(&home).arg("--output").arg(&ring).arg("--dearmor").arg(keyfile);
        util::run(&mut c, "gpg --dearmor")?;
    } else {
        std::fs::write(&ring, &key).map_err(|e| e.to_string())?;
    }
    let mut c = Command::new("gpgv");
    c.arg("--keyring").arg(&ring).arg(asc).arg(repomd);
    util::run(&mut c, "gpgv").map(|_| ()).map_err(|e| format!("the signature of the repository metadata is not valid: {e}"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

/// The origin a catalog declares (`<components origin="...">`); it names the icon directory AppStream looks in.
/// The compression of a catalog file, from its name: `gz`, `zst` or `xz` (anything else is not accepted).
fn catalog_ext(href: &str) -> Option<&'static str> {
    match util::file_name(href).rsplit('.').next()? {
        "gz" => Some("gz"),
        "zst" => Some("zst"),
        "xz" => Some("xz"),
        _ => None,
    }
}

fn catalog_origin(file: &Path, ext: &str) -> Option<String> {
    let tool = match ext {
        "gz" => "gzip",
        "zst" => "zstd",
        "xz" => "xz",
        _ => return None,
    };
    let out = Command::new(tool).arg("-dc").arg(file).output().ok()?;
    let head = String::from_utf8_lossy(&out.stdout[..out.stdout.len().min(4096)]).into_owned();
    let rest = &head[head.find("origin=\"")? + 8..];
    let origin = rest.split('"').next()?.to_string();
    let plain = !origin.is_empty() && origin.len() < 100 && origin.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-');
    plain.then_some(origin)
}

/// Download, verify and install one data file of the repository metadata (a checksum from repomd.xml is required).
fn fetch_verified(base: &str, dir: &Path, e: &DataEntry) -> Result<PathBuf, String> {
    let dest = dir.join(util::file_name(&e.href));
    let ok = dest.exists() && !e.checksum.is_empty() && util::hash_file(&e.checksum_type, &dest).map(|h| h == e.checksum).unwrap_or(false);
    if !ok {
        fetch(&format!("{base}/{}", e.href), &dest)?;
        if e.checksum.is_empty() {
            return Err(format!("the metadata lists no checksum for {}", e.href));
        }
        let got = util::hash_file(&e.checksum_type, &dest)?;
        if got != e.checksum {
            let _ = std::fs::remove_file(&dest);
            return Err(format!("checksum mismatch for {} (expected {}, got {got})", e.href, e.checksum));
        }
    }
    Ok(dest)
}

/// The AppStream catalog of a repository (repomd.xml data types `appstream` and `appstream-icons`, as RPM
/// repositories have published them for years) goes where Discover and other software centers look for it:
/// `/var/cache/swcatalog/xml/spk-<repo>.xml.gz` and `/var/cache/swcatalog/icons/<origin>/`. A catalog problem
/// never fails the update: the packages work without it, only the application listing is missing.
fn install_catalog(repo: &Repo, entries: &[DataEntry], base: &str, dir: &Path, root: &str) {
    let swcatalog = util::under(root, "/var/cache/swcatalog");
    let xml_dir = swcatalog.join("xml");
    // an earlier catalog of this repository, whatever its compression, goes first
    for ext in ["gz", "zst", "xz"] {
        let _ = std::fs::remove_file(xml_dir.join(format!("spk-{}.xml.{ext}", repo.name)));
    }
    let Some(xml) = entries.iter().find(|e| e.kind == "appstream") else {
        return; // the repository has no catalog
    };
    let result = (|| -> Result<(), String> {
        let ext = catalog_ext(&xml.href).ok_or("the catalog is neither gz, zst nor xz compressed")?;
        let xml_dest = xml_dir.join(format!("spk-{}.xml.{ext}", repo.name));
        let file = fetch_verified(base, dir, xml)?;
        std::fs::create_dir_all(&xml_dir).map_err(|e| e.to_string())?;
        std::fs::copy(&file, &xml_dest).map_err(|e| format!("cannot write {}: {e}", xml_dest.display()))?;
        if let Some(icons) = entries.iter().find(|e| e.kind == "appstream-icons") {
            let origin = catalog_origin(&file, ext).ok_or("the catalog has no usable origin (or its decompressor is missing); icons skipped")?;
            let tarball = fetch_verified(base, dir, icons)?;
            let target = swcatalog.join("icons").join(&origin);
            let _ = std::fs::remove_dir_all(&target);
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            let mut c = Command::new("tar");
            c.arg("-xf").arg(&tarball).arg("-C").arg(&target).arg("--no-same-owner").arg("--no-same-permissions");
            util::run(&mut c, "unpacking the catalog icons")?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        eprintln!("spk: warning: the application catalog of '{}' was not installed: {e}", repo.name);
    }
}

/// The places a repository can be read from, best first: its `baseurl` entries, else what its metalink or
/// mirrorlist names.
fn candidates(repo: &Repo, dir: &Path) -> Result<Mirrors, String> {
    if !repo.baseurl.is_empty() {
        let bases = std::iter::once(&repo.baseurl).chain(&repo.more_baseurls).map(|u| u.trim_end_matches('/').to_string()).collect();
        return Ok(Mirrors { bases, repomd_sums: Vec::new(), timestamp: None });
    }
    let url = repo.metalink.as_deref().or(repo.mirrorlist.as_deref()).ok_or(format!("repository '{}' has no address", repo.name))?;
    let file = dir.join("mirrors");
    fetch(url, &file).map_err(|e| format!("repository '{}': no mirror list: {e}", repo.name))?;
    let found = mirrors::parse(&std::fs::read_to_string(&file).map_err(|e| format!("cannot read the mirror list: {e}"))?);
    if found.bases.is_empty() {
        return Err(format!("repository '{}': the mirror list at {url} names no usable mirror", repo.name));
    }
    Ok(found)
}

/// Make sure the cached metadata of `repo` is current and verified; return the files for the solver.
/// Mirrors are tried in order until one delivers metadata that passes every check.
fn refresh_one(repo: &Repo, root: &str) -> Result<RepoSource, String> {
    let dir = util::cache_dir(root).join(&repo.name).join("meta");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let found = candidates(repo, &dir)?;
    let mut last = String::new();
    for base in found.bases.iter().take(MIRRORS_TRIED) {
        match refresh_from(repo, root, &dir, base, &found) {
            Ok(source) => {
                std::fs::write(dir.join("base"), base).map_err(|e| e.to_string())?;
                return Ok(source);
            }
            Err(e) => {
                if found.bases.len() > 1 {
                    eprintln!("spk: warning: {base}: {e}");
                }
                last = e;
            }
        }
    }
    Err(last)
}

/// The newest `<timestamp>` of a repomd.xml, which is what a metalink calls the time of the file.
fn repomd_time(text: &str) -> Option<u64> {
    text.split("<timestamp>").skip(1).filter_map(|c| c.split('<').next()?.trim().parse::<f64>().ok()).map(|t| t as u64).max()
}

/// A metalink server can lag behind the mirrors: it then lists only files older than one already verified here.
/// That one (and nothing else) is still accepted.
fn metalink_is_behind(cached: &Path, new: &Path, metalink: Option<u64>) -> bool {
    let cached_time = std::fs::read_to_string(cached).ok().and_then(|t| repomd_time(&t));
    same_file(cached, new) && matches!((metalink, cached_time), (Some(m), Some(c)) if m < c)
}

fn refresh_from(repo: &Repo, root: &str, dir: &Path, base: &str, found: &Mirrors) -> Result<RepoSource, String> {
    let (base, dir) = (base.to_string(), dir.to_path_buf());
    let new_md = dir.join("repomd.xml.new");
    let new_asc = dir.join("repomd.xml.asc.new");
    let unreachable = |e: String| format!("repository '{}' is unreachable: {e}", repo.name);
    fetch(&format!("{base}/repodata/repomd.xml"), &new_md).map_err(unreachable)?;
    let mut listed = found.repomd_sums.is_empty();
    for (algo, sum) in &found.repomd_sums {
        listed = listed || util::hash_file(algo, &new_md).map_err(|e| format!("repository '{}': cannot check repomd.xml: {e}", repo.name))? == *sum;
    }
    if !listed {
        if !metalink_is_behind(&dir.join("repomd.xml"), &new_md, found.timestamp) {
            return Err(format!("repository '{}': repomd.xml does not match the metalink (stale or tampered mirror)", repo.name));
        }
        eprintln!("spk: warning: the metalink of '{}' is older than the cached metadata; keeping the cached metadata", repo.name);
    }
    if repo.repo_gpgcheck {
        let key = repo.gpgkey.as_deref().ok_or(format!("repository '{}' asks for signed metadata but has no gpgkey", repo.name))?;
        fetch(&format!("{base}/repodata/repomd.xml.asc"), &new_asc).map_err(|e| format!("repository '{}' has no metadata signature: {e}", repo.name))?;
        verify_signature(key, &dir, &new_md, &new_asc).map_err(|e| format!("repository '{}': {e}", repo.name))?;
    }
    let text = std::fs::read_to_string(&new_md).map_err(|e| format!("cannot read the repository metadata: {e}"))?;
    let entries = parse_repomd(&text);
    let mut paths: std::collections::HashMap<String, PathBuf> = std::collections::HashMap::new();
    for e in entries.iter().filter(|e| e.kind == "primary" || e.kind == "filelists") {
        let dest = dir.join(util::file_name(&e.href));
        let ok = dest.exists() && !e.checksum.is_empty() && util::hash_file(&e.checksum_type, &dest).map(|h| h == e.checksum).unwrap_or(false);
        if !ok {
            fetch(&format!("{base}/{}", e.href), &dest).map_err(unreachable)?;
            if e.checksum.is_empty() {
                return Err(format!("repository '{}': the metadata lists no checksum for {}", repo.name, e.href));
            }
            let got = util::hash_file(&e.checksum_type, &dest)?;
            if got != e.checksum {
                let _ = std::fs::remove_file(&dest);
                return Err(format!("repository '{}': checksum mismatch for {} (expected {}, got {got})", repo.name, e.href, e.checksum));
            }
        }
        paths.insert(e.kind.clone(), dest);
    }
    let primary = paths.get("primary").ok_or(format!("repository '{}' has no primary metadata", repo.name))?.clone();
    // Verified: switch the cached repomd over and drop metadata files nothing refers to any more.
    let md = dir.join("repomd.xml");
    if !same_file(&new_md, &md) {
        std::fs::rename(&new_md, &md).map_err(|e| e.to_string())?;
    } else {
        let _ = std::fs::remove_file(&new_md);
    }
    if new_asc.exists() {
        let _ = std::fs::rename(&new_asc, dir.join("repomd.xml.asc"));
    }
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for f in rd.flatten() {
            let p = f.path();
            let name = f.file_name().to_string_lossy().into_owned();
            if (name.contains("-primary.") || name.contains("-filelists.")) && !paths.values().any(|k| *k == p) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    install_catalog(repo, &entries, &base, &dir, root);
    // The evert marker is verified like the rest of the metadata; a marker that cannot be verified is an error.
    let evert = match entries.iter().find(|e| e.kind == "evert") {
        Some(e) => Some(fetch_verified(&base, &dir, e).map_err(|m| format!("repository '{}': evert marker: {m}", repo.name))?.to_string_lossy().into_owned()),
        None => None,
    };
    Ok(RepoSource {
        name: repo.name.clone(),
        baseurl: base,
        primary: primary.to_string_lossy().into_owned(),
        filelists: paths.get("filelists").map(|p| p.to_string_lossy().into_owned()),
        // The solver prefers the higher number; the configuration prefers the lower one.
        priority: 100 - repo.priority,
        evert,
    })
}

/// The metadata already in the cache (verified when it was downloaded), without touching the network.
pub fn cached(cfg: &Config, root: &str) -> Result<Vec<RepoSource>, String> {
    let mut out = Vec::new();
    for repo in cfg.active() {
        let dir = util::cache_dir(root).join(&repo.name).join("meta");
        let text = std::fs::read_to_string(dir.join("repomd.xml")).map_err(|_| format!("no cached metadata for '{}'; run: spk update", repo.name))?;
        let find = |kind: &str| parse_repomd(&text).into_iter().find(|e| e.kind == kind).map(|e| dir.join(util::file_name(&e.href))).filter(|p| p.exists());
        let primary = find("primary").ok_or(format!("the cached metadata for '{}' is incomplete; run: spk update", repo.name))?;
        out.push(RepoSource {
            name: repo.name.clone(),
            baseurl: std::fs::read_to_string(dir.join("base")).unwrap_or_else(|_| repo.baseurl.trim_end_matches('/').to_string()),
            primary: primary.to_string_lossy().into_owned(),
            filelists: find("filelists").map(|p| p.to_string_lossy().into_owned()),
            priority: 100 - repo.priority,
            evert: find("evert").map(|p| p.to_string_lossy().into_owned()),
        });
    }
    if out.is_empty() {
        return Err("no repository is enabled. See: spk repo list".to_string());
    }
    Ok(out)
}

/// Refresh every active repository. Any unreachable or unverifiable repository is an error that names it.
pub fn refresh(cfg: &Config, root: &str) -> Result<Vec<RepoSource>, String> {
    let active = cfg.active();
    if active.is_empty() {
        return Err("no repository is enabled. See: spk repo list".to_string());
    }
    active.into_iter().map(|r| refresh_one(r, root)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPOMD: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<repomd xmlns="http://linux.duke.edu/metadata/repo">
  <revision>1</revision>
  <data type="primary">
    <checksum type="sha256">ABCDEF0123</checksum>
    <open-checksum type="sha256">9999</open-checksum>
    <location href="repodata/abcdef0123-primary.xml.zst"/>
    <size>10</size>
  </data>
  <data type="filelists">
    <checksum type="sha512">1111</checksum>
    <open-checksum type="sha512">2222</open-checksum>
    <location href="repodata/1111-filelists.xml.zst"/>
  </data>
  <data type="other">
    <checksum type="sha256">3333</checksum>
    <location href="repodata/3333-other.xml.zst"/>
  </data>
</repomd>"#;

    #[test]
    fn parses_the_data_entries() {
        let e = parse_repomd(REPOMD);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0], DataEntry { kind: "primary".into(), href: "repodata/abcdef0123-primary.xml.zst".into(), checksum_type: "sha256".into(), checksum: "abcdef0123".into() });
        assert_eq!((e[1].kind.as_str(), e[1].checksum_type.as_str(), e[1].checksum.as_str()), ("filelists", "sha512", "1111"));
    }

    #[test]
    fn open_checksum_is_not_mistaken_for_the_checksum() {
        let e = parse_repomd(REPOMD);
        assert_ne!(e[0].checksum, "9999");
    }

    #[test]
    fn garbage_gives_no_entries() {
        assert!(parse_repomd("not xml at all").is_empty());
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::*;

    #[test]
    fn catalog_compression_comes_from_the_file_name() {
        assert_eq!(catalog_ext("repodata/abc-appstream.xml.gz"), Some("gz"));
        assert_eq!(catalog_ext("repodata/abc-catalog.xml.zst"), Some("zst"));
        assert_eq!(catalog_ext("repodata/abc-catalog.xml.xz"), Some("xz"));
        assert_eq!(catalog_ext("repodata/abc-catalog.xml"), None);
        assert_eq!(catalog_ext("repodata/abc-catalog.xml.bz2"), None);
    }
}

#[cfg(test)]
mod metalink_lag_tests {
    use super::*;

    #[test]
    fn only_the_cached_file_passes_a_metalink_that_is_behind() {
        let dir = std::env::temp_dir().join(format!("spk-lag-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cached, new) = (dir.join("repomd.xml"), dir.join("repomd.xml.new"));
        let md = "<repomd><data type=\"primary\"><timestamp>200</timestamp></data></repomd>";
        std::fs::write(&cached, md).unwrap();
        std::fs::write(&new, md).unwrap();
        assert!(metalink_is_behind(&cached, &new, Some(100)));
        assert!(!metalink_is_behind(&cached, &new, Some(200)));
        assert!(!metalink_is_behind(&cached, &new, Some(300)));
        assert!(!metalink_is_behind(&cached, &new, None));
        std::fs::write(&new, md.replace("primary", "other")).unwrap();
        assert!(!metalink_is_behind(&cached, &new, Some(100)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
