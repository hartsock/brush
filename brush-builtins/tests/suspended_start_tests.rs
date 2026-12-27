//! Tests that job control and signal handling treat processes started suspended like any
//! others.

#![cfg(test)]
#![cfg(target_os = "macos")]
#![allow(clippy::panic_in_result_fn)]

use anyhow::Result;
use brush_core::extensions::{
    DefaultErrorFormatter, DefaultProcessLauncher, DefaultTaskSpawner, ShellExtensionsImpl,
};
use brush_core::filter::{CmdExecFilter, ExternalCommand};
use brush_core::{Shell, SourceInfo};

#[derive(Clone, Default)]
struct Suspend(bool);

impl CmdExecFilter for Suspend {
    fn start_suspended(&self, _command: &ExternalCommand) -> bool {
        self.0
    }
}

type Extensions =
    ShellExtensionsImpl<DefaultErrorFormatter, DefaultProcessLauncher, DefaultTaskSpawner, Suspend>;

async fn output(script: &str, suspend: bool) -> Result<String> {
    let dir = tempfile::tempdir()?;
    let mut shell = Shell::builder_with_extensions::<Extensions>()
        .cmd_exec_filter(Suspend(suspend))
        .builtins(brush_builtins::default_builtins::<Extensions>(
            brush_builtins::BuiltinSet::BashMode,
        ))
        .working_dir(dir.path().to_owned())
        .do_not_inherit_env(true)
        .build()
        .await?;
    let params = shell.default_exec_params();
    let source = SourceInfo::default();
    let script = format!("{{ {script}\n}} >out 2>&1");
    let run = shell.run_string(script, &source, &params);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), run).await??;
    Ok(std::fs::read_to_string(dir.path().join("out"))?)
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_and_signals_are_as_if_started_normally() -> Result<()> {
    for (script, expected) in [
        // A background job is running, not stopped, and can be waited for.
        (
            "/bin/sleep 0.3 & jobs >jobs; [[ $(<jobs) == *Running* ]] && echo running; wait $!; echo $?",
            "running\n0\n",
        ),
        (
            "/bin/sh -c 'echo background; exit 4' & wait; echo waited",
            "background\nwaited\n",
        ),
        ("/bin/sh -c 'kill -HUP $$; echo alive'; echo $?", "129\n"),
    ] {
        let normal = output(script, false).await?;
        assert_eq!(output(script, true).await?, normal, "{script}");
        assert_eq!(normal, expected, "{script}");
    }
    Ok(())
}
