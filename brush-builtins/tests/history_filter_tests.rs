//! Tests that writing history to a file is subject to the shell's file-open filter.

#![cfg(test)]
#![cfg(any(unix, windows))]
#![allow(clippy::panic_in_result_fn)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use brush_core::extensions::{
    DefaultErrorFormatter, DefaultProcessLauncher, DefaultTaskSpawner, ShellExtensions,
    ShellExtensionsImpl,
};
use brush_core::filter::{
    FileOpenAccess, FileOpenFilter, FileOpenParams, NoOpCmdExecFilter, NoOpSourceFilter,
};
use brush_core::history::{History, Item};
use brush_core::{Error, ErrorKind, Shell, ShellVariable};

/// Records the opens it's asked about, and denies writes if told to.
#[derive(Clone, Default)]
struct Policy {
    deny_writes: bool,
    seen: Arc<Mutex<Vec<(PathBuf, FileOpenAccess)>>>,
}

impl FileOpenFilter for Policy {
    fn pre_open_file<SE: ShellExtensions>(
        &self,
        params: FileOpenParams<'_, SE>,
    ) -> Result<(), Error> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((params.path.into(), params.access));
        if self.deny_writes && params.access != FileOpenAccess::Read {
            return Err(Error::from(ErrorKind::PermissionDenied).into_terminating());
        }
        Ok(())
    }
}

type Extensions = ShellExtensionsImpl<
    DefaultErrorFormatter,
    DefaultProcessLauncher,
    DefaultTaskSpawner,
    NoOpCmdExecFilter,
    NoOpSourceFilter,
    Policy,
>;

/// An interactive shell in `dir`, with one unsaved history item.
async fn shell(dir: &Path, policy: &Policy) -> Result<Shell<Extensions>> {
    let mut history = History::default();
    history.add(Item::new("echo remembered"))?;
    let mut shell = Shell::builder_with_extensions::<Extensions>()
        .file_open_filter(policy.clone())
        .builtins(brush_builtins::default_builtins::<Extensions>(
            brush_builtins::BuiltinSet::BashMode,
        ))
        .profile(brush_core::ProfileLoadBehavior::Skip)
        .rc(brush_core::RcLoadBehavior::Skip)
        .working_dir(dir.to_owned())
        // Only an interactive shell has history. Keep the user's own out of it.
        .interactive(true)
        .do_not_inherit_env(true)
        .skip_well_known_vars(true)
        .build()
        .await?;
    *shell.history_mut().unwrap() = history;
    Ok(shell)
}

async fn run(shell: &mut Shell<Extensions>, script: &str) -> Result<(), Error> {
    let params = shell.default_exec_params();
    shell
        .run_string(script, &brush_core::SourceInfo::default(), &params)
        .await
        .map(|_| ())
}

#[tokio::test]
async fn a_denied_history_write_has_no_effect() -> Result<()> {
    for script in ["history -w saved", "history -a saved"] {
        let dir = tempfile::tempdir()?;
        let saved = dir.path().join("saved");
        std::fs::write(&saved, "untouched\n")?;
        let policy = Policy {
            deny_writes: true,
            ..Policy::default()
        };
        let result = run(&mut shell(dir.path(), &policy).await?, script).await;
        assert!(
            result.is_err_and(|error| error.is_terminating()),
            "{script}"
        );
        assert_eq!(std::fs::read_to_string(&saved)?, "untouched\n", "{script}");
        assert_eq!(
            *policy.seen.lock().unwrap(),
            [(saved, FileOpenAccess::Write)],
            "{script}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_allowed_history_write_is_relative_to_the_shell_s_directory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut shell = shell(dir.path(), &Policy::default()).await?;
    run(&mut shell, "history -w saved").await?;
    assert_eq!(
        std::fs::read_to_string(dir.path().join("saved"))?,
        "echo remembered\n"
    );
    Ok(())
}

#[tokio::test]
async fn saving_history_at_exit_is_subject_to_the_filter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let histfile = dir.path().join("histfile");
    let policy = Policy {
        deny_writes: true,
        ..Policy::default()
    };
    let mut shell = shell(dir.path(), &policy).await?;
    shell.env_mut().set_global(
        "HISTFILE",
        ShellVariable::new(histfile.to_string_lossy().into_owned()),
    )?;
    assert!(shell.save_history().is_err());
    assert!(!histfile.exists());
    Ok(())
}
