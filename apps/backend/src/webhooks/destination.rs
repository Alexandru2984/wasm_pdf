use std::{
    collections::BTreeSet,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use reqwest::{Client, redirect::Policy, retry};
use url::{Host, Url};

#[derive(Clone)]
pub(super) struct Destinations {
    origins: BTreeSet<String>,
    test_http: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DestinationError {
    Forbidden,
    Dns,
    Transport,
}

impl Destinations {
    pub(super) fn from_config(value: &str, test_http: bool) -> anyhow::Result<Self> {
        let mut origins = BTreeSet::new();
        for origin in value.split(',').map(str::trim) {
            let url = parse_url(origin, test_http).map_err(|_| anyhow::anyhow!("WEBHOOK_ALLOWED_ORIGINS must contain HTTPS DNS origins (HTTP is permitted in tests)"))?;
            anyhow::ensure!(
                url.path() == "/",
                "WEBHOOK_ALLOWED_ORIGINS entries must be origins without a path"
            );
            origins.insert(url.origin().ascii_serialization());
        }
        anyhow::ensure!(
            !origins.is_empty() && origins.len() <= 16,
            "configure between 1 and 16 webhook origins"
        );
        Ok(Self { origins, test_http })
    }

    pub(super) fn origins(&self) -> &BTreeSet<String> {
        &self.origins
    }

    pub(super) fn validate(&self, value: &str) -> Result<Url, DestinationError> {
        let url = parse_url(value, self.test_http)?;
        if !self.origins.contains(&url.origin().ascii_serialization()) {
            return Err(DestinationError::Forbidden);
        }
        Ok(url)
    }

    pub(super) async fn client(&self, url: &Url) -> Result<Client, DestinationError> {
        let host = url.host_str().ok_or(DestinationError::Forbidden)?;
        let port = url
            .port_or_known_default()
            .ok_or(DestinationError::Forbidden)?;
        let addresses: Vec<SocketAddr> = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::net::lookup_host((host, port)),
        )
        .await
        .map_err(|_| DestinationError::Dns)?
        .map_err(|_| DestinationError::Dns)?
        .collect();
        if addresses.is_empty() || addresses.len() > 32 {
            return Err(DestinationError::Dns);
        }
        if !(self.test_http && url.scheme() == "http")
            && addresses.iter().any(|addr| !public_address(addr.ip()))
        {
            return Err(DestinationError::Forbidden);
        }
        // The validated addresses are the only DNS answers the HTTP client may use.
        Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|_| DestinationError::Transport)
    }
}

fn parse_url(value: &str, test_http: bool) -> Result<Url, DestinationError> {
    if value.len() > 2048 || value.trim() != value || value.chars().any(char::is_control) {
        return Err(DestinationError::Forbidden);
    }
    let url = Url::parse(value).map_err(|_| DestinationError::Forbidden)?;
    let Some(Host::Domain(host)) = url.host() else {
        return Err(DestinationError::Forbidden);
    };
    let test = test_http && url.scheme() == "http";
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || host.ends_with('.')
        || !(test
            || (url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && host.contains('.')))
    {
        return Err(DestinationError::Forbidden);
    }
    Ok(url)
}

fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            matches!(ip.segments(), [0x2000..=0x3ffe, ..])
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..]
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_origins_reject_credentials_queries_redirect_ports_and_ip_literals() {
        let destinations = Destinations::from_config("https://hooks.example.com", false).unwrap();
        assert!(
            destinations
                .validate("https://hooks.example.com/pdf")
                .is_ok()
        );
        for invalid in [
            "http://hooks.example.com/pdf",
            "https://hooks.example.com:8443/pdf",
            "https://hooks.example.com.evil.test/pdf",
            "https://user@hooks.example.com/pdf",
            "https://hooks.example.com/pdf?secret=x",
            "https://hooks.example.com/pdf#fragment",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://hooks.example.com./",
        ] {
            assert_eq!(
                destinations.validate(invalid),
                Err(DestinationError::Forbidden),
                "{invalid}"
            );
        }
        assert!(Destinations::from_config("http://receiver:8080", false).is_err());
        assert!(Destinations::from_config("http://receiver:8080", true).is_ok());
        assert!(Destinations::from_config("https://hooks.example.com/path", false).is_err());
    }

    #[test]
    fn destination_ip_policy_blocks_non_public_and_transition_addresses() {
        for address in [
            "0.0.0.0",
            "10.0.0.1",
            "127.0.0.1",
            "100.100.100.200",
            "169.254.169.254",
            "172.31.0.1",
            "192.168.1.1",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "64:ff9b::a00:1",
            "2001:db8::1",
            "2001::1",
            "2002:7f00:1::1",
            "3fff::1",
        ] {
            assert!(!public_address(address.parse().unwrap()), "{address}");
        }
        assert!(public_address("8.8.8.8".parse().unwrap()));
        assert!(public_address("2606:4700:4700::1111".parse().unwrap()));
    }
}
