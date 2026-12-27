//! Real processes started suspended: they must run nothing until they're registered, and
//! otherwise be just as ones started normally.
#![cfg(test)]
#![cfg(target_os = "macos")]
#![allow(clippy::panic_in_result_fn)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use brush_core::extensions::{
    DefaultErrorFormatter, DefaultProcessLauncher, DefaultTaskSpawner, ProcessLauncher,
    ShellExtensionsImpl,
};
use brush_core::filter::{CmdExecFilter, ExternalCommand, SpawnSetup};
use brush_core::processes::{ChildProcess, LaunchRequest};
use brush_core::{Error, ErrorKind, Shell, SourceInfo};

type Extensions<PL = DefaultProcessLauncher> =
    ShellExtensionsImpl<DefaultErrorFormatter, PL, DefaultTaskSpawner, Gate>;

/// How long a hook gives a process that isn't suspended to do something. Only a test that
/// should fail depends on it being long enough.
const HEAD_START: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Verdict {
    #[default]
    Accept,
    Reject,
    Hang,
}

/// What the hook saw of a process.
#[derive(Clone, Debug)]
struct Seen {
    pid: i32,
    image: Option<PathBuf>,
    /// Whether the process had made the marker file.
    acted: bool,
}

/// Starts commands suspended, or not, and watches them being registered.
#[derive(Clone, Default)]
struct Gate {
    start_suspended: bool,
    /// Whether to also have a setup function, which has processes started from another thread.
    with_setup: bool,
    head_start: Duration,
    verdict: Verdict,
    marker: PathBuf,
    seen: Arc<Mutex<Vec<Seen>>>,
    hanging: Arc<tokio::sync::Notify>,
}

impl CmdExecFilter for Gate {
    fn start_suspended(&self, _command: &ExternalCommand) -> bool {
        self.start_suspended
    }

    fn spawn_setup(&self, _command: &ExternalCommand) -> Option<SpawnSetup> {
        self.with_setup.then(|| Box::new(|| Ok(())) as SpawnSetup)
    }

    async fn external_cmd_spawned(
        &self,
        _command: &ExternalCommand,
        pid: Option<u32>,
    ) -> Result<(), Error> {
        let pid = i32::try_from(pid.unwrap()).unwrap();
        tokio::time::sleep(self.head_start).await;
        self.seen.lock().unwrap().push(Seen {
            pid,
            image: image_of(pid),
            acted: self.marker.exists(),
        });
        match self.verdict {
            Verdict::Accept => Ok(()),
            Verdict::Reject => Err(ErrorKind::PermissionDenied.into()),
            Verdict::Hang => {
                self.hanging.notify_one();
                std::future::pending().await
            }
        }
    }
}

/// Returns the program a process is running.
fn image_of(pid: i32) -> Option<PathBuf> {
    let mut path = vec![0_u8; 4096];
    // SAFETY: the buffer is valid for writes of the length given.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), 4096) };
    path.truncate(usize::try_from(length).ok().filter(|length| *length > 0)?);
    Some(String::from_utf8(path).ok()?.into())
}

fn exists(pid: i32) -> bool {
    // SAFETY: signal 0 only checks for the process.
    unsafe { libc::kill(pid, 0) == 0 }
}

async fn shell(dir: &Path, gate: &Gate) -> anyhow::Result<Shell<Extensions>> {
    Ok(Shell::builder_with_extensions::<Extensions>()
        .cmd_exec_filter(gate.clone())
        .working_dir(dir.to_owned())
        // Failures print the environment, so don't have the host's in it.
        .do_not_inherit_env(true)
        .build()
        .await?)
}

/// Runs a script, and returns its exit status, or else its error.
async fn run<PL: ProcessLauncher>(
    shell: &mut Shell<Extensions<PL>>,
    script: &str,
) -> Result<u8, Error> {
    let params = shell.default_exec_params();
    let source = SourceInfo::default();
    let run = shell.run_string(script, &source, &params);
    let result = tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .map_err(std::io::Error::from)??;
    Ok(result.exit_code.into())
}

fn marking_gate(dir: &Path, verdict: Verdict) -> Gate {
    Gate {
        start_suspended: true,
        head_start: HEAD_START,
        verdict,
        marker: dir.join("marker"),
        ..Gate::default()
    }
}

fn write_program(path: &Path, contents: &str, mode: u32) -> std::io::Result<()> {
    std::fs::write(path, contents)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[tokio::test]
async fn nothing_runs_before_registration_succeeds() -> anyhow::Result<()> {
    for with_setup in [false, true] {
        let dir = tempfile::tempdir()?;
        let gate = Gate {
            with_setup,
            ..marking_gate(dir.path(), Verdict::Accept)
        };
        let status = run(
            &mut shell(dir.path(), &gate).await?,
            "/usr/bin/touch marker",
        )
        .await?;
        assert_eq!(status, 0);
        assert!(gate.marker.exists(), "the process was never continued");

        let seen = gate.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].acted, "the process ran before it was registered");
        assert_eq!(seen[0].image.as_deref(), Some(Path::new("/usr/bin/touch")));
    }
    Ok(())
}

/// Without a head start for the hook, the process often would exit or go on to another
/// program first.
#[tokio::test]
async fn the_hook_sees_the_command_s_own_program() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let gate = Gate {
        start_suspended: true,
        ..Gate::default()
    };
    let mut shell = shell(dir.path(), &gate).await?;
    for _ in 0..100 {
        assert_eq!(run(&mut shell, "/usr/bin/true").await?, 0);
        assert_eq!(run(&mut shell, "/usr/bin/env /usr/bin/true").await?, 0);
    }
    let seen = gate.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 200);
    for (index, seen) in seen.iter().enumerate() {
        let expected = ["/usr/bin/true", "/usr/bin/env"][index % 2];
        assert_eq!(seen.image.as_deref(), Some(Path::new(expected)));
    }
    Ok(())
}

#[tokio::test]
async fn a_rejected_process_never_runs() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let gate = marking_gate(dir.path(), Verdict::Reject);
    let result = run(
        &mut shell(dir.path(), &gate).await?,
        "/usr/bin/touch marker",
    )
    .await;
    assert!(result.is_err_and(|error| error.is_terminating()));

    let pid = gate.seen.lock().unwrap()[0].pid;
    assert!(!exists(pid), "the process is still there");
    assert!(!gate.marker.exists(), "the process ran");
    Ok(())
}

#[tokio::test]
async fn a_process_whose_registration_is_cancelled_never_runs() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let gate = marking_gate(dir.path(), Verdict::Hang);
    let mut shell = shell(dir.path(), &gate).await?;
    tokio::select! {
        _ = run(&mut shell, "/usr/bin/touch marker") => anyhow::bail!("not registering"),
        () = gate.hanging.notified() => {}
    }

    let pid = gate.seen.lock().unwrap()[0].pid;
    let deadline = Instant::now() + Duration::from_secs(5);
    while exists(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!exists(pid), "the process is still there");
    assert!(!gate.marker.exists(), "the process ran");
    Ok(())
}

/// A launcher that ignores the request to start processes suspended.
#[derive(Clone, Default)]
struct IgnoringLauncher;

impl ProcessLauncher for IgnoringLauncher {
    fn spawn(&self, mut request: LaunchRequest) -> Result<ChildProcess, std::io::Error> {
        request.start_suspended = false;
        DefaultProcessLauncher.spawn(request)
    }
}

#[tokio::test]
async fn a_launcher_that_cannot_start_suspended_is_refused() -> anyhow::Result<()> {
    let gate = Gate {
        start_suspended: true,
        ..Gate::default()
    };
    let mut shell = Shell::builder_with_extensions::<Extensions<IgnoringLauncher>>()
        .cmd_exec_filter(gate.clone())
        .process_launcher(IgnoringLauncher)
        .build()
        .await?;
    let started = Instant::now();
    let result = run(&mut shell, "/bin/sleep 10").await;
    assert!(result.is_err_and(|error| error.is_terminating()));
    assert!(started.elapsed() < Duration::from_secs(5), "not killed");
    assert!(gate.seen.lock().unwrap().is_empty());
    Ok(())
}

/// Runs a script in a directory of its own, and returns what it wrote to `out` and `err`,
/// and its exit status.
async fn outcome(gate: &Gate, script: &str) -> anyhow::Result<(String, String, u8)> {
    let parent = tempfile::tempdir()?;
    // The same path each time, for the outcomes to be comparable.
    let dir = parent.path().join("dir");
    std::fs::create_dir(&dir)?;
    write_program(
        &dir.join("no_interpreter"),
        "echo \"$0|$*|$X\"; exit 3\n",
        0o755,
    )?;
    write_program(&dir.join("bad_interpreter"), "#!/nonexistent\n", 0o755)?;
    write_program(&dir.join("not_executable"), "#!/bin/sh\n", 0o644)?;
    write_program(&dir.join("empty"), "", 0o755)?;
    write_program(&dir.join("garbage"), "\u{1}\u{2}\0\u{3}", 0o755)?;
    let mut shell = shell(&dir, gate).await?;
    let status = run(&mut shell, &format!("{{ {script}\n}} >out 2>err")).await?;
    let read = |name: &str| -> anyhow::Result<String> {
        let parent = parent.path().to_string_lossy().into_owned();
        Ok(std::fs::read_to_string(dir.join(name))?.replace(&parent, "PARENT"))
    };
    Ok((read("out")?, read("err")?, status))
}

#[tokio::test]
async fn a_process_is_as_if_started_normally() -> anyhow::Result<()> {
    // What a process starts with: its blocked signals and its priority.
    const SELF: &str = "/bin/ps -o sigmask=,blocked=,nice= -p $$";

    // Ignored signals stay ignored. No other test here uses this one.
    // SAFETY: ignoring a signal installs no handler to run.
    unsafe { libc::signal(libc::SIGUSR1, libc::SIG_IGN) };
    let ignored = "/bin/sh -c 'kill -USR1 $$; echo alive; kill -USR2 $$; echo not reached'";
    let (out, _, status) = outcome(&Gate::default(), ignored).await?;
    assert_eq!((out.as_str(), status), ("alive\n", 128 + 31));

    let scripts = [
        ignored.to_owned(),
        // Status, arguments, environment and working directory.
        "/bin/sh -c 'exit 7'".to_owned(),
        "/bin/sh -c 'kill -TERM $$'".to_owned(),
        r#"/bin/sh -c 'printf "[%s]" "$0" "$@"' zero "" "a b" '*' $'\xff' é"#.to_owned(),
        "X=1 Y='a b' Z= /usr/bin/env".to_owned(),
        "/bin/pwd -P".to_owned(),
        format!("/bin/sh -c '{SELF}'"),
        // Descriptors.
        "/bin/cat <<< input".to_owned(),
        "/bin/sh -c 'echo three >&3; cat <&4' 3>&1 4<<< four".to_owned(),
        "/bin/ls /dev/fd 5</dev/null".to_owned(),
        "/bin/cat <&-".to_owned(),
        "/bin/sh -c 'echo to stderr >&2'".to_owned(),
        // Programs that don't start.
        "/nonexistent/program".to_owned(),
        "./missing".to_owned(),
        "missing".to_owned(),
        "./not_executable".to_owned(),
        "./bad_interpreter".to_owned(),
        "./garbage".to_owned(),
        "/usr".to_owned(),
        "/etc/hosts/program".to_owned(),
        format!("./{}", "x".repeat(300)),
        // Scripts for `/bin/sh` to run.
        "X=1 ./no_interpreter a 'b c'".to_owned(),
        "./empty".to_owned(),
        // Pipelines.
        "/usr/bin/yes | /usr/bin/head -n 3 | /usr/bin/wc -l".to_owned(),
        "/bin/echo a | /bin/cat | /bin/cat; /usr/bin/false | /usr/bin/true".to_owned(),
        "/bin/echo \"$(/bin/echo nested | /bin/cat)\"".to_owned(),
    ];

    for script in scripts {
        let normal = outcome(&Gate::default(), &script).await?;
        for with_setup in [false, true] {
            let gate = Gate {
                start_suspended: true,
                with_setup,
                ..Gate::default()
            };
            assert_eq!(normal, outcome(&gate, &script).await?, "{script}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_process_has_the_group_it_would_normally() -> anyhow::Result<()> {
    // SAFETY: this only returns an ID.
    let own_group = unsafe { libc::getpgrp() };
    for new_group in [false, true] {
        for start_suspended in [false, true] {
            let dir = tempfile::tempdir()?;
            let gate = Gate {
                start_suspended,
                ..Gate::default()
            };
            let mut shell = shell(dir.path(), &gate).await?;
            let mut params = shell.default_exec_params();
            if new_group {
                params.process_group_policy = brush_core::ProcessGroupPolicy::NewProcessGroup;
            }
            let script = "/bin/sh -c '/bin/ps -o pgid= -p $$' > group";
            let _ = shell
                .run_string(script, &SourceInfo::default(), &params)
                .await?;
            let group: i32 = std::fs::read_to_string(dir.path().join("group"))?
                .trim()
                .parse()?;
            let pid = gate.seen.lock().unwrap()[0].pid;
            assert_eq!(
                group,
                if new_group { pid } else { own_group },
                "new_group={new_group}, start_suspended={start_suspended}"
            );
        }
    }
    Ok(())
}

/// A process must not miss being continued, however soon that is after it starts.
#[tokio::test(flavor = "multi_thread")]
async fn no_process_is_left_suspended() -> anyhow::Result<()> {
    let runs = (0..8).map(|_| async {
        let gate = Gate {
            start_suspended: true,
            ..Gate::default()
        };
        let mut shell = shell(Path::new("/"), &gate).await?;
        for _ in 0..40 {
            let script = "/bin/echo a | /bin/cat | /usr/bin/grep -q a";
            anyhow::ensure!(run(&mut shell, script).await? == 0);
        }
        Ok(())
    });
    futures::future::try_join_all(runs).await?;
    Ok(())
}
