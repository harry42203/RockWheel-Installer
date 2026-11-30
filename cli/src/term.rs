//! What the terminal shows: a line per step, and a progress line that
//! rewrites itself on a terminal (every tenth otherwise, for a log)

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Ctrl-C (or a SIGTERM): the copy stops after the current file
pub static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

pub fn catch_stop() {
    for sig in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: a handler that only stores to an atomic
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as *const () as libc::sighandler_t;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

pub fn stopped() -> bool {
    STOP.load(Ordering::SeqCst)
}

pub struct Progress {
    tty: bool,
    last: Instant,
    tenth: u64,
    open: bool,
}

impl Progress {
    pub fn new() -> Progress {
        // SAFETY: a plain query
        let tty = unsafe { libc::isatty(2) == 1 };
        Progress { tty, last: Instant::now() - Duration::from_secs(1), tenth: u64::MAX, open: false }
    }

    /// `what`: "Downloading", "Copying", "Checking"; files when known
    pub fn show(&mut self, what: &str, done: u64, total: u64, files: Option<(usize, usize)>) {
        let pct = (done * 100).checked_div(total).unwrap_or(0).min(100);
        let files = files.filter(|f| f.1 > 0).map(|(d, t)| format!(", {d} of {t} files")).unwrap_or_default();
        let line = format!("  {what}: {pct}% ({} of {} MB{files})", done / 1_000_000, total / 1_000_000);
        if self.tty {
            let end = done >= total && total > 0;
            if end || self.last.elapsed() >= Duration::from_millis(100) {
                self.last = Instant::now();
                eprint!("\r{line}\x1b[K");
                let _ = std::io::stderr().flush();
                self.open = true;
            }
        } else if pct / 10 != self.tenth {
            self.tenth = pct / 10;
            eprintln!("{line}");
        }
    }

    /// Ends the progress line, if one is shown
    pub fn end(&mut self) {
        if self.open {
            eprintln!();
            self.open = false;
        }
        self.tenth = u64::MAX;
    }
}

/// A step's line, after any progress line
pub fn step(p: &mut Progress, text: &str) {
    p.end();
    eprintln!("{text}");
}

/// y or yes, from the terminal
pub fn confirm(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut a = String::new();
    std::io::stdin().read_line(&mut a).is_ok() && matches!(a.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

pub fn mb(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}
