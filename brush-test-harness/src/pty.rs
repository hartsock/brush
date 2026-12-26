//! Run the shell and the oracle on real controlling terminals. Match raw
//! bytes before removing terminal escapes from the display transcript.

use anyhow::{Result, bail, ensure};
use brush_core::sys::commands::CommandFgControlExt as _;
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, FdFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    pty::{Winsize, openpty},
    sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr},
};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::AsFd as _,
    process::{Child, Command, ExitStatus},
    time::{Duration, Instant},
};

/// Owns a single child and its terminal, including unread output from the last match.
pub struct Session {
    child: Child,
    terminal: File,
    transcript: Vec<u8>,
    consumed: usize,
    timeout: Duration,
}

impl Session {
    /// Attach all three standard streams to an 80-column terminal. The timeout
    /// applies to each expectation, including the final exit.
    pub fn spawn(mut cmd: Command, timeout: Duration, echo: bool) -> Result<Self> {
        let size = Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pair = openpty(Some(&size), None)?;
        for fd in [&pair.master, &pair.slave] {
            fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        }
        let mut attrs = tcgetattr(&pair.slave)?;
        attrs.local_flags.set(LocalFlags::ECHO, echo);
        tcsetattr(&pair.slave, SetArg::TCSANOW, &attrs)?;
        cmd.stdin(pair.slave.try_clone()?)
            .stdout(pair.slave.try_clone()?)
            .stderr(pair.slave);
        cmd.lead_session();
        Ok(Self {
            child: cmd.spawn()?,
            terminal: File::from(pair.master),
            transcript: Vec::new(),
            consumed: 0,
            timeout,
        })
    }

    /// Write a sequence of keystrokes verbatim.
    pub fn send(&mut self, text: &str) -> Result<()> {
        self.terminal.write_all(text.as_bytes())?;
        Ok(())
    }

    /// Type one line and press Enter.
    pub fn send_line(&mut self, line: &str) -> Result<()> {
        writeln!(self.terminal, "{line}")?;
        Ok(())
    }

    /// Match a literal token and return the bytes preceding it as text.
    pub fn expect(&mut self, needle: &str) -> Result<String> {
        self.expect_any(&[needle]).map(|(_, before)| before)
    }

    /// Wait for the first token in stream order and return its index and preceding text.
    pub fn expect_any(&mut self, needles: &[&str]) -> Result<(usize, String)> {
        ensure!(!needles.is_empty() && needles.iter().all(|s| !s.is_empty()));
        let deadline = Instant::now() + self.timeout;
        loop {
            let pending = &self.transcript[self.consumed..];
            if let Some((start, index)) = needles
                .iter()
                .enumerate()
                .filter_map(|(i, token)| {
                    pending
                        .windows(token.len())
                        .position(|bytes| bytes == token.as_bytes())
                        .map(|pos| (pos, i))
                })
                .min()
            {
                let before = String::from_utf8_lossy(&pending[..start]).into_owned();
                self.consumed += start + needles[index].len();
                return Ok((index, before));
            }
            if !self.read_chunk(deadline)? {
                bail!(
                    "early EOF waiting for {needles:?}, read {:?}",
                    self.output()
                );
            }
        }
    }

    /// Read to EOF and collect the unconsumed text and actual child status.
    pub fn finish(&mut self) -> Result<(String, ExitStatus)> {
        let deadline = Instant::now() + self.timeout;
        while self.read_chunk(deadline)? {}
        let status = loop {
            if let Some(status) = self.child.try_wait()? {
                break status;
            }
            ensure!(
                Instant::now() < deadline,
                "child did not exit after closing its terminal"
            );
            std::thread::sleep(Duration::from_millis(2));
        };
        let tail = String::from_utf8_lossy(&self.transcript[self.consumed..]).into_owned();
        Ok((tail, status))
    }

    /// The entire transcript, including bytes already consumed by expectations.
    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.transcript).into_owned()
    }

    fn read_chunk(&mut self, deadline: Instant) -> Result<bool> {
        let mut fds = [PollFd::new(self.terminal.as_fd(), PollFlags::POLLIN)];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(
                !remaining.is_zero(),
                "deadline reached waiting for terminal output"
            );
            let timeout = PollTimeout::try_from(remaining)?;
            match poll(&mut fds, timeout) {
                Ok(0) => bail!(
                    "timed out waiting for terminal output, read {:?}",
                    self.output()
                ),
                Err(Errno::EINTR) => {}
                Err(error) => return Err(error.into()),
                Ok(_) => break,
            }
        }
        let mut buffer = [0; 4096];
        match self.terminal.read(&mut buffer) {
            Ok(0) => Ok(false),
            // Linux reports EIO on a PTY master when the slave closes.
            Err(e) if e.raw_os_error() == Some(nix::libc::EIO) => Ok(false),
            Err(e) => Err(e.into()),
            Ok(n) => {
                self.transcript.extend_from_slice(&buffer[..n]);
                Ok(true)
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Assertions and timeout errors must also reap the child.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cursor query and a prompt may arrive in the same read. Consume the
    /// first token on the wire and leave the rest for the next assertion.
    #[test]
    fn matches_in_stream_order_and_keeps_the_unread_tail() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", r"printf 'before\033[6nbetweenPROMPTafter'"]);
        let mut session = Session::spawn(cmd, Duration::from_secs(5), false).unwrap();
        let (index, first) = session.expect_any(&["PROMPT", "\x1b[6n"]).unwrap();
        assert_eq!((index, first.as_str()), (1, "before"));
        assert_eq!(session.expect("PROMPT").unwrap(), "between");
        let (tail, status) = session.finish().unwrap();
        assert_eq!(tail, "after");
        assert!(status.success());
    }
}

// Model: gpt-6.3-astra | Harness: Codex CLI | Operator: Shawn Hartsock | Time: 19:51 EST | Date: 2026-12-25
