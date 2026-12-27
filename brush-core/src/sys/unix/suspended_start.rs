//! Starting a process suspended, on macOS: with its program loaded, but none of that
//! program's code run until the process is continued.
//!
//! The standard library ends a new process's setup with `execvp`, which has no such mode.
//! `posix_spawn` has one, and, with `POSIX_SPAWN_SETEXEC`, replaces the calling process as
//! `execvp` does. So the last thing the new process is given to run before `execvp` is a
//! call to that; `execvp` itself is never reached.

use std::ffi::{CString, OsStr, c_char, c_int};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::sys::process::ProcessId;

/// How long to wait for a new process to be seen as stopped. That it is follows from it
/// having been started, so running out of time means something is wrong.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Has `command` start its process suspended. Nothing may be added to `command` after this:
/// it wouldn't be part of the process.
///
/// # Arguments
///
/// * `command` - The command, with a cleared environment.
/// * `argv0` - The command's `argv[0]`, which can't be read back from it.
pub(crate) fn start_suspended(command: &mut Command, argv0: &OsStr) -> io::Result<()> {
    let image = Image::new(command, argv0)?;
    // SAFETY:
    // The function runs in the forked child, where only async-signal-safe calls may be
    // made. Everything `replace_process` needs was allocated above.
    unsafe {
        command.pre_exec(move || Err(image.replace_process()));
    }
    Ok(())
}

/// Checks that a process started by a command given to [`start_suspended`] is suspended.
/// It's also fine for it to have been killed.
///
/// # Arguments
///
/// * `pid` - The ID of the process, a child that wasn't waited for yet.
pub(crate) fn confirm_suspended(pid: ProcessId) -> io::Result<()> {
    let id = libc::id_t::try_from(pid).map_err(io::Error::other)?;
    let deadline = Instant::now() + STOP_TIMEOUT;
    loop {
        // SAFETY: all-zeroes is a valid `siginfo_t`.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // `WNOWAIT` leaves what's found for others to wait for.
        let options = libc::WSTOPPED | libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        // SAFETY: `info` is valid for writes for the duration of the call.
        if unsafe { libc::waitid(libc::P_PID, id, &raw mut info, options) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if info.si_pid == pid {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "process did not start suspended",
            ));
        }
        std::thread::sleep(Duration::from_micros(100));
    }
}

/// What to replace a process with.
struct Image {
    program: CString,
    args: CStrings,
    env: CStrings,
    attributes: Attributes,
}

impl Image {
    fn new(command: &Command, argv0: &OsStr) -> io::Result<Self> {
        let args = std::iter::once(argv0).chain(command.get_args());
        let env = command.get_envs().filter_map(|(name, value)| {
            let mut entry = name.as_bytes().to_vec();
            entry.push(b'=');
            entry.extend_from_slice(value?.as_bytes());
            Some(entry)
        });

        Ok(Self {
            program: CString::new(command.get_program().as_bytes())?,
            args: CStrings::new(args.map(OsStr::as_bytes))?,
            env: CStrings::new(env)?,
            attributes: Attributes::new()?,
        })
    }

    /// Replaces the calling process, leaving the new one suspended. Returns only if that
    /// fails, with the reason why. Async-signal-safe.
    fn replace_process(&self) -> io::Error {
        // Like the standard library, have the new environment in place first, for a `PATH`
        // search to use.
        // SAFETY: this only returns where the environment's pointer is.
        let environment = unsafe { libc::_NSGetEnviron() };
        // SAFETY: this is a forked child, so there's no other thread to be using it, and
        // `self` lasts until the process is replaced or exits.
        unsafe { *environment = self.env.as_ptr().cast_mut() };

        // `posix_spawnp`, not `posix_spawn`: like `execvp`, it has `/bin/sh` run a script
        // that names no interpreter.
        // SAFETY: the strings and arrays are null-terminated, and live as long as `self`; the
        // attributes are initialized; and there may be no process ID to write or file actions.
        let error = unsafe {
            libc::posix_spawnp(
                std::ptr::null_mut(),
                self.program.as_ptr(),
                std::ptr::null(),
                &raw const self.attributes.0,
                self.args.as_ptr(),
                self.env.as_ptr(),
            )
        };
        io::Error::from_raw_os_error(error)
    }
}

/// A null-terminated array of C strings.
struct CStrings {
    pointers: Vec<*mut c_char>,
    /// What `pointers` points to.
    _strings: Vec<CString>,
}

// SAFETY: the pointers are to memory that this owns and never changes.
unsafe impl Send for CStrings {}
// SAFETY: as above.
unsafe impl Sync for CStrings {}

impl CStrings {
    fn new(strings: impl Iterator<Item = impl Into<Vec<u8>>>) -> io::Result<Self> {
        let strings = strings.map(CString::new).collect::<Result<Vec<_>, _>>()?;
        let pointers = strings
            .iter()
            .map(|string| string.as_ptr().cast_mut())
            .chain(std::iter::once(std::ptr::null_mut()))
            .collect();
        Ok(Self {
            pointers,
            _strings: strings,
        })
    }

    const fn as_ptr(&self) -> *const *mut c_char {
        self.pointers.as_ptr()
    }
}

/// The attributes to replace a process with: suspended, and otherwise as `execvp` would.
struct Attributes(libc::posix_spawnattr_t);

// SAFETY: the attributes are owned by this, and never change once made.
unsafe impl Send for Attributes {}
// SAFETY: as above.
unsafe impl Sync for Attributes {}

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut attributes: libc::posix_spawnattr_t = std::ptr::null_mut();
        // SAFETY: `attributes` is valid for writes.
        check(unsafe { libc::posix_spawnattr_init(&raw mut attributes) })?;
        let mut attributes = Self(attributes);

        let flags = libc::POSIX_SPAWN_SETEXEC | libc::POSIX_SPAWN_START_SUSPENDED;
        let flags = libc::c_short::try_from(flags).map_err(io::Error::other)?;
        // SAFETY: the attributes were initialized above.
        check(unsafe { libc::posix_spawnattr_setflags(&raw mut attributes.0, flags) })?;
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the attributes were initialized, and aren't used again.
        unsafe { libc::posix_spawnattr_destroy(&raw mut self.0) };
    }
}

/// Translates what a `posix_spawn` function returns.
fn check(error: c_int) -> io::Result<()> {
    if error == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error))
    }
}
