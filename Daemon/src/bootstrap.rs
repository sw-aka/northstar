//! Resolve only Nord's API hostname over authenticated HTTPS. This avoids
//! opening the system DNS resolver to arbitrary applications during lockdown.
use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use serde::Deserialize;
use std::{
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

pub const API_HOST: &str = "api.nordvpn.com";
pub const PROFILE_HOST: &str = "downloads.nordcdn.com";
pub const DNS_ADDRESSES: [&str; 2] = ["1.1.1.1", "1.0.0.1"];

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "type")]
    kind: u16,
    data: String,
    #[serde(rename = "TTL")]
    ttl: Option<u64>,
}
#[derive(Deserialize)]
struct DnsResponse {
    #[serde(rename = "Status")]
    status: u16,
    #[serde(rename = "Answer", default)]
    answers: Vec<Answer>,
}

pub struct Bootstrap {
    pub addresses: Vec<IpAddr>,
    pub profile_addresses: Vec<IpAddr>,
    expires: Instant,
    profiles_expires: Instant,
}
impl Bootstrap {
    pub fn new() -> Self {
        Self {
            addresses: vec![],
            profile_addresses: vec![],
            expires: Instant::now(),
            profiles_expires: Instant::now(),
        }
    }
    pub fn due(&self) -> bool {
        self.addresses.is_empty() || Instant::now() >= self.expires
    }
    pub fn resolve(&mut self) -> Result<()> {
        let (addresses, ttl) = Self::resolve_host(API_HOST)?;
        self.addresses = addresses;
        self.expires = Instant::now() + Duration::from_secs(ttl);
        Ok(())
    }
    pub fn resolve_profiles(&mut self) -> Result<()> {
        if self.profile_addresses.is_empty() || Instant::now() >= self.profiles_expires {
            let (addresses, ttl) = Self::resolve_host(PROFILE_HOST)?;
            self.profile_addresses = addresses;
            self.profiles_expires = Instant::now() + Duration::from_secs(ttl);
        }
        Ok(())
    }
    fn resolve_host(host: &str) -> Result<(Vec<IpAddr>, u64)> {
        for resolver in DNS_ADDRESSES {
            let client = client_builder()
                .resolve(
                    "cloudflare-dns.com",
                    SocketAddr::new(resolver.parse()?, 443),
                )
                .build()?;
            let result = client
                .get("https://cloudflare-dns.com/dns-query")
                .query(&[("name", host), ("type", "A")])
                .header("accept", "application/dns-json")
                .send()
                .and_then(|r| r.error_for_status())
                .and_then(|r| r.json::<DnsResponse>());
            if let Ok(response) = result {
                if response.status != 0 {
                    continue;
                }
                let mut ips = vec![];
                let mut ttl = 3600;
                for answer in response.answers {
                    if answer.kind == 1 {
                        if let Ok(address) = answer.data.parse::<std::net::Ipv4Addr>() {
                            if !address.is_unspecified()
                                && !address.is_loopback()
                                && !address.is_private()
                                && !address.is_link_local()
                                && !address.is_multicast()
                                && !address.is_broadcast()
                            {
                                ips.push(IpAddr::V4(address));
                                ttl = ttl.min(answer.ttl.unwrap_or(60));
                            }
                        }
                    }
                }
                ips.sort();
                ips.dedup();
                if !ips.is_empty() {
                    return Ok((ips, ttl.clamp(60, 3600)));
                }
            }
        }
        bail!("Cannot resolve Nord's API over encrypted DNS")
    }
    pub fn client(&self) -> Result<Client> {
        self.client_on(None)
    }
    /// A pinned API client. With an interface, every socket is bound to it
    /// (IP_BOUND_IF), so its traffic ignores Northstar's split defaults and
    /// measures that physical path rather than a tunnel still handshaking.
    pub fn client_on(&self, interface: Option<&str>) -> Result<Client> {
        if self.addresses.is_empty() {
            bail!("Nord API bootstrap is not ready");
        }
        let addresses: Vec<_> = self
            .addresses
            .iter()
            .map(|ip| SocketAddr::new(*ip, 443))
            .collect();
        let mut builder = client_builder().resolve_to_addrs(API_HOST, &addresses);
        if !self.profile_addresses.is_empty() {
            let profiles: Vec<_> = self
                .profile_addresses
                .iter()
                .map(|ip| SocketAddr::new(*ip, 443))
                .collect();
            builder = builder.resolve_to_addrs(PROFILE_HOST, &profiles);
        }
        if let Some(interface) = interface {
            builder = builder.interface(interface);
        }
        builder
            .build()
            .context("Cannot initialize Nord API transport")
    }
}
pub fn client_builder() -> reqwest::blocking::ClientBuilder {
    Client::builder()
        .timeout(Duration::from_secs(8))
        .connect_timeout(Duration::from_secs(4))
        .pool_max_idle_per_host(0)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!(
            "Northstar/",
            env!("CARGO_PKG_VERSION"),
            " (independent macOS client)"
        ))
}

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;
