//! `metalink` and `mirrorlist`: where the copies of a repository are.

#[derive(Debug, Default, PartialEq)]
pub struct Mirrors {
    /// Base URLs, best first.
    pub bases: Vec<String>,
    /// Checksums (algorithm, hex) a metalink accepts for repomd.xml: the current one and recent ones.
    pub repomd_sums: Vec<(String, String)>,
    /// When the current repomd.xml of a metalink was made (seconds since the epoch).
    pub timestamp: Option<u64>,
}

fn base_of(url: &str) -> Option<String> {
    let url = url.trim().replace("&amp;", "&");
    let known = ["https://", "http://", "ftp://", "file://"].iter().any(|p| url.starts_with(p));
    let base = url.strip_suffix("/repodata/repomd.xml").unwrap_or(&url).trim_end_matches('/').to_string();
    (known && !base.is_empty()).then_some(base)
}

fn metalink(text: &str) -> Mirrors {
    let mut out = Mirrors::default();
    for algo in ["sha512", "sha256"] {
        for chunk in text.split(&format!("<hash type=\"{algo}\">")).skip(1) {
            let sum = chunk.split('<').next().unwrap_or("").trim().to_ascii_lowercase();
            if !sum.is_empty() {
                out.repomd_sums.push((algo.to_string(), sum));
            }
        }
    }
    // the first one is the current file's; the alternates follow
    out.timestamp = text.split_once("<mm0:timestamp>").and_then(|(_, r)| r.split('<').next()?.trim().parse().ok());
    let mut urls: Vec<(u32, String)> = Vec::new();
    for chunk in text.split("<url ").skip(1) {
        let Some((attrs, rest)) = chunk.split_once('>') else { continue };
        let preference = attrs.split("preference=\"").nth(1).and_then(|v| v.split('"').next()).and_then(|v| v.parse().ok()).unwrap_or(0);
        if let Some(base) = base_of(rest.split('<').next().unwrap_or("")) {
            urls.push((preference, base));
        }
    }
    // stable: mirrors of equal preference stay in the server's order
    urls.sort_by_key(|u| std::cmp::Reverse(u.0));
    out.bases = urls.into_iter().map(|(_, u)| u).collect();
    out
}

/// A downloaded metalink or mirrorlist (servers answer `mirrorlist=` with either).
pub fn parse(text: &str) -> Mirrors {
    if text.contains("<metalink") {
        return metalink(text);
    }
    let bases = text.lines().map(str::trim).filter(|l| !l.starts_with('#')).filter_map(base_of).collect();
    Mirrors { bases, repomd_sums: Vec::new(), timestamp: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_metalink() {
        let m = parse(r#"<metalink><file name="repomd.xml"><mm0:timestamp>200</mm0:timestamp><mm0:timestamp>100</mm0:timestamp><verification><hash type="md5">x</hash><hash type="sha256">AB12</hash></verification>
          <resources><url protocol="rsync" preference="100">rsync://r/repodata/repomd.xml</url>
          <url protocol="http" preference="90">http://b/os/repodata/repomd.xml</url>
          <url protocol="https" preference="99">https://a/os/repodata/repomd.xml</url></resources></file></metalink>"#);
        assert_eq!(m.bases, vec!["https://a/os", "http://b/os"]);
        assert_eq!(m.timestamp, Some(200));
        assert_eq!(m.repomd_sums, vec![("sha256".to_string(), "ab12".to_string())]);
    }

    #[test]
    fn reads_a_mirrorlist() {
        let m = parse("# comment\nhttps://a/os/\n\nnot a url\nfile:///srv/os\n");
        assert_eq!(m.bases, vec!["https://a/os", "file:///srv/os"]);
        assert!(m.repomd_sums.is_empty());
    }
}
