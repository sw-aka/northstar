//! Nonblocking authorization for physical Meshnet transport. No networking or OS policy lives here.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, RwLock,
    },
    time::{Duration, Instant},
};

pub type PublicKey = [u8; 32];
const MAX_ENTRIES: usize = 128;
const PER_PEER: usize = 8;
const PENDING_TTL: Duration = Duration::from_secs(5);
const DENIED_TTL: Duration = Duration::from_secs(2);
const MAX_LEASE: Duration = Duration::from_secs(60);
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathSnapshot {
    pub generation: u64,
    pub available: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Purpose {
    Probe,
    WireGuard,
    Infrastructure,
}
/// Public metadata only. An instance/epoch mismatch is never accepted by another scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Candidate {
    pub instance: u64,
    pub epoch: u64,
    pub path_generation: u64,
    pub peer: PublicKey,
    pub endpoint: SocketAddr,
    pub purpose: Purpose,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopeStamp {
    pub instance: u64,
    pub epoch: u64,
    pub path_generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Ready,
    Pending,
    Denied,
}
/// Public aggregate health only; no endpoint, key or device identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopeHealth {
    pub closed: bool,
    pub path_available: bool,
    pub path_generation: u64,
    pub configured_peers: usize,
    pub registered_relays: usize,
    pub registered_services: usize,
}
/// Aggregate current physical lease state; never contains endpoint or key data.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ScopeSummary {
    pub ready: usize,
    pub pending: usize,
}
#[derive(Clone)]
pub struct ScopeReader {
    inner: Option<Arc<Inner>>,
}
/// Only the Engine broker receives this capability. Packet code cannot publish physical readiness.
pub struct ScopeController {
    inner: Arc<Inner>,
}
/// The core WG controller obtains this restricted capability for actual proxy-owned loopback sockets.
#[derive(Clone)]
pub struct RelayRegistrar {
    inner: Option<Arc<Inner>>,
}
struct Inner {
    instance: u64,
    path: fn() -> PathSnapshot,
    state: RwLock<State>,
}
struct State {
    closed: bool,
    epoch: u64,
    peers: HashSet<PublicKey>,
    infrastructure: HashSet<(PublicKey, SocketAddr)>,
    relays: HashSet<(PublicKey, SocketAddr)>,
    services: HashSet<(PublicKey, SocketAddr)>,
    entries: HashMap<Candidate, Entry>,
    queue: VecDeque<Candidate>,
}
#[derive(Clone, Copy)]
enum Entry {
    Pending(Instant),
    Ready(Instant),
    Denied(Instant),
}
impl Entry {
    fn expires(self) -> Instant {
        match self {
            Self::Pending(t) | Self::Ready(t) | Self::Denied(t) => t,
        }
    }
}
impl Default for ScopeReader {
    fn default() -> Self {
        fn unavailable() -> PathSnapshot {
            PathSnapshot {
                generation: 0,
                available: false,
            }
        }
        let (controller, reader) = ScopeController::mesh(unavailable);
        controller.close();
        reader
    }
}
impl ScopeController {
    pub fn mesh(path: fn() -> PathSnapshot) -> (Self, ScopeReader) {
        let inner = Arc::new(Inner {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            path,
            state: RwLock::new(State {
                closed: false,
                epoch: 1,
                peers: HashSet::new(),
                infrastructure: HashSet::new(),
                relays: HashSet::new(),
                services: HashSet::new(),
                entries: HashMap::new(),
                queue: VecDeque::new(),
            }),
        });
        (
            Self {
                inner: inner.clone(),
            },
            ScopeReader { inner: Some(inner) },
        )
    }
    /// Call before publishing a new Mesh map. Unchanged membership does not interrupt valid flows.
    pub fn set_peers(&self, peers: impl IntoIterator<Item = PublicKey>) {
        let peers = peers.into_iter().collect();
        let mut s = self.inner.state.write().unwrap();
        if s.peers != peers {
            s.peers = peers;
            invalidate(&mut s);
            let peers = s.peers.clone();
            s.relays.retain(|(key, _)| peers.contains(key));
        }
    }
    pub fn set_infrastructure(&self, endpoints: impl IntoIterator<Item = (PublicKey, SocketAddr)>) {
        let endpoints = endpoints
            .into_iter()
            .filter(|(_, a)| physical_address(*a))
            .collect();
        let mut s = self.inner.state.write().unwrap();
        if s.infrastructure != endpoints {
            s.infrastructure = endpoints;
            invalidate(&mut s);
        }
    }
    pub fn drain_requests(&self, limit: usize) -> Vec<Candidate> {
        let mut s = self.inner.state.write().unwrap();
        let path = (self.inner.path)();
        let now = Instant::now();
        prune(&mut s, now, path.generation);
        (0..limit.min(MAX_ENTRIES))
            .filter_map(|_| s.queue.pop_front())
            .collect()
    }
    /// Returns false if stale, closed, unrequested or no longer a member. Install/verify PF and routes BEFORE calling.
    pub fn authorize(&self, c: Candidate, ttl: Duration) -> bool {
        let mut s = self.inner.state.write().unwrap();
        let path = (self.inner.path)();
        let now = Instant::now();
        if !valid(&self.inner, &s, c, path)
            || ttl.is_zero()
            || !matches!(s.entries.get(&c),Some(Entry::Pending(t)|Entry::Ready(t)) if *t>now)
        {
            return false;
        }
        s.entries.insert(c, Entry::Ready(now + ttl.min(MAX_LEASE)));
        true
    }
    pub fn deny(&self, c: Candidate) {
        let mut s = self.inner.state.write().unwrap();
        if s.entries.contains_key(&c) {
            s.entries
                .insert(c, Entry::Denied(Instant::now() + DENIED_TTL));
        }
    }
    /// Synchronously invalidates physical sends; exact local relay/service tuples survive. Drop its internal guard before any Device stop/configure or OS policy operation.
    pub fn revoke_all(&self) {
        let mut s = self.inner.state.write().unwrap();
        invalidate(&mut s);
    }
    pub fn close(&self) {
        let mut s = self.inner.state.write().unwrap();
        s.closed = true;
        s.relays.clear();
        s.services.clear();
        invalidate(&mut s);
    }
    pub fn active_candidates(&self) -> Vec<Candidate> {
        let s = self.inner.state.read().unwrap();
        let path = (self.inner.path)();
        let now = Instant::now();
        s.entries
            .iter()
            .filter_map(|(c, e)| matches!(e,Entry::Ready(t) if *t>now).then_some(c))
            .filter(|c| valid(&self.inner, &s, **c, path))
            .copied()
            .collect()
    }
}
impl ScopeReader {
    /// Explicit role for standalone VPN. Never use this for a Mesh device.
    pub fn vpn() -> Self {
        Self { inner: None }
    }
    pub fn relays(&self) -> RelayRegistrar {
        RelayRegistrar {
            inner: self.inner.clone(),
        }
    }
    pub fn stamp(&self) -> Option<ScopeStamp> {
        let Some(inner) = &self.inner else {
            return Some(ScopeStamp {
                instance: 0,
                epoch: 0,
                path_generation: 0,
            });
        };
        let s = inner.state.read().unwrap();
        let p = (inner.path)();
        (!s.closed && p.available).then_some(ScopeStamp {
            instance: inner.instance,
            epoch: s.epoch,
            path_generation: p.generation,
        })
    }
    pub fn is_strict(&self) -> bool {
        self.inner.is_some()
    }
    pub fn decision(&self, peer: PublicKey, endpoint: SocketAddr, purpose: Purpose) -> Decision {
        self.with_ready(peer, endpoint, purpose, || ())
            .map(|_| Decision::Ready)
            .unwrap_or_else(|d| d)
    }
    pub fn health(&self) -> ScopeHealth {
        let Some(inner) = &self.inner else {
            return ScopeHealth {
                closed: false,
                path_available: true,
                path_generation: 0,
                configured_peers: 0,
                registered_relays: 0,
                registered_services: 0,
            };
        };
        let state = inner.state.read().unwrap();
        let path = (inner.path)();
        ScopeHealth {
            closed: state.closed,
            path_available: path.available,
            path_generation: path.generation,
            configured_peers: state.peers.len(),
            registered_relays: state.relays.len(),
            registered_services: state.services.len(),
        }
    }
    /// Passive exact admission check. Unlike decision(), this never queues work.
    pub fn is_ready(&self, peer: PublicKey, endpoint: SocketAddr, purpose: Purpose) -> bool {
        let Some(inner) = &self.inner else {
            return true;
        };
        let s = inner.state.read().unwrap();
        if s.closed {
            return false;
        }
        if owned_local(&s, peer, endpoint, purpose) {
            return true;
        }
        let path = (inner.path)();
        let now = Instant::now();
        let c = candidate(inner, &s, peer, endpoint, purpose, path);
        valid(inner, &s, c, path) && matches!(s.entries.get(&c),Some(Entry::Ready(t)) if *t>now)
    }
    /// Passive bounded counts. Expired/stale/denied tuples are excluded without pruning or refreshing.
    pub fn summary(&self) -> ScopeSummary {
        let Some(inner) = &self.inner else {
            return ScopeSummary::default();
        };
        let s = inner.state.read().unwrap();
        let path = (inner.path)();
        let now = Instant::now();
        let mut result = ScopeSummary::default();
        for (c, e) in &s.entries {
            if valid(inner, &s, *c, path) {
                match e {
                    Entry::Ready(t) if *t > now => result.ready += 1,
                    Entry::Pending(t) if *t > now => result.pending += 1,
                    _ => {}
                }
            }
        }
        result
    }
    pub fn decision_for_stamp(
        &self,
        expected: ScopeStamp,
        peer: PublicKey,
        endpoint: SocketAddr,
        purpose: Purpose,
    ) -> Decision {
        self.with_ready_matching(Some(expected), peer, endpoint, purpose, || ())
            .map(|_| Decision::Ready)
            .unwrap_or_else(|d| d)
    }
    /// Runs only a synchronous nonblocking send while the read lock linearizes authorization/revocation.
    /// A queued kernel datagram cannot be recalled. Never await or call controller/Device methods in `send`.
    pub fn with_ready<T>(
        &self,
        peer: PublicKey,
        endpoint: SocketAddr,
        purpose: Purpose,
        send: impl FnOnce() -> T,
    ) -> Result<T, Decision> {
        self.with_ready_matching(None, peer, endpoint, purpose, send)
    }
    fn with_ready_matching<T>(
        &self,
        expected: Option<ScopeStamp>,
        peer: PublicKey,
        endpoint: SocketAddr,
        purpose: Purpose,
        send: impl FnOnce() -> T,
    ) -> Result<T, Decision> {
        let Some(inner) = &self.inner else {
            if expected.is_some_and(|s| {
                s != ScopeStamp {
                    instance: 0,
                    epoch: 0,
                    path_generation: 0,
                }
            }) {
                return Err(Decision::Denied);
            }
            return Ok(send());
        };
        {
            let s = inner.state.read().unwrap();
            if s.closed {
                return Err(Decision::Denied);
            }
            let path = (inner.path)();
            let now = Instant::now();
            if expected.is_some_and(|e| {
                e != ScopeStamp {
                    instance: inner.instance,
                    epoch: s.epoch,
                    path_generation: path.generation,
                }
            }) {
                return Err(Decision::Denied);
            }
            if owned_local(&s, peer, endpoint, purpose) {
                return Ok(send());
            }
            if !path.available {
                return Err(Decision::Denied);
            }
            let c = candidate(inner, &s, peer, endpoint, purpose, path);
            if !valid(inner, &s, c, path) {
                return Err(Decision::Denied);
            }
            match s.entries.get(&c) {
                Some(Entry::Ready(t)) if *t > now => return Ok(send()),
                Some(Entry::Pending(t)) if *t > now => return Err(Decision::Pending),
                Some(Entry::Denied(t)) if *t > now => return Err(Decision::Denied),
                _ => {}
            }
        }
        let mut s = inner.state.write().unwrap();
        let live = (inner.path)();
        let now = Instant::now();
        if expected.is_some_and(|e| {
            e != ScopeStamp {
                instance: inner.instance,
                epoch: s.epoch,
                path_generation: live.generation,
            }
        }) {
            return Err(Decision::Denied);
        }
        prune(&mut s, now, live.generation);
        let c = candidate(inner, &s, peer, endpoint, purpose, live);
        if !valid(inner, &s, c, live) {
            return Err(Decision::Denied);
        }
        if let Some(e) = s.entries.get(&c) {
            return Err(match e {
                Entry::Ready(_) => Decision::Pending,
                Entry::Pending(_) => Decision::Pending,
                Entry::Denied(_) => Decision::Denied,
            });
        }
        if s.entries.len() >= MAX_ENTRIES
            || s.entries.keys().filter(|c| c.peer == peer).count() >= PER_PEER
        {
            return Err(Decision::Denied);
        }
        s.entries.insert(c, Entry::Pending(now + PENDING_TTL));
        s.queue.push_back(c);
        Err(Decision::Pending)
    }
    /// Cookie packets do not identify an authenticated peer. They never enqueue a candidate.
    pub fn with_ready_cookie<T>(
        &self,
        endpoint: SocketAddr,
        send: impl FnOnce() -> T,
    ) -> Option<T> {
        let Some(inner) = &self.inner else {
            return Some(send());
        };
        let s = inner.state.read().unwrap();
        if s.closed {
            return None;
        }
        let path = (inner.path)();
        let now = Instant::now();
        let mut unique = None;
        let keys = s
            .entries
            .iter()
            .filter(|(c, e)| {
                c.endpoint == endpoint
                    && c.purpose == Purpose::WireGuard
                    && valid(inner, &s, **c, path)
                    && matches!(e,Entry::Ready(t) if *t>now)
            })
            .map(|(c, _)| c.peer)
            .chain(
                s.relays
                    .iter()
                    .filter(|(key, a)| *a == endpoint && s.peers.contains(key))
                    .map(|(k, _)| *k),
            )
            .chain(
                s.services
                    .iter()
                    .filter(|(_, a)| *a == endpoint)
                    .map(|(k, _)| *k),
            );
        for key in keys {
            if unique.is_some_and(|old| old != key) {
                return None;
            }
            unique = Some(key);
        }
        unique.map(|_| send())
    }
}
impl RelayRegistrar {
    /// Trusted library-owned virtual DNS service; cannot authorize any physical address.
    pub fn replace_services(&self, tuples: impl IntoIterator<Item = (PublicKey, SocketAddr)>) {
        if let Some(inner) = &self.inner {
            let mut s = inner.state.write().unwrap();
            s.services = tuples
                .into_iter()
                .filter(|(_, a)| a.ip().is_loopback() && a.port() != 0)
                .take(MAX_ENTRIES)
                .collect();
        }
    }
    /// Only trusted actual proxy map; cannot authorize any physical address.
    pub fn replace(&self, tuples: impl IntoIterator<Item = (PublicKey, SocketAddr)>) {
        if let Some(inner) = &self.inner {
            let mut s = inner.state.write().unwrap();
            s.relays = tuples
                .into_iter()
                .filter(|(k, a)| a.ip().is_loopback() && a.port() != 0 && s.peers.contains(k))
                .collect();
        }
    }
}
// Only core-registered exact sockets. Candidate input can never populate these tables.
fn owned_local(s: &State, peer: PublicKey, endpoint: SocketAddr, purpose: Purpose) -> bool {
    purpose == Purpose::WireGuard
        && endpoint.ip().is_loopback()
        && ((s.peers.contains(&peer) && s.relays.contains(&(peer, endpoint)))
            || s.services.contains(&(peer, endpoint)))
}
fn candidate(
    i: &Inner,
    s: &State,
    peer: PublicKey,
    endpoint: SocketAddr,
    purpose: Purpose,
    p: PathSnapshot,
) -> Candidate {
    Candidate {
        instance: i.instance,
        epoch: s.epoch,
        path_generation: p.generation,
        peer,
        endpoint,
        purpose,
    }
}
fn valid(i: &Inner, s: &State, c: Candidate, p: PathSnapshot) -> bool {
    !s.closed
        && p.available
        && c.instance == i.instance
        && c.epoch == s.epoch
        && c.path_generation == p.generation
        && physical_address(c.endpoint)
        && match c.purpose {
            Purpose::Infrastructure => s.infrastructure.contains(&(c.peer, c.endpoint)),
            Purpose::WireGuard => {
                s.peers.contains(&c.peer) || s.infrastructure.contains(&(c.peer, c.endpoint))
            }
            Purpose::Probe => s.peers.contains(&c.peer),
        }
}
fn physical_address(a: SocketAddr) -> bool {
    match a {
        SocketAddr::V4(a) => {
            a.port() != 0
                && !a.ip().is_unspecified()
                && !a.ip().is_loopback()
                && !a.ip().is_multicast()
                && !a.ip().is_broadcast()
                && !a.ip().is_link_local()
        }
        SocketAddr::V6(_) => false,
    }
}
fn invalidate(s: &mut State) {
    s.epoch = s.epoch.wrapping_add(1);
    s.entries.clear();
    s.queue.clear();
}
fn prune(s: &mut State, now: Instant, path: u64) {
    s.entries
        .retain(|c, e| e.expires() > now && c.path_generation == path);
    let entries = &s.entries;
    s.queue.retain(|c| entries.contains_key(c));
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
