//! How long a request waits for the first word of its answer.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use super::STREAM_IDLE_TIMEOUT;
use crate::model::provider::provider_runs_locally;

/// How long a server may take to the first word of its answer, and whether
/// the request is sent again when that has passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstAnswer {
    pub limit: Duration,
    pub ask_again: bool,
}

impl FirstAnswer {
    /// A provider's: one that is silent this long has lost the request.
    pub const PROVIDER: Self = Self {
        limit: STREAM_IDLE_TIMEOUT,
        ask_again: true,
    };

    /// A model server's on the user's own network.
    ///
    /// WHY longer: it reads the whole conversation before it answers, one
    /// request after the other when several sessions ask it, and reads it
    /// anew when the request is given up on and sent again (T-522, live: 14
    /// requests of two sessions, 28 minutes).
    /// WHY not asked again: six times this long is an hour on a server that
    /// hangs, and the turn itself resumes after an outage.
    pub const OWN_NETWORK: Self = Self {
        limit: Duration::from_secs(10 * 60),
        ask_again: false,
    };

    /// What `provider` at `base_url` gets.
    pub fn of(provider: &str, base_url: &str) -> Self {
        if provider_runs_locally(provider) || on_own_network(base_url) {
            Self::OWN_NETWORK
        } else {
            Self::PROVIDER
        }
    }
}

impl From<Duration> for FirstAnswer {
    fn from(limit: Duration) -> Self {
        Self {
            limit,
            ..Self::PROVIDER
        }
    }
}

/// Whether `base_url` names this machine or one on the user's own network: a
/// private address, a name without a domain, or one under a domain that is
/// kept for local networks. No name is looked up.
fn on_own_network(base_url: &str) -> bool {
    const LOCAL_DOMAINS: [&str; 5] = ["localhost", "local", "lan", "internal", "home.arpa"];
    let Ok(url) = reqwest::Url::parse(base_url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(address) = host.parse::<IpAddr>() {
        return match address {
            IpAddr::V4(address) => own_v4(address),
            IpAddr::V6(address) => own_v6(address),
        };
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    !name.contains('.')
        || LOCAL_DOMAINS.iter().any(|domain| {
            name.strip_suffix(domain)
                .is_some_and(|rest| rest.ends_with('.'))
        })
}

fn own_v4(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_unspecified()
        // 100.64.0.0/10, which private networks such as Tailscale's use.
        || (first == 100 && (64..128).contains(&second))
}

fn own_v6(address: Ipv6Addr) -> bool {
    match address.to_ipv4_mapped() {
        Some(address) => own_v4(address),
        None => {
            address.is_loopback()
                || address.is_unspecified()
                || address.is_unique_local()
                || address.is_unicast_link_local()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_on_the_users_own_network_gets_longer_to_its_first_word() {
        for own in [
            "http://localhost:1234/v1",
            "http://127.0.0.1:1234/v1",
            "http://0.0.0.0:8080/v1",
            "http://192.168.0.200:1234/v1",
            "http://10.1.2.3/v1",
            "http://172.20.0.5:8000/v1",
            "http://169.254.7.7/v1",
            "http://100.101.102.103:1234/v1",
            "http://[::1]:1234/v1",
            "http://[fd12:3456::7]:1234/v1",
            "http://[fe80::1]:1234/v1",
            "http://[::ffff:192.168.0.2]:1234/v1",
            "http://gpu-box:8000/v1",
            "http://GPU.local:8000/v1",
            "http://box.lan/v1",
            "http://host.docker.internal:1234/v1",
            "https://llm.home.arpa/v1",
        ] {
            assert_eq!(
                FirstAnswer::of("vllm", own),
                FirstAnswer::OWN_NETWORK,
                "{own}"
            );
        }
        for elsewhere in [
            "https://api.openai.com/v1",
            "https://openrouter.ai/api/v1",
            "http://8.8.8.8/v1",
            "http://172.32.0.1/v1",
            "http://100.128.0.1/v1",
            "http://[2001:4860:4860::8888]/v1",
            "https://notlocal.example/v1",
            "https://thelan.com/v1",
            "no address",
        ] {
            assert_eq!(
                FirstAnswer::of("vllm", elsewhere),
                FirstAnswer::PROVIDER,
                "{elsewhere}"
            );
        }
    }

    /// A user may reach their own LM Studio through a public name.
    #[test]
    fn a_provider_that_runs_on_the_users_machine_gets_it_wherever_it_is() {
        let public = "https://my-models.example.com/v1";
        assert_eq!(
            FirstAnswer::of("lm-studio", public),
            FirstAnswer::OWN_NETWORK
        );
        assert_eq!(FirstAnswer::of("openai", public), FirstAnswer::PROVIDER);
        assert!(FirstAnswer::OWN_NETWORK.limit > FirstAnswer::PROVIDER.limit);
    }
}
