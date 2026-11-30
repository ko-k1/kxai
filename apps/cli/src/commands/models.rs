//! `koteli-cli models`: the models each usable provider serves, as
//! `provider/model` (I-082 S7).

use std::io::Write;

use clap::Args;
use koteli_protocol::{ModelListOrigin, ModelListParams, ModelListResult, ProviderSource};

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, ModelGateway};
use crate::output::format::OutputFormat;

#[derive(Args)]
pub struct ModelsCommand {
    /// Only this provider's models
    #[arg(long)]
    pub provider: Option<String>,
    /// Ask the providers again instead of using the daemon's cached lists
    #[arg(long)]
    pub refresh: bool,
}

pub async fn handle_models(command: ModelsCommand, output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    let params = ModelListParams {
        provider: command.provider,
        refresh: command.refresh,
    };
    print_models(&mut gateway, params, output, &mut stdout).await
}

async fn print_models(
    gateway: &mut impl ModelGateway,
    params: ModelListParams,
    format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let result = gateway.list_models(params).await?;
    match format {
        OutputFormat::Json => {
            serde_json::to_writer(&mut *output, &result).map_err(CliError::internal)?;
            writeln!(output).map_err(CliError::internal)
        }
        OutputFormat::Text => output
            .write_all(text(&result).as_bytes())
            .map_err(CliError::internal),
    }
}

/// One header per provider (`groq (login)`, `* openai (daemon)` for the
/// default), then its models as `provider/model`, then why its own list
/// could not be read.
fn text(result: &ModelListResult) -> String {
    let mut text = String::new();
    for (index, provider) in result.providers.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        let marker = if provider.default { "* " } else { "" };
        let source = match provider.source {
            ProviderSource::Builtin => "offline",
            ProviderSource::Daemon => "daemon",
            ProviderSource::Login => "login",
            ProviderSource::Environment => "environment key",
        };
        text.push_str(&format!("{marker}{} ({source})\n", provider.provider));
        if provider.models.is_empty() {
            text.push_str("  (no models known)\n");
        }
        for model in &provider.models {
            text.push_str(&format!("  {}/{model}\n", provider.provider));
        }
        if provider.origin == ModelListOrigin::Known {
            let reason = provider.error.as_deref().unwrap_or("not asked");
            text.push_str(&format!("  ! its own list could not be read: {reason}\n"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use koteli_protocol::ProviderModels;

    use super::*;

    struct Listed(ModelListResult, Option<ModelListParams>);

    #[async_trait]
    impl ModelGateway for Listed {
        async fn list_models(&mut self, params: ModelListParams) -> CliResult<ModelListResult> {
            self.1 = Some(params);
            Ok(self.0.clone())
        }
    }

    fn listed() -> ModelListResult {
        ModelListResult {
            providers: vec![
                ProviderModels {
                    provider: "groq".into(),
                    source: ProviderSource::Login,
                    default: false,
                    models: vec!["llama".into()],
                    origin: ModelListOrigin::Known,
                    error: Some("the server refused the key (HTTP 401)".into()),
                },
                ProviderModels {
                    provider: "mock".into(),
                    source: ProviderSource::Builtin,
                    default: true,
                    models: vec!["mock".into()],
                    origin: ModelListOrigin::Provider,
                    error: None,
                },
            ],
        }
    }

    #[tokio::test]
    async fn text_names_each_model_as_provider_slash_model() {
        let mut gateway = Listed(listed(), None);
        let mut out = Vec::new();
        print_models(
            &mut gateway,
            ModelListParams {
                provider: None,
                refresh: true,
            },
            OutputFormat::Text,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "groq (login)\n  groq/llama\n  ! its own list could not be read: the server refused the key (HTTP 401)\n\n* mock (offline)\n  mock/mock\n"
        );
        assert!(gateway.1.unwrap().refresh, "--refresh was not sent");
    }

    #[tokio::test]
    async fn json_is_the_daemon_result() {
        let mut gateway = Listed(listed(), None);
        let mut out = Vec::new();
        print_models(
            &mut gateway,
            ModelListParams::default(),
            OutputFormat::Json,
            &mut out,
        )
        .await
        .unwrap();
        let parsed: ModelListResult = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed, listed());
    }
}
