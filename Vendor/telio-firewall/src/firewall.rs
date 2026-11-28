//! Compatibility facade for the pinned libtelio API and public Rust backend.
use crate::legacy::{self, Firewall as LegacyFirewall};
pub use crate::legacy::{HashMap, HashSet, Permissions, Whitelist, FILE_SEND_PORT};
use parking_lot::RwLock;
use std::convert::TryFrom;
use std::{io, net::IpAddr};
use telio_crypto::PublicKey;
use telio_model::{
    features::FeatureFirewall,
    tp_lite_stats::{DnsRedirect, TpLiteStatsCallback, TpLiteStatsOptions},
};
use telio_network_monitors::monitor::LocalInterfacesObserver;

/// The current pin's complete packet-policy snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirewallDynamicState {
    /// Authenticated peer key permissions and per-peer file-transfer ports.
    pub whitelist: Whitelist,
    /// Local Meshnet addresses.
    pub ip_addresses: Vec<IpAddr>,
    /// Valid outbound exit-tunnel source addresses, when supplied.
    pub tunnel_ips: Vec<IpAddr>,
}

/// Public backend initialization or unsupported-feature error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Packet policy initialization failed closed.
    #[error("The Rust Meshnet packet policy could not be initialized")]
    Initialization,
    /// TP-Lite requires a different implementation and is outside Northstar's scope.
    #[error("TP-Lite is unsupported by the public Rust Meshnet firewall")]
    UnsupportedFeature,
}

/// Packet-policy contract consumed by the pinned libtelio controller.
#[cfg_attr(feature = "mockall", mockall::automock)]
pub trait Firewall: Send + Sync {
    /// Atomically publish a complete packet policy and invalidate narrowed grants.
    fn apply_dynamic_state(&self, state: FirewallDynamicState);
    /// Read the last complete packet policy.
    fn get_dynamic_state(&self) -> FirewallDynamicState;
    /// Track and filter traffic sent to an authenticated peer.
    fn process_outbound_packet(
        &self,
        key: &[u8; 32],
        packet: &mut [u8],
        sink: &mut dyn io::Write,
    ) -> bool;
    /// Filter decrypted traffic from the authenticated peer key.
    fn process_inbound_packet(&self, key: &[u8; 32], packet: &mut [u8]) -> bool;
    /// Produce reset packets for that peer's existing connections.
    fn reset_connections(&self, key: &PublicKey, sink: &mut dyn io::Write);
}

struct Policy {
    dynamic: FirewallDynamicState,
    unsupported: bool,
    local_addresses: Option<Vec<IpAddr>>,
    broadcasts: Vec<IpAddr>,
}

/// Statically linked, stateful peer-key firewall. No private dylib is loaded.
pub struct StatefulFirewall {
    inner: legacy::StatefullFirewall,
    policy: RwLock<Policy>,
}
impl StatefulFirewall {
    /// Initialize the public backend with default-deny inbound rules.
    pub fn new(ipv6: bool, feature: FeatureFirewall) -> Result<Self, Error> {
        let inner = legacy::StatefullFirewall::new(ipv6, feature);
        if !inner.ready() {
            return Err(Error::Initialization);
        }
        Ok(Self {
            inner,
            policy: RwLock::new(Policy {
                dynamic: FirewallDynamicState::default(),
                unsupported: false,
                local_addresses: None,
                broadcasts: Vec::new(),
            }),
        })
    }
    /// Reject unsupported TP-Lite configuration without accepting an ineffective policy.
    pub fn enable_tp_lite_stats_collection(
        &self,
        _: TpLiteStatsOptions,
        _: Box<dyn TpLiteStatsCallback>,
    ) -> Result<(), Error> {
        Err(Error::UnsupportedFeature)
    }
    /// TP-Lite collection is always disabled in this backend.
    pub fn disable_tp_lite_stats_collection(&self) {}
    /// Unsupported DNS rewriting fails closed because this upstream setter has no error result.
    pub fn set_tp_lite_domain_whitelist(&self, domains: Vec<String>, redirects: Vec<DnsRedirect>) {
        let mut policy = self.policy.write();
        if !domains.is_empty() || !redirects.is_empty() {
            policy.unsupported = true;
        }
    }
}
impl LocalInterfacesObserver for StatefulFirewall {
    fn invalidate(&self) {
        let mut policy = self.policy.write();
        policy.local_addresses = None;
        self.inner.clear_connections();
    }
    fn notify(&self, addresses: &[IpAddr]) {
        self.notify_with_metadata(addresses, &[]);
    }
    fn notify_with_metadata(&self, addresses: &[IpAddr], broadcasts: &[IpAddr]) {
        let mut addresses = addresses.to_vec();
        addresses.sort_unstable();
        addresses.dedup();
        let mut broadcasts = broadcasts.to_vec();
        broadcasts.sort_unstable();
        broadcasts.dedup();
        let mut policy = self.policy.write();
        if policy.local_addresses.as_ref() == Some(&addresses) && policy.broadcasts == broadcasts {
            return;
        }
        self.inner.clear_connections();
        self.inner.notify(&addresses);
        policy.local_addresses = if addresses.is_empty() {
            None
        } else {
            Some(addresses)
        };
        policy.broadcasts = broadcasts;
    }
}
impl Firewall for StatefulFirewall {
    fn apply_dynamic_state(&self, state: FirewallDynamicState) {
        let mut old = self.policy.write();
        if old.dynamic == state {
            return;
        }
        let mut narrowed = HashSet::default();
        for permission in Permissions::VALUES {
            narrowed.extend(
                old.dynamic.whitelist.peer_whitelists[permission]
                    .difference(&state.whitelist.peer_whitelists[permission])
                    .copied(),
            );
        }
        for (key, port) in &old.dynamic.whitelist.port_whitelist {
            if state.whitelist.port_whitelist.get(key) != Some(port) {
                narrowed.insert(*key);
            }
        }
        if old.dynamic.whitelist.vpn_peer != state.whitelist.vpn_peer {
            if let Some(key) = old.dynamic.whitelist.vpn_peer {
                narrowed.insert(key);
            }
        }
        if old.dynamic.ip_addresses != state.ip_addresses
            || old.dynamic.tunnel_ips != state.tunnel_ips
        {
            self.inner.clear_connections();
        }
        self.inner.apply_state(legacy::FirewallState {
            whitelist: state.whitelist.clone(),
            ip_addresses: state.ip_addresses.clone(),
        });
        for key in narrowed {
            self.inner.forget_peer(&key.0);
        }
        old.dynamic = state;
    }
    fn get_dynamic_state(&self) -> FirewallDynamicState {
        self.policy.read().dynamic.clone()
    }
    fn process_outbound_packet(
        &self,
        key: &[u8; 32],
        packet: &mut [u8],
        sink: &mut dyn io::Write,
    ) -> bool {
        let policy = self.policy.read();
        if policy.unsupported || policy.local_addresses.is_none() {
            return false;
        }
        if !policy.dynamic.tunnel_ips.is_empty() {
            let source = match packet.first().map(|b| b >> 4) {
                Some(4) if packet.len() >= 20 => {
                    Some(IpAddr::from(<[u8; 4]>::try_from(&packet[12..16]).unwrap()))
                }
                Some(6) if packet.len() >= 40 => {
                    Some(IpAddr::from(<[u8; 16]>::try_from(&packet[8..24]).unwrap()))
                }
                _ => None,
            };
            if !source.is_some_and(|ip| policy.dynamic.tunnel_ips.contains(&ip)) {
                return false;
            }
        }
        self.inner.process_outbound_packet(key, packet, sink)
    }
    fn process_inbound_packet(&self, key: &[u8; 32], packet: &mut [u8]) -> bool {
        let policy = self.policy.read();
        if policy.unsupported || policy.local_addresses.is_none() {
            return false;
        }
        // This remains necessary for an exit peer with broad AllowedIPs.
        // Remote packets must never impersonate an address owned by this Mac
        // and seed response state before the kernel rejects their source.
        let source = match packet.first().map(|b| b >> 4) {
            Some(4) if packet.len() >= 20 => {
                let ip = std::net::Ipv4Addr::from(<[u8; 4]>::try_from(&packet[12..16]).unwrap());
                if ip.octets()[0] == 0
                    || ip.is_loopback()
                    || ip.is_link_local()
                    || ip.is_multicast()
                    || ip.octets()[0] >= 240
                {
                    return false;
                }
                IpAddr::V4(ip)
            }
            Some(6) if packet.len() >= 40 => {
                let ip = std::net::Ipv6Addr::from(<[u8; 16]>::try_from(&packet[8..24]).unwrap());
                if ip.is_unspecified()
                    || ip.is_loopback()
                    || ip.is_unicast_link_local()
                    || ip.is_multicast()
                {
                    return false;
                }
                IpAddr::V6(ip)
            }
            _ => return false,
        };
        if policy.dynamic.ip_addresses.contains(&source)
            || policy
                .local_addresses
                .as_ref()
                .is_some_and(|ips| ips.contains(&source))
            || policy.broadcasts.contains(&source)
        {
            return false;
        }
        let destination = match packet.first().map(|b| b >> 4) {
            Some(4) if packet.len() >= 20 => {
                let ip = std::net::Ipv4Addr::from(<[u8; 4]>::try_from(&packet[16..20]).unwrap());
                let octets = ip.octets();
                if octets[0] == 0
                    || ip.is_loopback()
                    || ip.is_link_local()
                    || ip.is_multicast()
                    || octets[0] >= 240
                {
                    return false;
                }
                IpAddr::V4(ip)
            }
            Some(6) if packet.len() >= 40 => {
                let ip = std::net::Ipv6Addr::from(<[u8; 16]>::try_from(&packet[24..40]).unwrap());
                if ip.is_unspecified()
                    || ip.is_loopback()
                    || ip.is_unicast_link_local()
                    || ip.is_multicast()
                {
                    return false;
                }
                IpAddr::V6(ip)
            }
            _ => return false,
        };
        !policy.broadcasts.contains(&destination) && self.inner.process_inbound_packet(key, packet)
    }
    fn reset_connections(&self, key: &PublicKey, sink: &mut dyn io::Write) {
        let _policy = self.policy.read();
        self.inner.reset_connections(key, sink);
    }
}

#[cfg(test)]
#[path = "northstar_tests.rs"]
mod tests;
