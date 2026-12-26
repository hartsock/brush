//! A per-process restriction must stay off the shell's thread and precede the effect.
#![cfg(test)]
#![cfg(unix)]
#![allow(clippy::panic_in_result_fn)]

use brush_core::extensions::{
    DefaultErrorFormatter, DefaultProcessLauncher, DefaultTaskSpawner, ShellExtensionsImpl,
};
use brush_core::filter::{
    CmdExecFilter, CmdExecFilterExt as _, ExternalCommand, FilterStack, SpawnSetup,
};
use brush_core::{ErrorKind, Shell};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

type Observations = Arc<Mutex<Vec<(u8, ThreadId)>>>;

#[derive(Clone, Default)]
struct Setup {
    calls: Observations,
    order: u8,
    reject: bool,
}

impl CmdExecFilter for Setup {
    fn spawn_setup(&self, command: &ExternalCommand) -> Option<SpawnSetup> {
        if command.program() != "/bin/sh" {
            return None;
        }
        let state = self.clone();
        Some(Box::new(move || {
            state
                .calls
                .lock()
                .unwrap()
                .push((state.order, thread::current().id()));
            if state.reject {
                return Err(ErrorKind::PermissionDenied.into());
            }
            Ok(())
        }))
    }
}

type Extensions = ShellExtensionsImpl<
    DefaultErrorFormatter,
    DefaultProcessLauncher,
    DefaultTaskSpawner,
    FilterStack<Setup, Setup>,
>;

async fn fixture(
    calls: &Observations,
    dir: &std::path::Path,
    reject: bool,
) -> anyhow::Result<Shell<Extensions>> {
    let filter = |order, reject| Setup {
        order,
        reject,
        calls: calls.clone(),
    };
    Ok(Shell::builder_with_extensions::<Extensions>()
        .cmd_exec_filter(filter(1, reject).and_then(filter(2, false)))
        .working_dir(dir.to_owned())
        .build()
        .await?)
}

/// Every filter must narrow the same child without affecting later commands.
/// Use the external true command shared by the Unix fixtures. On macOS
/// /bin/true does not exist, so that path failed after the first child.
#[tokio::test]
async fn setup_is_scoped_and_composes_in_authorization_order() -> anyhow::Result<()> {
    let calls = Observations::default();
    let dir = tempfile::tempdir()?;
    let mut shell = fixture(&calls, dir.path(), false).await?;
    let params = shell.default_exec_params();
    let result = shell
        .run_string(
            "/bin/sh -c 'echo reached > mark' && /usr/bin/true",
            &brush_core::SourceInfo::default(),
            &params,
        )
        .await?;
    assert!(result.is_success());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("mark"))?,
        "reached\n"
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, 1);
    assert_eq!(calls[1].0, 2);
    assert_eq!(calls[0].1, calls[1].1);
    assert_ne!(calls[0].1, thread::current().id());
    drop(calls);
    Ok(())
}

/// A rejected setup must stop before either the program or the second setup runs.
#[tokio::test]
async fn setup_failure_is_terminal_and_has_no_process_effect() -> anyhow::Result<()> {
    let calls = Observations::default();
    let dir = tempfile::tempdir()?;
    let mut shell = fixture(&calls, dir.path(), true).await?;
    let params = shell.default_exec_params();
    let result = shell
        .run_string(
            "/bin/sh -c 'echo unexpected > mark'; /bin/sh -c 'echo later > next'",
            &brush_core::SourceInfo::default(),
            &params,
        )
        .await;
    assert!(!dir.path().join("mark").exists());
    assert!(!dir.path().join("next").exists());
    assert!(result.is_err_and(|err| err.is_terminating()));
    assert_eq!(calls.lock().unwrap().len(), 1);
    Ok(())
}

// Model: gpt-6.3-astra | Harness: Codex CLI | Operator: Shawn Hartsock | Time: 18:11 EST | Date: 2026-12-26
