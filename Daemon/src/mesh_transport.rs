//! Engine-owned direct transport approvals. Packet code can request, never grant.
use crate::{
    firewall::{Endpoint, TransportProtocol},
    network::{Gateway, Network},
    physical_routes,
    store::Store,
};
use anyhow::{bail, Result};
use northstar_transport::{Candidate, PathSnapshot, ScopeController, ScopeReader};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::CStr,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::{Duration, Instant},
};
use telio_model::config::Config;

/// Actual PF-Off transaction boundary. Failed cleanup must retain the blocking
/// guard; callers may retry without releasing protection in between.
pub(crate) trait ProtectionRelease {
    fn guard(&mut self) -> Result<()>;
    fn cleanup(&mut self) -> Result<()>;
    fn release(&mut self) -> Result<()>;
}
pub(crate) fn release_protection(operations: &mut impl ProtectionRelease) -> Result<()> {
    operations.guard()?;
    operations.cleanup()?;
    operations.release()
}

extern "C" {
    fn northstar_connectivity_available() -> i32;
}
pub fn path() -> PathSnapshot {
    let before = crate::recovery::PathState::read();
    let known = unsafe { northstar_connectivity_available() == 1 };
    let after = crate::recovery::PathState::read();
    PathSnapshot {
        generation: after.generation,
        available: known
            && before.generation == after.generation
            && after.available
            && !after.sleeping,
    }
}
/// Fixed aggregate troubleshooting data. No private tuples/identities or OS queries.
#[derive(serde::Serialize)]
pub struct Diagnostics {
    pub native_path_known: bool,
    pub native_path_available: bool,
    pub native_sleeping: bool,
    pub scope_closed: bool,
    pub path_available: bool,
    pub path_generation: u64,
    pub configured_peer_count: usize,
    pub registered_relay_count: usize,
    pub registered_service_count: usize,
}
struct Lease {
    gateway: Gateway,
    last_verified: Instant,
    publish: bool,
}
pub struct Broker {
    pub controller: ScopeController,
    reader: ScopeReader,
    leases: HashMap<Candidate, Lease>,
    retired: BTreeSet<IpAddr>,
    owner: String,
    local_mesh: HashSet<IpAddr>,
    allow_lan: Option<bool>,
    devices: HashSet<[u8; 32]>,
    /// Devices that may use a direct path.
    direct: HashSet<[u8; 32]>,
    path: fn() -> PathSnapshot,
}
impl Broker {
    pub fn new() -> Self {
        Self::with_path(path)
    }
    fn with_path(path: fn() -> PathSnapshot) -> Self {
        let (controller, reader) = ScopeController::mesh(path);
        // One process-local start instance owns all same-IP candidate ports.
        // The controller also independently checks its own immutable instance.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            controller,
            reader,
            leases: HashMap::new(),
            retired: BTreeSet::new(),
            owner: format!("mesh-direct-{id}"),
            local_mesh: HashSet::new(),
            allow_lan: None,
            devices: HashSet::new(),
            direct: HashSet::new(),
            path,
        }
    }
    pub fn reader(&self) -> ScopeReader {
        self.reader.clone()
    }
    /// Passive status only: no candidate request, route/PF query, or lease refresh.
    pub fn summary(&self) -> northstar_transport::ScopeSummary {
        self.reader.summary()
    }
    pub fn diagnostics(&self) -> Diagnostics {
        let scope = self.reader.health();
        let native = unsafe { northstar_connectivity_available() };
        let state = crate::recovery::PathState::read();
        Diagnostics {
            native_path_known: native != -1,
            native_path_available: native == 1,
            native_sleeping: state.sleeping,
            scope_closed: scope.closed,
            path_available: scope.path_available,
            path_generation: scope.path_generation,
            configured_peer_count: scope.configured_peers,
            registered_relay_count: scope.registered_relays,
            registered_service_count: scope.registered_services,
        }
    }
    pub fn connection_type(&self, node: &telio_model::mesh::Node) -> &'static str {
        use telio_model::{features::PathType, mesh::NodeState};
        if node.state != NodeState::Connected {
            return "unknown";
        }
        let Some(endpoint) = node.endpoint else {
            return "unknown";
        };
        if !self.reader.is_ready(
            node.public_key.0,
            endpoint,
            northstar_transport::Purpose::WireGuard,
        ) {
            return "unknown";
        }
        match node.path {
            PathType::Direct if endpoint.is_ipv4() && !endpoint.ip().is_loopback() => "direct",
            PathType::Relay if endpoint.ip().is_loopback() => "relay",
            _ => "unknown",
        }
    }
    pub fn update_map(&mut self, map: &Config) {
        let local_mesh = map.ip_addresses.iter().flatten().copied().collect();
        if self.local_mesh != local_mesh {
            self.revoke();
        }
        self.devices = map.peers.iter().flatten().map(|p| p.base.public_key.0).collect();
        self.controller.set_peers(self.devices.iter().copied());
        self.controller
            .set_infrastructure(map.derp_servers.iter().flatten().flat_map(|s| {
                [s.stun_port, s.stun_plaintext_port]
                    .into_iter()
                    .filter(|p| *p > 0)
                    .map(|p| (s.public_key.0, SocketAddr::new(IpAddr::V4(s.ipv4), p)))
            }));
        self.local_mesh = local_mesh;
        self.prune();
    }
    /// Other devices stay on the relay: nothing is sent to their direct
    /// addresses, address tests included, so they cannot switch either.
    pub fn allow_direct(&mut self, peers: HashSet<[u8; 32]>) {
        self.direct = peers;
        let held: Vec<_> = self.leases.keys().filter(|c| self.held(c)).copied().collect();
        for c in held {
            self.controller.deny(c);
            self.leases.remove(&c);
            self.retired.insert(c.endpoint.ip());
        }
    }
    fn held(&self, c: &Candidate) -> bool {
        // Address discovery talks WireGuard to a relay server, not to a device.
        self.devices.contains(&c.peer) && !self.direct.contains(&c.peer)
    }
    pub fn revoke(&mut self) {
        self.controller.revoke_all();
        self.retired
            .extend(self.leases.keys().map(|c| c.endpoint.ip()));
        self.leases.clear();
    }
    pub fn close(&mut self) {
        self.controller.close();
        self.retired
            .extend(self.leases.keys().map(|c| c.endpoint.ip()));
        self.leases.clear();
    }
    pub fn endpoints(&self) -> Vec<Endpoint> {
        let mut result: Vec<_> = self
            .leases
            .keys()
            .map(|c| Endpoint {
                address: c.endpoint.ip(),
                port: c.endpoint.port(),
                protocol: TransportProtocol::Udp,
            })
            .collect();
        result.sort();
        result.dedup();
        result
    }
    pub fn addresses(&self) -> Vec<IpAddr> {
        self.leases.keys().map(|c| c.endpoint.ip()).collect()
    }
    pub fn restrict(&mut self, allow_lan: bool, split_active: bool, pf_active: bool) {
        if !(self.path)().available
            || (split_active && !pf_active)
            || self.allow_lan.is_some_and(|old| old != allow_lan)
        {
            self.revoke();
        }
        self.allow_lan = Some(allow_lan);
        self.prune();
    }
    fn prune(&mut self) {
        let active: HashSet<_> = self.controller.active_candidates().into_iter().collect();
        let stale: Vec<_> = self
            .leases
            .iter()
            .filter(|(c, l)| !l.publish && !active.contains(c))
            .map(|(c, _)| *c)
            .collect();
        for c in stale {
            self.controller.deny(c);
            self.leases.remove(&c);
            self.retired.insert(c.endpoint.ip());
        }
    }
    pub fn needs_publish(&self) -> bool {
        self.leases.values().any(|l| l.publish)
    }
    /// Stage exact routes, but do not make any sender Ready. Engine applies and
    /// verifies PF after this returns, then calls publish(). No scope lock is
    /// retained over native operations.
    pub fn stage(
        &mut self,
        store: &Store,
        allow_lan: bool,
        split_active: bool,
        pf_active: bool,
    ) -> Result<bool> {
        let before = self.endpoints();
        if !(self.path)().available || (split_active && !pf_active) {
            self.revoke();
            return Ok(before != self.endpoints() || !self.retired.is_empty());
        }
        self.prune();
        // A failed retired-route cleanup blocks new requests. Otherwise old
        // failed leases could accumulate across bounded scope generations.
        if !self.retired.is_empty() {
            return Ok(true);
        }
        let mut requests = Vec::new();
        while requests.len() < 8 {
            let drained = self.controller.drain_requests(8 - requests.len());
            if drained.is_empty() {
                break;
            }
            for c in drained {
                if self.held(&c) {
                    self.controller.deny(c);
                } else {
                    requests.push(c);
                }
            }
        }
        if !requests.is_empty() {
            let snapshot = Addresses::read()?;
            for c in requests {
                let mut attempted_acquire = false;
                let result = (|| -> Result<Gateway> {
                    if !candidate_address(c.endpoint, &snapshot, &self.local_mesh, allow_lan) {
                        bail!("Direct candidate address is outside network policy");
                    }
                    let gateway = Network::physical_gateway(c.endpoint.is_ipv6())?;
                    // Public and CGNAT subnets can be local too. Check the OS
                    // netmask on the actual physical egress, not RFC1918 alone.
                    if !allow_lan && snapshot.on_link(c.endpoint.ip(), &gateway.interface) {
                        bail!("Local-network access is disabled");
                    }
                    let live = (self.path)();
                    if !live.available || live.generation != c.path_generation {
                        bail!("Direct candidate path changed");
                    }
                    attempted_acquire = true;
                    physical_routes::acquire(store, &self.owner, c.endpoint.ip(), &gateway)?;
                    physical_routes::verify(c.endpoint.ip(), &gateway)?;
                    Ok(gateway)
                })();
                match result {
                    Ok(gateway) => {
                        self.retired.remove(&c.endpoint.ip());
                        self.leases.insert(
                            c,
                            Lease {
                                gateway,
                                last_verified: Instant::now(),
                                publish: true,
                            },
                        );
                    }
                    Err(_) => {
                        self.controller.deny(c);
                        if attempted_acquire {
                            self.retired.insert(c.endpoint.ip());
                        }
                    }
                }
            }
        }
        // Continuous paths renew only after a fresh route check. Entry count
        // and work per tick are bounded by the shared scope's 128-entry limit.
        let due: Vec<_> = self
            .leases
            .iter()
            .filter(|(_, l)| l.last_verified.elapsed() >= Duration::from_secs(10))
            .map(|(c, _)| *c)
            .take(8)
            .collect();
        let snapshot = if due.is_empty() {
            None
        } else {
            Some(Addresses::read()?)
        };
        for c in due {
            let lease = self.leases.get_mut(&c).unwrap();
            let addresses = snapshot.as_ref().unwrap();
            if candidate_address(c.endpoint, addresses, &self.local_mesh, allow_lan)
                && (allow_lan || !addresses.on_link(c.endpoint.ip(), &lease.gateway.interface))
                && Network::physical_gateway(c.endpoint.is_ipv6()).is_ok_and(|g| g == lease.gateway)
                && physical_routes::verify(c.endpoint.ip(), &lease.gateway).is_ok()
            {
                lease.last_verified = Instant::now();
                lease.publish = true;
            } else {
                self.controller.deny(c);
                self.leases.remove(&c);
                self.retired.insert(c.endpoint.ip());
            }
        }
        Ok(before != self.endpoints())
    }
    /// Only after the exact PF policy and physical routes were verified.
    pub fn publish(&mut self) {
        let candidates: Vec<_> = self
            .leases
            .iter()
            .filter(|(_, l)| l.publish)
            .map(|(c, _)| *c)
            .collect();
        for c in candidates {
            if !self.controller.authorize(c, Duration::from_secs(30)) {
                self.leases.remove(&c);
                self.retired.insert(c.endpoint.ip());
            } else {
                self.leases.get_mut(&c).unwrap().publish = false;
            }
        }
    }
    /// Must follow successful PF removal/state revocation. Same-IP active
    /// candidates retain one shared owner even if another tuple expired.
    pub fn cleanup(&mut self, store: &Store) -> Result<()> {
        let active: HashSet<_> = self.leases.keys().map(|c| c.endpoint.ip()).collect();
        for ip in self.retired.clone() {
            if !active.contains(&ip) {
                physical_routes::release(store, &self.owner, Some(ip))?;
            }
            self.retired.remove(&ip);
        }
        Ok(())
    }
    pub fn release_all(&mut self, store: &Store) -> Result<()> {
        self.close();
        physical_routes::release(store, &self.owner, None)
    }
}

#[derive(Default)]
struct Addresses {
    own: HashSet<IpAddr>,
    broadcasts: HashSet<IpAddr>,
    subnets: Vec<(String, IpAddr, IpAddr)>,
}
unsafe fn address(raw: *const libc::sockaddr) -> Option<IpAddr> {
    if raw.is_null() {
        return None;
    }
    if (*raw).sa_len < 2 {
        return None;
    }
    match (*raw).sa_family as i32 {
        libc::AF_INET if (*raw).sa_len as usize >= std::mem::size_of::<libc::sockaddr_in>() => {
            Some(IpAddr::V4(Ipv4Addr::from(
                std::ptr::read_unaligned(raw as *const libc::sockaddr_in)
                    .sin_addr
                    .s_addr
                    .to_ne_bytes(),
            )))
        }
        libc::AF_INET6 if (*raw).sa_len as usize >= std::mem::size_of::<libc::sockaddr_in6>() => {
            Some(IpAddr::V6(Ipv6Addr::from(
                std::ptr::read_unaligned(raw as *const libc::sockaddr_in6)
                    .sin6_addr
                    .s6_addr,
            )))
        }
        _ => None,
    }
}
fn mask_bytes(bytes: &[u8], family: i32) -> Option<IpAddr> {
    let length = *bytes.first()? as usize;
    let (begin, width, maximum) = match family {
        libc::AF_INET => (4, 4, std::mem::size_of::<libc::sockaddr_in>()),
        libc::AF_INET6 => (8, 16, std::mem::size_of::<libc::sockaddr_in6>()),
        _ => return None,
    };
    if length == 1
        || length > maximum
        || (length > 0 && length > bytes.len())
        || (length >= 2 && bytes[1] != libc::AF_UNSPEC as u8 && bytes[1] != family as u8)
    {
        return None;
    }
    let mut normalized = [0u8; 16];
    for index in 0..width {
        if begin + index < length {
            normalized[index] = bytes[begin + index];
        }
    }
    let value = if family == libc::AF_INET {
        u32::from_be_bytes(normalized[..4].try_into().unwrap()) as u128
    } else {
        u128::from_be_bytes(normalized)
    };
    let bits = if family == libc::AF_INET { 32 } else { 128 };
    let prefix = if bits == 32 {
        (value as u32).leading_ones()
    } else {
        value.leading_ones()
    };
    let expected = if prefix == 0 {
        0
    } else if bits == 32 {
        (u32::MAX << (32 - prefix)) as u128
    } else {
        u128::MAX << (128 - prefix)
    };
    if value != expected {
        return None;
    }
    Some(if family == libc::AF_INET {
        IpAddr::V4(Ipv4Addr::from(
            <[u8; 4]>::try_from(&normalized[..4]).unwrap(),
        ))
    } else {
        IpAddr::V6(Ipv6Addr::from(normalized))
    })
}
unsafe fn normalized_mask(raw: *const libc::sockaddr, family: i32) -> Option<IpAddr> {
    if raw.is_null() {
        return None;
    }
    let length = (*raw).sa_len as usize;
    if length == 0 {
        return mask_bytes(&[0], family);
    }
    let maximum = if family == libc::AF_INET {
        std::mem::size_of::<libc::sockaddr_in>()
    } else {
        std::mem::size_of::<libc::sockaddr_in6>()
    };
    if length == 1 || length > maximum {
        return None;
    }
    mask_bytes(std::slice::from_raw_parts(raw.cast(), length), family)
}
impl Addresses {
    fn read() -> Result<Self> {
        let mut ptr = std::ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut ptr) } != 0 {
            bail!("Cannot verify local network addresses");
        }
        let mut snapshot = Self::default();
        let mut current = ptr;
        let mut valid = true;
        unsafe {
            while !current.is_null() {
                let row = &*current;
                if let Some(ip) = address(row.ifa_addr) {
                    snapshot.own.insert(ip);
                    let name = CStr::from_ptr(row.ifa_name).to_string_lossy().into_owned();
                    if let Some(mask) =
                        normalized_mask(row.ifa_netmask, (*row.ifa_addr).sa_family as i32)
                    {
                        snapshot.subnets.push((name, ip, mask));
                        if row.ifa_flags & libc::IFF_BROADCAST as u32 != 0 {
                            let configured = address(row.ifa_dstaddr);
                            if (!row.ifa_dstaddr.is_null() && configured.is_none())
                                || !snapshot.remember_broadcast(ip, mask, configured)
                            {
                                valid = false;
                            }
                        }
                    } else if !name.starts_with("utun")
                        && row.ifa_flags & libc::IFF_LOOPBACK as u32 == 0
                    {
                        valid = false;
                    }
                } else if !row.ifa_addr.is_null()
                    && matches!(
                        (*row.ifa_addr).sa_family as i32,
                        libc::AF_INET | libc::AF_INET6
                    )
                {
                    valid = false;
                }
                current = row.ifa_next;
            }
            libc::freeifaddrs(ptr);
        }
        if snapshot.own.is_empty() || !valid {
            bail!("Local network address snapshot is empty");
        }
        Ok(snapshot)
    }
    fn remember_broadcast(&mut self, ip: IpAddr, mask: IpAddr, configured: Option<IpAddr>) -> bool {
        if configured.is_some_and(|actual| actual.is_ipv4() != ip.is_ipv4()) {
            return false;
        }
        if let (IpAddr::V4(ip), IpAddr::V4(mask)) = (ip, mask) {
            self.broadcasts
                .insert(IpAddr::V4(Ipv4Addr::from(u32::from(ip) | !u32::from(mask))));
        }
        if let Some(actual) = configured {
            self.broadcasts.insert(actual);
        }
        true
    }
    fn on_link(&self, ip: IpAddr, interface: &str) -> bool {
        self.subnets.iter().any(|(name, own, mask)| {
            name == interface
                && match (ip, *own, *mask) {
                    (IpAddr::V4(ip), IpAddr::V4(own), IpAddr::V4(mask)) => {
                        u32::from(ip) & u32::from(mask) == u32::from(own) & u32::from(mask)
                    }
                    (IpAddr::V6(ip), IpAddr::V6(own), IpAddr::V6(mask)) => {
                        u128::from(ip) & u128::from(mask) == u128::from(own) & u128::from(mask)
                    }
                    _ => false,
                }
        })
    }
}
fn candidate_address(
    endpoint: SocketAddr,
    snapshot: &Addresses,
    mesh: &HashSet<IpAddr>,
    allow_lan: bool,
) -> bool {
    let ip = endpoint.ip();
    if endpoint.port() == 0
        || snapshot.own.contains(&ip)
        || snapshot.broadcasts.contains(&ip)
        || mesh.contains(&ip)
    {
        return false;
    }
    match ip {
        IpAddr::V4(ip) => {
            let octets = ip.octets();
            octets[0] != 0
                && octets[0] < 224
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !(octets[0] == 100 && (64..=127).contains(&octets[1]))
                && !(octets[0] == 192 && octets[1] == 0 && matches!(octets[2], 0 | 2))
                && !(octets[0] == 198
                    && (matches!(octets[1], 18 | 19) || (octets[1] == 51 && octets[2] == 100)))
                && !(octets[0] == 203 && octets[1] == 0 && octets[2] == 113)
                && (allow_lan || !ip.is_private())
        }
        IpAddr::V6(ip) => {
            // Require global unicast or an explicitly allowed ULA. No mapped
            // IPv4, scoped link-local, multicast, loopback or Mesh overlay.
            matches!(endpoint,SocketAddr::V6(a) if a.scope_id()==0 && a.flowinfo()==0)
                && (ip.segments()[0] & 0xe000 == 0x2000
                    || (allow_lan && ip.segments()[0] & 0xfe00 == 0xfc00))
                && ip.segments()[0..3] != [0xfd74, 0x656c, 0x696f]
                && ip.segments()[0..2] != [0x2001, 0x0db8]
        }
    }
}
#[cfg(test)]
#[path = "mesh_transport_tests.rs"]
mod tests;
