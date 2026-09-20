use std::path::Component;

use koteli_protocol::SubmitTaskParams;

use crate::commands::init::CliConfig;
use crate::error::{CliError, CliResult};

use super::TaskCreateArgs;

/// WHY: create-argument validation and mapping live apart from the
/// submit/wait/render orchestration; flag shapes change for CLI reasons,
/// the event loop changes for protocol reasons.
pub(super) fn validate_create_args(args: &TaskCreateArgs) -> CliResult<()> {
    if args.description.trim().is_empty() {
        return Err(CliError::InvalidInput(
            "task description must not be empty".into(),
        ));
    }
    if args.kind.trim().is_empty() {
        return Err(CliError::InvalidInput("task kind must not be empty".into()));
    }
    if args.targets.is_empty() {
        return Err(CliError::InvalidInput(
            "at least one --targets path is required".into(),
        ));
    }
    if args.connect
        && (args.workers.is_some()
            || args.llm_provider.is_some()
            || args.llm_api_key.is_some()
            || args.llm_model.is_some()
            || args.llm_base_url.is_some()
            || args.llm_temperature.is_some()
            || args.repo_path.is_some())
    {
        return Err(CliError::Unsupported(
            "runtime/provider overrides are unsupported with --connect; configure kotelid at startup"
                .into(),
        ));
    }
    for target in &args.targets {
        if target.is_absolute() {
            return Err(CliError::InvalidInput(format!(
                "target path must be relative, got: {}",
                target.display()
            )));
        }
        if target
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(CliError::InvalidInput(format!(
                "target path contains '..', which is not allowed: {}",
                target.display()
            )));
        }
    }
    Ok(())
}

pub(super) fn runtime_config(args: &TaskCreateArgs) -> CliConfig {
    CliConfig {
        llm_provider: args.llm_provider.clone(),
        llm_api_key: args.llm_api_key.clone(),
        llm_model: args.llm_model.clone(),
        llm_base_url: args.llm_base_url.clone(),
        llm_temperature: args.llm_temperature,
        repo_path: args.repo_path.clone(),
        workers: args.workers,
    }
}

pub(super) fn submit_params(args: &TaskCreateArgs, kind: &str) -> SubmitTaskParams {
    let mut params = SubmitTaskParams::new(
        args.description.trim(),
        args.targets
            .iter()
            .map(|target| target.to_string_lossy().into_owned()),
        kind,
    );
    params.llm_provider = args.llm_provider.clone();
    params.llm_model = args.llm_model.clone();
    params.llm_base_url = args.llm_base_url.clone();
    params.llm_temperature = args.llm_temperature;
    params.retry_limit = Some(args.retry_limit);
    params
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    pub(super) fn create_args() -> TaskCreateArgs {
        TaskCreateArgs {
            description: "Refactor CLI".into(),
            targets: vec![PathBuf::from("apps/cli/src/lib.rs")],
            kind: "Refactor".into(),
            workers: Some(2),
            retry_limit: 7,
            timeout: Some(10),
            llm_provider: Some("mock".into()),
            llm_api_key: Some("secret".into()),
            llm_model: Some("test-model".into()),
            llm_base_url: None,
            llm_temperature: Some(0.2),
            repo_path: Some(PathBuf::from(".")),
            connect: false,
        }
    }

    #[test]
    fn create_arguments_map_once_to_submission_and_runtime_config() {
        let args = create_args();

        let params = submit_params(&args, "refactor");
        let config = runtime_config(&args);

        assert_eq!(params.description, "Refactor CLI");
        assert_eq!(params.targets, ["apps/cli/src/lib.rs"]);
        assert_eq!(params.kind, "refactor");
        assert_eq!(params.llm_provider.as_deref(), Some("mock"));
        assert_eq!(params.llm_model.as_deref(), Some("test-model"));
        assert_eq!(params.retry_limit, Some(7));
        assert_eq!(config.llm_provider.as_deref(), Some("mock"));
        assert_eq!(config.llm_api_key.as_deref(), Some("secret"));
        assert_eq!(config.workers, Some(2));
        assert_eq!(config.repo_path, Some(PathBuf::from(".")));
    }

    #[test]
    fn malformed_targets_are_rejected_before_gateway_access() {
        let mut args = create_args();
        args.targets = vec![PathBuf::from("../outside")];
        assert!(matches!(
            validate_create_args(&args),
            Err(CliError::InvalidInput(_))
        ));

        let mut args = create_args();
        args.targets.clear();
        assert!(matches!(
            validate_create_args(&args),
            Err(CliError::InvalidInput(_))
        ));
    }

    #[test]
    fn connected_mode_rejects_local_runtime_overrides() {
        let mut args = create_args();
        args.connect = true;

        let error = validate_create_args(&args).unwrap_err();

        assert!(matches!(error, CliError::Unsupported(_)));
    }
}
