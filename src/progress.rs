//! The progress bar: one line at the bottom of a terminal, with the log lines scrolling above it. It is only
//! drawn when stdout is a terminal (and never with `--json`); otherwise the output is plain lines.

use std::io::{IsTerminal, Write};

pub fn wanted() -> bool {
    !crate::json::on() && std::io::stdout().is_terminal() && std::env::var("TERM").map_or(true, |t| t != "dumb")
}

fn columns() -> usize {
    #[repr(C)]
    struct WinSize {
        row: u16,
        col: u16,
        x: u16,
        y: u16,
    }
    extern "C" {
        fn ioctl(fd: i32, request: u64, ...) -> i32;
    }
    const TIOCGWINSZ: u64 = 0x5413;
    let mut w = WinSize { row: 0, col: 0, x: 0, y: 0 };
    // SAFETY: TIOCGWINSZ writes one winsize structure into the pointer given to it.
    let ok = unsafe { ioctl(1, TIOCGWINSZ, &mut w as *mut WinSize) } == 0;
    if ok && w.col > 0 {
        w.col as usize
    } else {
        80
    }
}

fn utf8() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .is_some_and(|s| s.to_ascii_lowercase().replace('-', "").contains("utf8"))
}

/// The bar itself: `what [████░░░░] 42%  detail`, fitted into `width` columns.
pub fn render(what: &str, fraction: f64, detail: &str, width: usize, unicode: bool) -> String {
    let fraction = fraction.clamp(0.0, 1.0);
    let (full, empty) = if unicode { ('█', '░') } else { ('#', '.') };
    let width = width.max(20) - 1;
    let cells = (width / 3).clamp(8, 40);
    let filled = (fraction * cells as f64) as usize;
    let bar: String = (0..cells).map(|i| if i < filled { full } else { empty }).collect();
    let line = format!("  {what:<11} [{bar}] {:>3}%  {detail}", (fraction * 100.0) as u32);
    line.chars().take(width).collect()
}

pub struct Bar {
    live: bool,
    what: String,
    fraction: f64,
    detail: String,
}

impl Bar {
    pub fn new(what: &str, live: bool) -> Bar {
        Bar { live, what: what.to_string(), fraction: 0.0, detail: String::new() }
    }

    fn draw(&self) {
        if self.live {
            print!("\r\x1b[2K{}", render(&self.what, self.fraction, &self.detail, columns(), utf8()));
            let _ = std::io::stdout().flush();
        }
    }

    pub fn set(&mut self, what: &str, fraction: f64, detail: &str) {
        self.what = what.to_string();
        self.fraction = fraction;
        self.detail = detail.to_string();
        self.draw();
    }

    /// Print a line above the bar.
    pub fn line(&mut self, text: &str) {
        if self.live {
            print!("\r\x1b[2K");
        }
        println!("{text}");
        self.draw();
    }

    /// Leave the bar in the scrollback as it is now.
    pub fn finish(&mut self) {
        if self.live {
            self.draw();
            println!();
            self.live = false;
        }
    }
}

impl Drop for Bar {
    /// An error must not be printed on the same line as a half-drawn bar.
    fn drop(&mut self) {
        if self.live {
            println!();
        }
    }
}

/// Follows what `rpm -v --percent` prints: phase headers, one label per package, then `%% <percent>` lines.
pub struct RpmProgress {
    total: usize,
    started: usize,
    cleaning: bool,
    current: String,
}

/// What to do with one line of rpm's output.
#[derive(Debug, PartialEq)]
pub enum Line {
    /// Redraw the bar: verb, fraction done, detail.
    Bar(&'static str, f64, String),
    /// An action to report, in our words.
    Say(String),
    /// Something rpm or a scriptlet has to say.
    Pass,
    Ignore,
}

impl RpmProgress {
    pub fn new(total: usize) -> RpmProgress {
        RpmProgress { total: total.max(1), started: 0, cleaning: false, current: String::new() }
    }

    fn is_label(line: &str) -> bool {
        !line.contains(char::is_whitespace)
            && line.contains('-')
            && line.rsplit_once('.').is_some_and(|(_, a)| ["noarch", "x86_64", "i686", "aarch64", "ppc64le", "s390x", "riscv64"].contains(&a))
    }

    pub fn read(&mut self, line: &str, verb: &'static str) -> Line {
        if let Some(debug) = line.strip_prefix("D: ") {
            return scriptlet(debug).map_or(Line::Ignore, Line::Say);
        }
        if let Some(p) = line.strip_prefix("%% ") {
            let Ok(p) = p.trim().parse::<f64>() else { return Line::Pass };
            let p = (p / 100.0).clamp(0.0, 1.0);
            if self.started == 0 {
                return Line::Bar("preparing", p, self.current.clone());
            }
            let n = self.started.min(self.total);
            let fraction = ((n - 1) as f64 + p) / self.total as f64;
            let what = if self.cleaning { "cleaning up" } else { verb };
            return Line::Bar(what, fraction, format!("{n}/{} {}", self.total, self.current));
        }
        // -vv also lists every digest and signature it checked; only the ones that did not pass are news
        let t = line.trim();
        if t.ends_with(": OK") && (t.contains("digest") || t.contains("ignature")) {
            return Line::Ignore;
        }
        match line {
            "Verifying packages..." | "Preparing packages..." | "Updating / installing..." => {
                self.current.clear();
                Line::Pass
            }
            "Cleaning up / removing..." => {
                (self.cleaning, self.started) = (true, 0);
                Line::Pass
            }
            _ if Self::is_label(line) => {
                self.current = line.to_string();
                self.started += 1;
                let what = if self.cleaning { "removing the old" } else { verb };
                Line::Say(format!("  {what} {line}"))
            }
            _ => Line::Pass,
        }
    }
}

/// `%post(bash-5.3-1.x86_64): scriptlet start` (or `running <lua> scriptlet.`) from `rpm -vv`; triggers look the same.
fn scriptlet(debug: &str) -> Option<String> {
    let rest = debug.strip_prefix('%')?;
    let (kind, rest) = rest.split_once('(')?;
    let (package, what) = rest.split_once("): ")?;
    (what.starts_with("scriptlet start") || what.starts_with("running <")).then(|| format!("  running %{kind} of {package}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_within_the_width() {
        assert_eq!(render("x", 0.5, "d", 33, false), "  x           [#####.....]  50% ");
        for w in [20, 40, 80, 200] {
            assert!(render("installing", 2.0, "a-very-long-package-name-1.0-1.x86_64", w, true).chars().count() < w);
        }
    }

    #[test]
    fn follows_rpm_output() {
        let mut p = RpmProgress::new(2);
        assert_eq!(p.read("Verifying packages...", "installing"), Line::Pass);
        assert_eq!(p.read("D: recording tsort relations", "installing"), Line::Ignore);
        assert_eq!(p.read("    Header SHA256 digest: OK", "installing"), Line::Ignore);
        assert_eq!(p.read("    Header SHA256 digest: BAD", "installing"), Line::Pass);
        assert_eq!(p.read("D: %post(bbb-1-1.noarch): running <lua> scriptlet.", "installing"), Line::Say("  running %post of bbb-1-1.noarch".into()));
        assert_eq!(p.read("D: %preun(a-1-1.noarch): scriptlet start", "installing"), Line::Say("  running %preun of a-1-1.noarch".into()));
        assert_eq!(p.read("D: %preun(a-1-1.noarch): waitpid(1) rc 1 status 0", "installing"), Line::Ignore);
        assert_eq!(p.read("%% 50.000000", "installing"), Line::Bar("preparing", 0.5, String::new()));
        assert_eq!(p.read("bbb-1-1.noarch", "installing"), Line::Say("  installing bbb-1-1.noarch".into()));
        assert_eq!(p.read("%% 100.000000", "installing"), Line::Bar("installing", 0.5, "1/2 bbb-1-1.noarch".into()));
        assert_eq!(p.read("aaa-1-1.noarch", "installing"), Line::Say("  installing aaa-1-1.noarch".into()));
        assert_eq!(p.read("%% 50.000000", "installing"), Line::Bar("installing", 0.75, "2/2 aaa-1-1.noarch".into()));
        assert_eq!(p.read("warning: a scriptlet said this", "installing"), Line::Pass);
    }
}
