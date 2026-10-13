//! `koteli-cli dashboard`: a login link for the daemon's web dashboard.

use koteli_protocol::{ClientToken, DaemonEndpoint};
use serde::Serialize;

use crate::error::{CliError, CliResult};
use crate::gateway::DaemonGateway;
use crate::output::format::{self, OutputFormat};

#[derive(Serialize)]
struct DashboardLink {
    url: String,
}

pub async fn handle_dashboard(output: OutputFormat) -> CliResult<()> {
    let gateway = DaemonGateway::connect_current_dir().await?;
    let endpoint = gateway.endpoint();
    let token = koteli_client::discovery::read_auth_token(endpoint.port);
    let url = dashboard_link(endpoint, token)?;
    print!("{}", render_dashboard(url, output)?);
    Ok(())
}

/// The link that logs a browser in to the dashboard of the daemon at
/// `endpoint`.
///
/// WHY a link, not a printed token: the daemon swaps it for an `HttpOnly`
/// session cookie, so the page's own scripts never see the token.
pub(crate) fn dashboard_link(
    endpoint: &DaemonEndpoint,
    token: Option<ClientToken>,
) -> CliResult<String> {
    let http_port = endpoint.http_port.ok_or_else(|| {
        CliError::Unsupported(
            "this daemon does not publish its dashboard port; restart kotelid".into(),
        )
    })?;
    let token = token.ok_or_else(|| {
        CliError::Unavailable(format!(
            "no client token for the daemon on port {}; is it running as this user?",
            endpoint.port
        ))
    })?;
    // WHY loopback: the HTTP listener binds 127.0.0.1 only.
    Ok(format!(
        "http://127.0.0.1:{http_port}/?token={}",
        token.as_str()
    ))
}

fn render_dashboard(url: String, output: OutputFormat) -> CliResult<String> {
    match output {
        OutputFormat::Text => Ok(format!(
            "Open the koteli dashboard (the link logs this browser in):\n  {url}\n"
        )),
        OutputFormat::Json => format::render_json(&DashboardLink { url }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(http_port: Option<u16>) -> DaemonEndpoint {
        let mut endpoint = DaemonEndpoint::loopback(42137);
        endpoint.http_port = http_port;
        endpoint
    }

    #[test]
    fn the_link_names_the_dashboard_port_and_carries_the_token() {
        let url = dashboard_link(&endpoint(Some(42138)), Some(ClientToken::new("abc123"))).unwrap();

        assert_eq!(url, "http://127.0.0.1:42138/?token=abc123");
        let json = render_dashboard(url.clone(), OutputFormat::Json).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["url"], url.as_str());
        assert!(
            render_dashboard(url.clone(), OutputFormat::Text)
                .unwrap()
                .contains(&url)
        );
    }

    #[test]
    fn without_a_dashboard_port_or_a_token_there_is_no_link() {
        let no_port = dashboard_link(&endpoint(None), Some(ClientToken::new("abc123")));
        assert_eq!(no_port.unwrap_err().exit_status(), 4);

        let no_token = dashboard_link(&endpoint(Some(42138)), None);
        assert_eq!(no_token.unwrap_err().exit_status(), 3);
    }
}
