use brush_core::{ExecutionResult, builtins};
use std::io::Write;

/// (*EXPERIMENTAL*) Serializes the current shell state to JSON and writes it to stdout.
/// Beware that the serialized state may include sensitive information, such as any
/// secrets stored in shell variables or referenced in command history.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct SaveCommand {}

brush_winnow_args_adapter::impl_parse_args!(SaveCommand);

// Only a shell whose installed policies can be serialized can be saved; there's no
// falling back to a snapshot without them.
impl<SE: brush_core::ShellExtensions> builtins::Builtin<SE> for SaveCommand
where
    brush_core::Shell<SE>: serde::Serialize,
{
    type Error = brush_core::Error;

    async fn execute(
        self,
        context: brush_core::ExecutionContext<'_, SE>,
    ) -> Result<ExecutionResult, Self::Error> {
        let serialized_str = serde_json::to_string(&context.shell).map_err(|e| {
            brush_core::Error::from(brush_core::ErrorKind::InternalError(e.to_string()))
        })?;

        writeln!(context.stdout(), "{serialized_str}")?;

        Ok(ExecutionResult::success())
    }
}
