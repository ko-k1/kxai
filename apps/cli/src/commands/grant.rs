//! `koteli-cli grant`: check a signed capability grant (I-058 S2).

use std::io::{Read, Write};

use clap::Subcommand;
use koteli_protocol::GrantVerifyResult;

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, GrantGateway};
use crate::output::format::OutputFormat;

#[derive(Subcommand)]
pub enum GrantCommand {
    /// Whether a KOTELI_GRANT token is valid, what it grants, and why not
    Check {
        /// The token, or `-` to read it from standard input
        token: String,
    },
}

pub async fn handle_grant(command: GrantCommand, output: OutputFormat) -> CliResult<()> {
    let GrantCommand::Check { token } = command;
    let token = if token == "-" {
        let mut read = String::new();
        std::io::stdin()
            .read_to_string(&mut read)
            .map_err(CliError::internal)?;
        read
    } else {
        token
    };
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    check(&mut gateway, token.trim(), output, &mut stdout).await
}

async fn check(
    gateway: &mut impl GrantGateway,
    token: &str,
    format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let result = gateway.verify_grant(token).await?;
    match format {
        OutputFormat::Json => {
            serde_json::to_writer(&mut *output, &result).map_err(CliError::internal)?;
            writeln!(output).map_err(CliError::internal)?;
        }
        OutputFormat::Text => write!(output, "{}", text(&result)).map_err(CliError::internal)?,
    }
    // WHY an operation failure: a script asking whether to trust a token
    // reads the exit code, not the text.
    if result.valid {
        Ok(())
    } else {
        Err(CliError::OperationFailed(format!(
            "the grant is not valid: {}",
            result.reason.as_deref().unwrap_or("unknown")
        )))
    }
}

fn text(result: &GrantVerifyResult) -> String {
    let mut lines = vec![if result.valid {
        "Valid grant".to_owned()
    } else {
        format!(
            "Not valid: {}",
            result.reason.as_deref().unwrap_or("unknown")
        )
    }];
    if !result.node.is_empty() {
        lines.push(format!("  node     {}", result.node));
        lines.push(format!("  task     {}", result.task));
        lines.push(format!("  agent    {}", result.agent));
        lines.push(format!("  grants   {}", result.grants.join(", ")));
        lines.push(format!("  expires  {}", result.expires_at));
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    struct Answer(GrantVerifyResult);

    #[async_trait]
    impl GrantGateway for Answer {
        async fn verify_grant(&mut self, _: &str) -> CliResult<GrantVerifyResult> {
            Ok(self.0.clone())
        }
    }

    fn result(valid: bool) -> GrantVerifyResult {
        GrantVerifyResult {
            valid,
            reason: (!valid).then(|| "mac does not match".into()),
            node: "node-1".into(),
            agent: "agent-1".into(),
            task: "task-1".into(),
            grants: vec!["write:src/a.rs".into(), "execute".into()],
            expires_at: "2026-11-28T00:00:00+00:00".into(),
        }
    }

    #[tokio::test]
    async fn a_valid_grant_is_described_and_an_invalid_one_fails_with_why() {
        let mut out = Vec::new();
        check(&mut Answer(result(true)), "t", OutputFormat::Text, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with("Valid grant\n  node     node-1\n"),
            "{text}"
        );
        assert!(text.contains("grants   write:src/a.rs, execute"));

        let mut out = Vec::new();
        let error = check(
            &mut Answer(result(false)),
            "t",
            OutputFormat::Text,
            &mut out,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, CliError::OperationFailed(_)));
        assert!(
            String::from_utf8(out)
                .unwrap()
                .starts_with("Not valid: mac does not match")
        );
    }
}
