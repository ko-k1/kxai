//! `koteli-cli start` was removed: it ran a runtime with no listener, which
//! no client could reach and nothing gave work. For one migration release the
//! command still parses any old invocation and says what to do instead,
//! exiting with the invalid-input status.

use clap::Args;

use crate::error::{CliError, CliResult};

/// Any old invocation, whatever its flags.
#[derive(Args)]
pub struct StartCommand {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
    args: Vec<String>,
}

pub fn handle_start(_: StartCommand) -> CliResult<()> {
    Err(CliError::InvalidInput(
        "`koteli-cli start` was removed: it ran a runtime no client could reach. Run `kotelid` \
         for the daemon every client connects to. See docs/migrations/2026-12-cli-commands.md"
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Start {
        #[command(flatten)]
        command: StartCommand,
    }

    #[test]
    fn starting_is_refused_with_guidance_whatever_the_flags() {
        let old = [
            "start",
            "--workers",
            "2",
            "--llm-api-key",
            "k",
            "--repo-path",
            ".",
        ];
        let command = Start::try_parse_from(old).unwrap().command;

        let error = handle_start(command).unwrap_err();

        assert!(matches!(error, CliError::InvalidInput(_)));
        assert!(error.to_string().contains("kotelid"), "{error}");
    }
}
