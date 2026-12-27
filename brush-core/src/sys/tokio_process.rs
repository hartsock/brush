//! Process management utilities

use std::{
    future::poll_fn,
    pin::pin,
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
};

use crate::{
    ExecutionResult, ShellFd,
    openfiles::OpenFiles,
    processes::{ChildProcess, LaunchRequest, ProcessGroup},
    sys::commands::{self, CommandExt, CommandFdInjectionExt, CommandFgControlExt},
};

pub(crate) type ProcessId = i32;

/// Returns the current process ID.
#[must_use]
pub fn id() -> u32 {
    std::process::id()
}

/// Starts a native child process.
///
/// # Arguments
///
/// * `command` - The process to start.
pub(crate) fn spawn(command: LaunchRequest) -> std::io::Result<ChildProcess> {
    let process_group = command.process_group;
    // See `CreateOptions::kill_external_commands_on_drop` (false for ordinary shells).
    let kill_on_drop = command.kill_on_drop;

    let start_suspended = command.start_suspended;

    #[cfg(target_os = "macos")]
    let command = {
        let argv0 = start_suspended.then(|| command.argv0.clone());
        let mut command = compose_std_command(command)?;
        // This has to come last, after everything else that the process does first.
        if let Some(argv0) = argv0 {
            crate::sys::unix::suspended_start::start_suspended(&mut command, &argv0)?;
        }
        command
    };
    #[cfg(not(target_os = "macos"))]
    let command = {
        if start_suspended {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "processes can't be started suspended on this platform",
            ));
        }
        compose_std_command(command)?
    };

    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(kill_on_drop);
    #[cfg_attr(
        not(target_os = "macos"),
        expect(unused_mut, reason = "only killed there")
    )]
    let mut child = command.spawn()?;

    #[expect(clippy::cast_possible_wrap)]
    let pid = child.id().map(|id| id as ProcessId);
    if pid.is_none() {
        tracing::warn!("could not retrieve pid for child process");
    }

    #[cfg(target_os = "macos")]
    if start_suspended {
        let confirmed = pid
            .ok_or_else(|| std::io::Error::other("no process ID"))
            .and_then(crate::sys::unix::suspended_start::confirm_suspended);
        if let Err(error) = confirmed {
            child.start_kill()?;
            return Err(error);
        }
    }

    let pgid = match process_group {
        ProcessGroup::Inherit => None,
        ProcessGroup::Join(pgid) => Some(pgid),
        ProcessGroup::New { .. } | ProcessGroup::NewSession => pid,
    };

    // The child is shared by the future that waits for it and the means to kill it, so
    // that it can be killed without having to know that its ID is still its own. Neither
    // holds the lock for longer than a poll; `wait` may be started over at any time.
    let waited = Arc::new(Mutex::new(child));
    let killed = waited.clone();
    let exited = async move {
        let status = poll_fn(|cx| {
            let mut child = waited.lock().unwrap_or_else(PoisonError::into_inner);
            let status = pin!(child.wait()).poll(cx);
            drop(child);
            status
        })
        .await?;
        Ok(ExecutionResult::from(status))
    };
    let start_kill = move || {
        killed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .start_kill()
    };
    let child = ChildProcess::from_future(exited).native_child(pid, pgid, start_kill);
    Ok(if start_suspended {
        child.started_suspended()
    } else {
        child
    })
}

/// Replaces the current process with a new one. Returns only if that fails, with
/// the reason why.
///
/// # Arguments
///
/// * `command` - The process to replace the current one with.
pub(crate) fn exec(command: LaunchRequest) -> std::io::Error {
    match compose_std_command(command) {
        Ok(command) => commands::exec(command),
        Err(err) => err,
    }
}

/// Composes the `std::process::Command` that starts a process.
pub(crate) fn compose_std_command(
    command: LaunchRequest,
) -> std::io::Result<std::process::Command> {
    let mut cmd = std::process::Command::new(command.program);

    // Override argv[0].
    // NOTE: Not supported on all platforms.
    cmd.arg0(command.argv0);
    cmd.args(command.args);
    cmd.current_dir(command.working_dir);
    cmd.env_clear();
    cmd.envs(command.env);

    // A closed standard stream gets the null device.
    // TODO(redirection): close it instead, as bash does (e.g., with a `pre_exec`
    // on Unix), so that the process fails to use it.
    let mut open_files = command.open_files;
    cmd.stdin(take_stdio(&mut open_files, OpenFiles::STDIN_FD)?);
    cmd.stdout(take_stdio(&mut open_files, OpenFiles::STDOUT_FD)?);
    cmd.stderr(take_stdio(&mut open_files, OpenFiles::STDERR_FD)?);

    cmd.inject_fds(open_files.iter_fds().map(|(fd, file)| (fd, file.clone())))
        .map_err(std::io::Error::other)?;

    match command.process_group {
        ProcessGroup::Inherit => {}
        ProcessGroup::Join(pgid) => {
            cmd.process_group(pgid);
        }
        ProcessGroup::New { take_foreground } => {
            cmd.process_group(0);
            if take_foreground {
                cmd.take_foreground();
            }
        }
        // setsid() makes a new process group too.
        ProcessGroup::NewSession => cmd.lead_session(),
    }

    Ok(cmd)
}

/// Takes the file for standard stream `fd` out of `open_files`, for the process
/// to have as that stream: the null device if it's closed.
fn take_stdio(open_files: &mut OpenFiles, fd: ShellFd) -> std::io::Result<Stdio> {
    match open_files.remove_fd(fd) {
        Some(file) => commands::stdio_for(file),
        None => Ok(Stdio::null()),
    }
}
