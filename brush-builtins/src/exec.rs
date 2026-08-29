use std::borrow::Cow;

use brush_core::{
    ErrorKind, ExecutionExitCode, ExecutionResult, builtins, commands,
    extensions::ProcessLauncher as _,
    filter::{CmdExecFilter as _, ExternalCmdParams, ExternalCommand, PreFilterResult},
    results::ExecutionWaitResult,
};

/// Exec the provided command.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct ExecCommand {
    /// Exec command with an empty environment.
    #[arg(short = 'c')]
    empty_environment: bool,

    /// Exec command as a login shell.
    #[arg(short = 'l')]
    exec_as_login: bool,

    /// Pass given name as zeroth argument to command.
    #[arg(short = 'a', value_name = "NAME", allow_hyphen_values)]
    name_for_argv0: Option<String>,

    /// Command and args.
    #[arg(positional, double_dash = "automatic")]
    args: Vec<String>,
}

brush_winnow_args_adapter::impl_parse_args!(ExecCommand);

impl<SE: brush_core::ShellExtensions> builtins::Builtin<SE> for ExecCommand {
    type Error = brush_core::Error;

    async fn execute(
        self,
        context: brush_core::ExecutionContext<'_, SE>,
    ) -> Result<ExecutionResult, Self::Error> {
        if self.args.is_empty() {
            // When no arguments are present, then there's nothing for us to execute -- but we need
            // to ensure that any redirections setup for this builtin get applied to the calling
            // shell instance.
            #[allow(clippy::needless_collect)]
            let fds: Vec<_> = context.iter_fds().collect();

            context.shell.replace_open_files(fds.into_iter());
            return Ok(ExecutionResult::success());
        }

        // If we know we're already running in a subshell, then `exec`ing is actually
        // unsafe, since it would also replace the *parent* shell instance. We instead
        // delegate to the `command` builtin to perform the execution, with an expectation
        // of returning.
        if context.shell.is_subshell() {
            if self.empty_environment || self.exec_as_login || self.name_for_argv0.is_some() {
                return brush_core::error::unimp("exec with options in subshell not yet supported");
            }

            let cmd_cmd = crate::command::CommandCommand {
                command_and_args: self.args.clone(),
                ..Default::default()
            };

            return cmd_cmd.execute(context).await;
        }

        let mut argv0 = Cow::Borrowed(self.name_for_argv0.as_ref().unwrap_or(&self.args[0]));

        if self.exec_as_login {
            argv0 = Cow::Owned(std::format!("-{argv0}"));
        }

        // `exec` replaces this process image outright, so it never reaches
        // `commands::execute_external_command` and is not covered by the filtering applied
        // there. Run the same `pre_external_cmd` filter here, before the launcher replaces the process.
        //
        // The program is resolved first, as running it as a command would, so the filter is
        // shown the executable that will actually run.
        let Some(program) = context.shell.resolve_external_command(&self.args[0]) else {
            return Ok(ExecutionExitCode::NotFound.into());
        };

        let mut ext_cmd = ExternalCommand::new(&program);
        for arg in &self.args[1..] {
            ext_cmd.arg(arg);
        }

        let filter_params = ExternalCmdParams::new(context.shell, ext_cmd);
        let ext_cmd = match context
            .shell
            .cmd_exec_filter()
            .pre_external_cmd(filter_params)
            .await
        {
            PreFilterResult::Continue(params) => params.command,
            // A filter short-circuited. A denial is the `Err` case and is the point of this
            // hook; an `Ok` spawn result is unusual here but is honored rather than dropped.
            PreFilterResult::Return(output) => {
                let spawn_result = output?;
                return match spawn_result.wait().await? {
                    ExecutionWaitResult::Completed(result) => Ok(result),
                    ExecutionWaitResult::Stopped(_) => brush_core::error::unimp(
                        "filter returned a stopped process from the exec builtin",
                    ),
                };
            }
            // `PreFilterResult` is `#[non_exhaustive]`. This site is about to replace the
            // process image, so an unrecognized decision must fail closed and loudly rather
            // than be guessed at as "continue".
            _ => {
                return brush_core::error::unimp(
                    "unrecognized pre_external_cmd filter result at the exec builtin; \
                     refusing to replace the process image",
                );
            }
        };

        let program_to_launch = std::path::PathBuf::from(ext_cmd.program());
        let filtered_args: Vec<String> = ext_cmd
            .args()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();

        let request = commands::compose_launch_request(
            &context,
            &program_to_launch,
            argv0.as_str(),
            filtered_args.as_slice(),
            if self.empty_environment {
                commands::ProgramEnvironment::Empty
            } else {
                commands::ProgramEnvironment::Exported
            },
        );

        let exec_error = context.shell.process_launcher().exec(request);

        if exec_error.kind() == std::io::ErrorKind::NotFound {
            Ok(ExecutionExitCode::NotFound.into())
        } else {
            Err(ErrorKind::from(exec_error).into())
        }
    }
}
