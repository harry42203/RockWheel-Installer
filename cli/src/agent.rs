//! polkit's password prompt in a terminal: pkttyagent, registered for this
//! process, as systemctl does it. It is the fallback only (`--fallback`): in
//! a desktop session the desktop's own agent asks, in its dialog. Not
//! started for root (polkit asks root nothing), nor without a terminal to
//! ask in.

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub struct Agent(Option<Child>);

impl Agent {
    pub fn start() -> Agent {
        // SAFETY: plain queries
        let (root, tty) = unsafe { (libc::geteuid() == 0, libc::isatty(0) == 1) };
        if root || !tty {
            return Agent(None);
        }
        let mut fds = [0; 2];
        // SAFETY: an array of two for pipe2 to fill; the read end only is
        // close-on-exec, the write end is the agent's to close
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Agent(None);
        }
        // SAFETY: pipe just made both, and nothing else owns them
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        // SAFETY: a valid descriptor; F_SETFD takes an int
        unsafe { libc::fcntl(read.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        let child = Command::new("pkttyagent")
            .args(["--process", &std::process::id().to_string(), "--notify-fd", &write.as_raw_fd().to_string(), "--fallback"])
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null())
            .spawn();
        drop(write);
        let Ok(child) = child else { return Agent(None) };
        // it closes the descriptor once it is registered; a few seconds at most
        wait_closed(&read, Duration::from_secs(5));
        Agent(Some(child))
    }
}

/// Until the pipe's other end is closed, or `limit`
fn wait_closed(fd: &OwnedFd, limit: Duration) {
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one pollfd, as the count says
    if unsafe { libc::poll(&mut p, 1, limit.as_millis() as libc::c_int) } > 0 {
        let mut f = std::fs::File::from(fd.try_clone().expect("a pipe's descriptor duplicates"));
        let mut sink = [0u8; 16];
        let _ = f.read(&mut sink);
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
