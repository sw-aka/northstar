use crate::{
    api::{City, Country, NordApi, Server, ServerSummary},
    firewall::{Endpoint, Firewall, FirewallStatus, KillSwitchMode, PfPolicy, TransportProtocol},
    mesh::{
        MeshApi, MeshOverview,
        PeerChanges,
    },
    mesh_health::{Contact, MeshActivity, Observation, PeerHealth, Receiving},
    mesh_ping::Pinger,
    network::{Gateway, Network},
    recovery::{PathState, Retry},
    statistics::{TrafficCounter, TrafficStatistics},
    store::{
        AutoConnectLocation, NetworkPreferences, PrivateState, RecentCountry, Store, VpnProtocol,
    },
};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use telio_core::{
    connection_config::VpnConnectionConfigBuilder,
    device::{AdapterType, Device, DeviceConfig},
};
use telio_crypto::{PublicKey, SecretKey};
use telio_model::{config::Config, features::Features, mesh::NodeState};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Status {},
    Start {},
    Stop {
        /// Release Keep blocked until the service starts again. The saved mode
        /// stays, so the next start blocks again.
        #[serde(default)]
        unblock: bool,
    },
    Countries {},
    Cities {
        country: String,
    },
    Servers {
        country: Option<String>,
        city: Option<u64>,
    },
    Groups {},
    ClearRecents {},
    Login {
        token: String,
    },
    LoginResetMeshnet {},
    LoginCancel {},
    Logout {},
    Connect {
        country: Option<String>,
        city: Option<u64>,
        server: Option<String>,
        #[serde(default)]
        quick: bool,
    },
    Disconnect {},
    Pause {
        seconds: u64,
    },
    Resume {},
    NetworkPreferences {
        kill_switch: Option<KillSwitchMode>,
        allow_lan: Option<bool>,
        dns_servers: Option<Vec<IpAddr>>,
        vpn_protocol: Option<VpnProtocol>,
        post_quantum: Option<bool>,
        vpn_group: Option<crate::api::VpnGroup>,
    },
    MeshDirect {
        enabled: bool,
    },
    MeshDevices {},
    FileTransferStart {},
    FileTransferStop {},
    MeshPeerUpdate {
        peer_id: String,
        changes: PeerChanges,
    },
    MeshNickname {
        nickname: String,
    },
    MeshPeerRemove {
        peer_id: String,
    },
    Meshnet {
        enabled: bool,
    },
    MeshRoute {
        peer_id: Option<String>,
    },
    MeshHost {
        enabled: bool,
    },
    TrustNetwork {
        id: String,
        label: Option<String>,
        trusted: bool,
    },
    Preferences {
        auto_connect_vpn: Option<bool>,
        auto_connect_meshnet: Option<bool>,
        auto_connect_location: Option<AutoConnectLocation>,
        quick_connect_location: Option<AutoConnectLocation>,
    },
}
#[derive(Serialize)]
pub struct Preferences {
    pub auto_connect_vpn: bool,
    pub auto_connect_meshnet: bool,
    pub auto_connect_location: AutoConnectLocation,
    pub quick_connect_location: AutoConnectLocation,
}
#[derive(Serialize)]
pub struct Peer {
    pub connection_type: String,
    /// Whether the device answers pings. Absent while it is not connected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact: Option<Contact>,
    /// Seconds until this Mac contacts the device again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_in: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    pub name: String,
    pub addresses: Vec<IpAddr>,
    pub state: String,
}
#[derive(Serialize)]
pub struct MeshTransportSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<crate::mesh_transport::Diagnostics>,
    pub ready_endpoints: usize,
    pub pending_endpoints: usize,
    pub direct_peers: usize,
    pub relay_peers: usize,
}
#[derive(Serialize)]
pub struct Status {
    pub version: &'static str,
    pub source: &'static str,
    pub logged_in: bool,
    pub auth_required: bool,
    pub vpn: String,
    pub meshnet: String,
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub server: Option<String>,
    pub vpn_interface: Option<String>,
    pub mesh_interface: Option<String>,
    pub mesh_name: Option<String>,
    pub mesh_addresses: Vec<IpAddr>,
    pub peers: Vec<Peer>,
    pub mesh_transport: MeshTransportSummary,
    pub connected_since: Option<u64>,
    pub error: Option<String>,
    pub vpn_desired: bool,
    pub meshnet_desired: bool,
    pub network: &'static str,
    pub preferences: Preferences,
    pub recent_countries: Vec<RecentCountry>,
    pub city: Option<String>,
    pub paused_until: Option<u64>,
    pub firewall: FirewallStatus,
    pub network_preferences: NetworkPreferences,
    /// Whether Meshnet devices may use direct paths.
    pub mesh_direct: bool,
    pub statistics: TrafficStatistics,
    pub post_quantum_active: bool,
    pub vpn_protocol: VpnProtocol,
    pub vpn_group: crate::api::VpnGroup,
    pub mesh_routing: MeshRoutingStatus,
    pub network_policy: NetworkPolicyStatus,
}
#[derive(Serialize)]
pub struct MeshRoutingStatus {
    exit_peer: Option<String>,
    exit_name: Option<String>,
    state: &'static str,
    hosting: bool,
    hosting_desired: bool,
    hosting_supported: bool,
}
#[derive(Serialize)]
pub struct NetworkPolicyStatus {
    current_network: Option<crate::network_trust::TrustedNetwork>,
    trusted_networks: Vec<crate::network_trust::TrustedNetwork>,
    trusted: bool,
}
#[derive(Default, Serialize)]
pub struct Response {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub countries: Option<Vec<Country>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Names a failure the caller can offer to resolve.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cities: Option<Vec<City>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub servers: Option<Vec<ServerSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<MeshOverview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<crate::api::GroupAvailability>>,
}
#[derive(Serialize)]
pub struct FileAuth {
    private_key: String,
    addresses: Vec<IpAddr>,
    peers: Vec<FilePeer>,
}
fn physical_peer_endpoint(endpoint: std::net::SocketAddr) -> Option<Endpoint> {
    // Relayed libtelio peers can expose an internal loopback proxy endpoint.
    // Loopback already has its own stateless pass; it is not a physical-network
    // transport exception. Unusable observations must not invalidate the whole
    // protection policy or turn into a wildcard port/address allowance.
    let address = endpoint.ip();
    (endpoint.port() != 0
        && !address.is_loopback()
        && !address.is_unspecified()
        && !address.is_multicast())
    .then_some(Endpoint {
        address,
        port: endpoint.port(),
        protocol: TransportProtocol::Udp,
    })
}
#[derive(Serialize)]
struct FilePeer {
    public_key: PublicKey,
    addresses: Vec<IpAddr>,
    allow_send_files: bool,
    peer_allows_send_files: bool,
    always_accept_files: bool,
}
impl Response {
    pub fn failure(message: String) -> Self {
        Self {
            ok: false,
            status: None,
            countries: None,
            error: Some(message),
            ..Default::default()
        }
    }
}
/// Credentials Nord accepted. Do not derive Debug or Serialize.
enum SignIn {
    AccessToken(String),
    Session(crate::oauth::AuthTokens),
}
impl SignIn {
    fn token(&self) -> &str {
        match self {
            Self::AccessToken(token) => token,
            Self::Session(tokens) => &tokens.token,
        }
    }
    fn apply(self, saved: &mut PrivateState) {
        saved.auth_required = false;
        saved.renewal_id = None;
        match self {
            Self::AccessToken(token) => {
                saved.token = Some(token);
                saved.renew_token = None;
                saved.token_expires_at = None;
            }
            Self::Session(tokens) => {
                saved.token = Some(tokens.token);
                saved.renew_token = Some(tokens.renew_token);
                saved.token_expires_at = Some(tokens.expires_at_epoch);
            }
        }
    }
}
/// A sign-in Nord accepted while this Mac's saved Meshnet device is gone. It
/// waits in memory only for the user to allow a new device.
struct HeldSignIn {
    sign_in: SignIn,
    mesh_id: String,
    held: Instant,
}
impl HeldSignIn {
    const LIFETIME: Duration = Duration::from_secs(10 * 60);
    fn expired(&self) -> bool {
        self.held.elapsed() >= Self::LIFETIME
    }
    /// The state after the user allowed a new Meshnet device. The old key and
    /// hardware ID are never registered again, so a different Nord account
    /// cannot be linked to them. Routing used permissions of the old device.
    fn into_new_device(self, saved: &PrivateState) -> Result<PrivateState> {
        anyhow::ensure!(
            !self.expired() && saved.mesh_id.as_deref() == Some(self.mesh_id.as_str()),
            "Sign in again before setting up Meshnet"
        );
        let mut updated = saved.clone();
        self.sign_in.apply(&mut updated);
        updated.mesh_id = None;
        updated.mesh_key = None;
        updated.hardware_id = uuid::Uuid::new_v4().to_string();
        updated.mesh_exit_peer = None;
        updated.mesh_hosting = false;
        Ok(updated)
    }
}
/// A lost reply can leave a key that Nord registered but this Mac has no device
/// ID for. A different sign-in may be another account, so start with a new key.
fn forget_unconfirmed_device(saved: &mut PrivateState, token: &str) {
    if saved.mesh_id.is_none() && saved.mesh_key.is_some() && saved.token.as_deref() != Some(token) {
        saved.mesh_key = None;
        saved.hardware_id = uuid::Uuid::new_v4().to_string();
    }
}
const LIVE_RENEWAL_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Renewing a token that still works can help with one refused request, but a
/// request that Nord keeps refusing must not renew every time.
fn live_renewal_due(since_last: Option<Duration>) -> bool {
    since_last.is_none_or(|elapsed| elapsed >= LIVE_RENEWAL_INTERVAL)
}
/// What an HTTP 401 for one request means for the whole sign-in.
#[derive(Debug, PartialEq, Eq)]
enum Session {
    /// There is a new access token. The request can be repeated.
    Renewed,
    /// Nord still accepts the token, or could not be asked.
    Unchanged,
    /// Nord refused the token and there is no way to renew it.
    Ended,
}
/// `live` is Nord's answer to a plain request with the token. Only a refusal
/// ends a session: an outage never does.
fn judge_session(live: Result<()>, renew: Option<impl FnOnce() -> Result<()>>) -> Session {
    let refused = match &live {
        Ok(()) => false,
        Err(error) if crate::auth::rejected(error) => true,
        Err(_) => return Session::Unchanged,
    };
    match renew.map(|renew| renew()) {
        Some(Ok(())) => Session::Renewed,
        Some(Err(error)) if refused && crate::auth::rejected(&error) => Session::Ended,
        None if refused => Session::Ended,
        _ => Session::Unchanged,
    }
}
/// Run `call`, and once more if Nord refused the token and `check` renewed it.
/// `check` gets whether it may renew. The error is an authentication rejection
/// only when the session has ended.
fn retry_after_renewal<S, T>(
    state: &mut S,
    mut call: impl FnMut(&mut S) -> Result<T>,
    mut check: impl FnMut(&mut S, bool) -> Session,
) -> Result<T> {
    let mut status = None;
    for may_renew in [true, false] {
        let error = match call(state) {
            Err(error) if crate::auth::rejected(&error) => error,
            result => return result,
        };
        status = error
            .downcast_ref::<crate::mesh::Refused>()
            .and_then(|refused| refused.status)
            .or(Some((401, None)));
        match check(state, may_renew) {
            Session::Renewed => {}
            Session::Unchanged => break,
            Session::Ended => return Err(crate::auth::AuthenticationRejected.into()),
        }
    }
    Err(crate::mesh::Refused {
        message: "Nord did not accept this request, but you are still signed in",
        status,
    }
    .into())
}
/// Nord refused a permission change, so the grants in use should still be right.
#[derive(Debug)]
struct GrantsUnchanged(String);
impl GrantsUnchanged {
    /// `advice` follows Nord's refusal. Any other failure can hide a change.
    fn if_refused(error: anyhow::Error, advice: &str) -> anyhow::Error {
        if error.is::<crate::mesh::Refused>() && !crate::auth::rejected(&error) {
            return Self(format!("{error}{advice}")).into();
        }
        error
    }
}
impl std::fmt::Display for GrantsUnchanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for GrantsUnchanged {}
#[derive(Debug)]
struct MeshDeviceMissing;
impl MeshDeviceMissing {
    const CODE: &'static str = "mesh_device_missing";
}
impl std::fmt::Display for MeshDeviceMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("You signed in to Nord, but the Meshnet device Northstar used on this Mac is not in that account. Sign in to the account you used before, or set up Northstar's Meshnet again on this Mac.")
    }
}
impl std::error::Error for MeshDeviceMissing {}
struct OffTransition<'a> {
    firewall: &'a mut Firewall,
    broker: Option<&'a mut crate::mesh_transport::Broker>,
    store: &'a Store,
    policy: &'a PfPolicy,
}
impl crate::mesh_transport::ProtectionRelease for OffTransition<'_> {
    fn guard(&mut self) -> Result<()> {
        if self.firewall.status().active {
            let mut guard = self.policy.clone();
            guard.active = true;
            guard.mode = KillSwitchMode::Strict;
            self.firewall.apply(&guard)?;
        }
        Ok(())
    }
    fn cleanup(&mut self) -> Result<()> {
        if let Some(broker) = self.broker.as_mut() {
            broker.cleanup(self.store)?;
        }
        Ok(())
    }
    fn release(&mut self) -> Result<()> {
        self.firewall.apply(self.policy)
    }
}

struct Tunnel {
    device: Device,
    interface: Option<String>,
    network: Network,
    mesh_device: bool,
    transport: Option<crate::mesh_transport::Broker>,
}
impl Tunnel {
    fn new(store: &Store, kind: &'static str) -> Result<Self> {
        let mut features = Features::default();
        features.hide_user_data = true;
        if kind == "mesh" {
            // AllowedIPs authenticates a peer's source address, but does not
            // enforce incoming, LAN or routing grants. The required Rust
            // firewall is constructed during Device::start; a failed
            // construction must fail startup instead of bypassing grants.
            features.firewall = Some(Default::default());
            features.nicknames = true;
            // Meshnet's returned IPv6 addresses remain peer-only overlay
            // addresses. This does not enable IPv6 VPN exit or host forwarding.
            features.ipv6 = true;
            features.direct = Some(telio_model::features::FeatureDirect {
                providers: Some([
                    telio_model::features::EndpointProvider::Local,
                    telio_model::features::EndpointProvider::Stun,
                ].into()),
                ..Default::default()
            });
        }
        features.lana = None;
        features.nurse = None;
        features.link_detection = Some(telio_model::features::FeatureLinkDetection {
            rtt_seconds: 5,
            use_for_downgrade: true,
        });
        let device = Device::new(features, |_| {}, None)?;
        Ok(Self {
            device,
            interface: None,
            network: Network::recover(store, kind)?,
            mesh_device: kind == "mesh",
            transport: None,
        })
    }
    fn start(&mut self, key: SecretKey, store:&Store) -> Result<()> {
        if self.interface.is_some() {
            return Ok(());
        }
        // A closed previous scope may still own a failed cleanup journal.
        // Never replace that retry handle with a fresh start instance.
        if let Some(transport)=self.transport.as_mut(){transport.release_all(store)?;}
        self.transport=None;
        let index = (10..250)
            .find(|i| Network::interface_available(*i))
            .context("No available utun interface")?;
        let name = format!("utun{index}");
        let transport = self.mesh_device.then(crate::mesh_transport::Broker::new);
        self.device.start(DeviceConfig {
            private_key: key,
            adapter: AdapterType::NepTUN,
            name: Some(name.clone()),
            mtu: Some(1420),
            transport_scope: transport.as_ref().map(|b|b.reader()).unwrap_or_else(northstar_transport::ScopeReader::vpn),
            ..Default::default()
        })?;
        self.interface = Some(name);
        self.transport = transport;
        Ok(())
    }
    fn stop(&mut self, store: &Store) -> Result<()> {
        if let Some(transport)=self.transport.as_mut(){transport.close();}
        let result = self.network.clear(store);
        self.device.stop();
        self.interface = None;
        let transports=self.transport.as_mut().map(|b|b.release_all(store)).transpose();
        if transports.is_ok(){self.transport=None;}
        transports?;
        result
    }
}
/// The servers of the chosen place that failed since one last carried traffic,
/// so that retries move down Nord's list, best first.
#[derive(Default)]
struct FailedServers {
    failed: Vec<IpAddr>,
    /// Failed just now, but maybe only because this Mac lost its internet. The
    /// next probe of the physical path decides; until then nothing is chosen.
    suspect: Option<IpAddr>,
}
impl FailedServers {
    fn suspect(&mut self, station: IpAddr) {
        self.suspect = Some(station);
    }
    fn undecided(&self) -> bool {
        self.suspect.is_some()
    }
    fn probed(&mut self, internet_works: bool) {
        if let Some(station) = self.suspect.take() {
            if internet_works && !self.failed.contains(&station) {
                self.failed.push(station);
            }
        }
    }
    /// A failed server is only chosen again when the whole list has failed:
    /// start a new round from the best one.
    fn chosen(&mut self, station: IpAddr) {
        if self.failed.contains(&station) {
            self.failed.clear();
        }
    }
    fn clear(&mut self) {
        *self = Self::default();
    }
}
pub struct Engine {
    api: NordApi,
    store: Store,
    saved: PrivateState,
    vpn: Tunnel,
    mesh: Tunnel,
    server: Option<Server>,
    vpn_key: Option<PublicKey>,
    vpn_secret: Option<SecretKey>,
    failed_servers: FailedServers,
    meshmap: Option<Config>,
    countries: Vec<Country>,
    since: Option<u64>,
    last_mesh_refresh: Instant,
    next_mesh_refresh: Instant,
    vpn_retry: Retry,
    mesh_retry: Retry,
    vpn_started: Option<Instant>,
    vpn_failures: u32,
    network_generation: u64,
    internet_online: Option<bool>,
    next_probe: Instant,
    probe_failures: u32,
    tunnel_probe_failures: u32,
    last_network_check: Instant,
    gateway: Option<Gateway>,
    pub error: Option<String>,
    firewall: Firewall,
    traffic: TrafficCounter,
    last_firewall_check: Instant,
    firewall_problems: Problems,
    hosting_problems: Problems,
    transfers: crate::transfer::TransferHost,
    last_transfer_refresh: Instant,
    file_peers: Vec<crate::mesh::MeshDevice>,
    openvpn: Option<crate::openvpn::OpenVpn>,
    openvpn_interface: Option<String>,
    openvpn_connected: bool,
    openvpn_endpoint: Option<Endpoint>,
    vpn_quantum: bool,
    session_protocol: Option<VpnProtocol>,
    session_group: Option<crate::api::VpnGroup>,
    held_sign_in: Option<HeldSignIn>,
    next_account_renewal: Instant,
    last_live_renewal: Option<Instant>,
    mesh_health: HashMap<PublicKey, PeerHealth>,
    pinger: Option<(String, Pinger)>,
    mesh_activity: MeshActivity,
    mesh_receiving: Receiving,
    /// The library still has to learn who became silent or returned.
    mesh_map_stale: bool,
    exit_routes: crate::mesh_routing::ExitRouting,
    exit_key: Option<PublicKey>,
    exit_name: Option<String>,
    exit_retry: Retry,
    host: crate::mesh_host::MeshHost,
    current_network: Option<crate::network_trust::TrustedNetwork>,
    last_trust_check: Instant,
    manual_vpn: bool,
    last_exit_check: Instant,
    advertised_hosting: Option<bool>,
}
/// Messages about one part that failed. Once it works again, `Engine::error`
/// must not keep showing one of them.
#[derive(Default)]
struct Problems(HashSet<String>);
impl Problems {
    fn record<T>(&mut self, result: Result<T>) -> Result<T> {
        if let Err(error) = &result {
            self.0.insert(error.to_string());
        }
        result
    }
    fn solve(&mut self, shown: &mut Option<String>) {
        if shown.as_ref().is_some_and(|shown| self.0.contains(shown)) {
            *shown = None;
        }
        self.0.clear();
    }
}
impl Engine {
    pub fn new(store: Store, owner: u32) -> Result<Self> {
        crate::openvpn::recover_runtime(&store)?;
        let mut saved = store.load()?;
        if saved.trusted_networks.len() > 32 {
            bail!("Too many saved trusted networks");
        }
        for network in &saved.trusted_networks {
            crate::network_trust::validate(network)?;
        }
        if let Some(id) = &saved.mesh_exit_peer {
            uuid::Uuid::parse_str(id).context("Invalid saved Meshnet exit device")?;
        }
        saved.apply_startup_preferences();
        store.save(&saved)?;
        let mut firewall = Firewall::new(&store)?;
        let initial_error = firewall
            .apply(&Self::base_policy(&saved))
            .err()
            .map(|e| e.to_string());
        PathState::start();
        Ok(Self {
            exit_routes: crate::mesh_routing::ExitRouting::recover(&store)?,
            host: crate::mesh_host::MeshHost::recover(&store)?,
            vpn: Tunnel::new(&store, "vpn")?,
            mesh: Tunnel::new(&store, "mesh")?,
            api: NordApi::new()?,
            store,
            saved,
            server: None,
            vpn_key: None,
            vpn_secret: None,
            failed_servers: FailedServers::default(),
            meshmap: None,
            countries: vec![],
            since: None,
            last_mesh_refresh: Instant::now(),
            next_mesh_refresh: Instant::now() + Duration::from_secs(30),
            vpn_retry: Retry::new(Instant::now()),
            mesh_retry: Retry::new(Instant::now()),
            vpn_started: None,
            vpn_failures: 0,
            network_generation: PathState::read().generation,
            internet_online: None,
            next_probe: Instant::now(),
            probe_failures: 0,
            tunnel_probe_failures: 0,
            last_network_check: Instant::now(),
            gateway: None,
            firewall_problems: Problems(initial_error.iter().cloned().collect()),
            hosting_problems: Problems::default(),
            error: initial_error,
            firewall,
            traffic: TrafficCounter::default(),
            last_firewall_check: Instant::now(),
            transfers: crate::transfer::TransferHost::new(owner),
            last_transfer_refresh: Instant::now(),
            file_peers: vec![],
            openvpn: None,
            openvpn_interface: None,
            openvpn_connected: false,
            openvpn_endpoint: None,
            vpn_quantum: false,
            session_protocol: None,
            session_group: None,
            held_sign_in: None,
            next_account_renewal: Instant::now(),
            last_live_renewal: None,
            mesh_health: HashMap::new(),
            pinger: None,
            mesh_activity: MeshActivity::default(),
            mesh_receiving: Receiving::default(),
            mesh_map_stale: false,
            exit_key: None,
            exit_name: None,
            exit_retry: Retry::new(Instant::now()),
            current_network: None,
            last_trust_check: Instant::now() - Duration::from_secs(10),
            manual_vpn: false,
            last_exit_check: Instant::now(),
            advertised_hosting: None,
        })
    }
    fn now_seconds() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }
    fn paused(&self) -> bool {
        self.saved
            .paused_until
            .is_some_and(|until| until > Self::now_seconds())
    }
    fn trusted(&self) -> bool {
        self.current_network.as_ref().is_some_and(|current| {
            self.saved
                .trusted_networks
                .iter()
                .any(|n| n.id == current.id)
        })
    }
    fn suppress_auto_vpn(&self) -> bool {
        self.trusted() && !self.manual_vpn && self.vpn_interface().is_none()
    }
    fn refresh_trust(&mut self) {
        self.last_trust_check = Instant::now();
        self.current_network = crate::network_trust::current();
        if let Some(current) = self.current_network.as_mut() {
            if let Some(saved) = self
                .saved
                .trusted_networks
                .iter()
                .find(|n| n.id == current.id)
            {
                current.label = saved.label.clone();
            }
        }
    }
    fn exit_transport_ips(&self) -> Vec<IpAddr> {
        let mut ips: Vec<_> = crate::bootstrap::DNS_ADDRESSES
            .iter()
            .filter_map(|ip| ip.parse().ok())
            .chain(self.api.addresses())
            .collect();
        if let Some(map) = &self.meshmap {
            for relay in map.derp_servers.iter().flatten() {
                ips.push(IpAddr::V4(relay.ipv4));
            }
        }
        if let Some(broker)=self.mesh.transport.as_ref(){
            ips.extend(broker.addresses());
        }
        ips.sort();
        ips.dedup();
        ips
    }
    fn clear_exit_runtime(&mut self) -> Result<()> {
        // Remove split defaults before returning the encrypted interface to its
        // ordinary peer-only role. Intent keeps Auto PF armed through cleanup.
        let routes = self.exit_routes.clear(&self.store);
        // A failed connect/configure can leave library state even before a
        // successful route lease. Always detach it, including on route errors.
        let detached = if self.mesh.interface.is_some() {
            self.mesh.device.disconnect_exit_nodes()
        } else {
            Ok(())
        };
        if detached.is_err() {
            // Stop the encrypted interface if detachment cannot be confirmed.
            // Journals retain any failed network cleanup for a later retry.
            let _ = self.transfers.stop();
            let _ = self.stop_mesh_device();
            let _ = self.host.clear(&self.store);
        }
        self.exit_key = None;
        self.exit_name = None;
        routes?;
        detached.context("Meshnet stopped because the exit could not be detached")
    }
    fn stop_exit(&mut self) -> Result<()> {
        self.clear_exit_runtime()?;
        self.saved.mesh_exit_peer = None;
        self.store.save(&self.saved)?;
        self.sync_firewall()
    }
    fn start_exit(&mut self) -> Result<()> {
        let id = self
            .saved
            .mesh_exit_peer
            .as_deref()
            .context("No Meshnet exit selected")?;
        let peer = self
            .file_peers
            .iter()
            .find(|p| p.identifier == id)
            .context("The selected Meshnet device is no longer linked")?;
        if !peer.traffic_routing_supported || !peer.peer_allows_traffic_routing {
            bail!("The selected device has not granted traffic routing");
        }
        let map = self.meshmap.as_ref().context("Meshnet is not ready")?;
        let node = map
            .peers
            .iter()
            .flatten()
            .find(|p| p.base.identifier == id)
            .context("The exit device is missing from the Meshnet map")?;
        let key = node.base.public_key;
        let name = if peer.nickname.is_empty() {
            peer.hostname.clone()
        } else {
            peer.nickname.clone()
        };
        let interface = self
            .mesh
            .interface
            .as_deref()
            .context("Meshnet is not ready")?
            .to_string();
        // The library must know the exit, and its traffic must not carry that
        // of a silent device.
        let now = Instant::now();
        for health in self.mesh_health.values_mut() {
            self.mesh_map_stale |= health.silent();
            health.wake(now);
        }
        self.update_stale_map()?;
        if let Err(error) = self.mesh.device.connect_exit_node(
            Arc::new(telio_core::connection_config::MeshnetConnectionConfigBuilder::new(key))
                .with_allowed_ips(vec!["0.0.0.0/0".parse()?, "::/0".parse()?])
                .build(),
        ) {
            let _ = self.clear_exit_runtime();
            return Err(error.into());
        }
        // Track library ownership before a fallible route operation.
        self.exit_key = Some(key);
        self.exit_name = Some(name);
        let ips = self.exit_transport_ips();
        if let Err(error) = self.exit_routes.configure(
            &interface,
            &ips,
            &self.saved.network_preferences.dns_servers,
            &self.store,
        ) {
            self.clear_exit_runtime()?;
            return Err(error);
        }
        Ok(())
    }
    fn authorized_mesh_exit_key(
        config: &Config,
        peers: &[crate::mesh::MeshDevice],
        id: &str,
    ) -> Option<PublicKey> {
        peers.iter().find(|p| {
            p.identifier == id && p.traffic_routing_supported && p.peer_allows_traffic_routing
        })?;
        config
            .peers
            .iter()
            .flatten()
            .find(|p| p.base.identifier == id)
            .map(|p| p.base.public_key)
    }
    fn exit_connected(&self) -> bool {
        let transports = self.exit_transport_ips();
        let probe_low = ["9.9.9.9", "8.8.8.8", "4.2.2.2"]
            .into_iter()
            .find(|ip| !transports.contains(&ip.parse().expect("fixed IP")));
        let probe_high = ["200.1.1.1", "208.67.222.222", "180.1.1.1"]
            .into_iter()
            .find(|ip| !transports.contains(&ip.parse().expect("fixed IP")));
        self.exit_routes.interface().is_some_and(|i| {
            Network::interface_up(i)
                && probe_low.is_some_and(|ip| Network::route_uses(ip, i))
                && probe_high.is_some_and(|ip| Network::route_uses(ip, i))
                && Network::route_uses("2001:4860:4860::8888", i)
                && Network::route_uses("9000::1", i)
        }) && self.exit_key.is_some_and(|key| {
            self.mesh
                .device
                .external_nodes()
                .unwrap_or_default()
                .iter()
                .any(|n| n.public_key == key && n.state == NodeState::Connected && n.is_exit)
        })
    }
    fn base_policy(saved: &PrivateState) -> PfPolicy {
        let mode = saved.network_preferences.kill_switch;
        let paused = saved
            .paused_until
            .is_some_and(|until| until > Self::now_seconds());
        PfPolicy {
            mode,
            active: matches!(mode, KillSwitchMode::Strict)
                || (matches!(mode, KillSwitchMode::Auto)
                    && ((saved.vpn_enabled && !paused) || saved.mesh_exit_peer.is_some())),
            allow_lan: saved.network_preferences.allow_lan,
            vpn_interface: None,
            mesh_interface: None,
            transports: crate::bootstrap::DNS_ADDRESSES
                .iter()
                .filter_map(|ip| ip.parse().ok())
                .map(|address| Endpoint {
                    address,
                    port: 443,
                    protocol: TransportProtocol::Tcp,
                })
                .collect(),
        }
    }
    fn sync_firewall(&mut self) -> Result<()> {
        let result = self.update_firewall();
        self.firewall_problems.record(result)
    }
    fn update_firewall(&mut self) -> Result<()> {
        let mut policy = Self::base_policy(&self.saved);
        if self.suppress_auto_vpn()
            && self.saved.mesh_exit_peer.is_none()
            && policy.mode == KillSwitchMode::Auto
        {
            policy.active = false;
        }
        policy.vpn_interface = self.vpn_interface().map(str::to_string);
        policy.mesh_interface = self.mesh.interface.clone();
        // Revoke send readiness before an inactive policy or a new split
        // default can expose physical host routes to unrelated applications.
        let split_intent = (self.saved.vpn_enabled && !self.suppress_auto_vpn() && !self.paused())
            || self.saved.mesh_exit_peer.is_some()
            || self.gateway.is_some()
            || self.openvpn_interface.is_some()
            || self.exit_routes.interface().is_some();
        if let Some(broker) = self.mesh.transport.as_mut() {
            broker.restrict(policy.allow_lan, split_intent, policy.active);
        }
        for address in self.api.addresses() {
            policy.transports.push(Endpoint {
                address,
                port: 443,
                protocol: TransportProtocol::Tcp,
            });
        }
        if let Some(endpoint) = &self.openvpn_endpoint {
            policy.transports.push(endpoint.clone());
        } else if let Some(server) = &self.server {
            policy.transports.push(Endpoint {
                address: server.station,
                port: 51820,
                protocol: TransportProtocol::Udp,
            });
        }
        if self.saved.mesh_enabled {
            if let Some(map) = &self.meshmap {
                for server in map.derp_servers.iter().flatten() {
                    let address = IpAddr::V4(server.ipv4);
                    if server.relay_port > 0 {
                        policy.transports.push(Endpoint {
                            address,
                            port: server.relay_port,
                            protocol: TransportProtocol::Tcp,
                        });
                    }
                    for port in [server.stun_port, server.stun_plaintext_port] {
                        if port > 0 {
                            policy.transports.push(Endpoint {
                                address,
                                port,
                                protocol: TransportProtocol::Udp,
                            });
                        }
                    }
                }
            }
            if let Some(broker) = self.mesh.transport.as_ref() {
                policy.transports.extend(broker.endpoints());
            }
        }
        policy.transports.sort();
        policy.transports.dedup();
        let applied = if !policy.active {
            // Remove discovery bypasses while the previous protection still
            // blocks unrelated applications. Releasing PF first would leave
            // a short host-route bypass when switching to Off mid-VPN.
            crate::mesh_transport::release_protection(&mut OffTransition {
                firewall: &mut self.firewall,
                broker: self.mesh.transport.as_mut(),
                store: &self.store,
                policy: &policy,
            })
        } else {
            self.firewall.apply(&policy)
        };
        if let Err(error) = applied {
            if let Some(broker) = self.mesh.transport.as_mut() {
                broker.revoke();
            }
            return Err(error);
        }
        if let Some(broker) = self.mesh.transport.as_mut() {
            broker.cleanup(&self.store)?;
        }
        Ok(())
    }
    fn poll_mesh_transport(&mut self) -> Result<()> {
        if self.mesh.interface.is_none() {
            return Ok(());
        }
        let policy = self.firewall.status();
        let split = self.gateway.is_some()
            || self.openvpn_interface.is_some()
            || self.exit_routes.interface().is_some()
            || (self.saved.vpn_enabled && !self.suppress_auto_vpn() && !self.paused())
            || self.saved.mesh_exit_peer.is_some();
        let Some(broker) = self.mesh.transport.as_mut() else {
            return Ok(());
        };
        let changed = broker.stage(
            &self.store,
            self.saved.network_preferences.allow_lan,
            split,
            policy.active,
        )?;
        let publish = broker.needs_publish();
        if changed || publish {
            self.sync_firewall()?;
            if self.firewall.status().active {
                let verified = self.firewall.verify();
                self.firewall_problems.record(verified)?;
            }
            if let Some(broker) = self.mesh.transport.as_mut() {
                broker.publish();
            }
            // A stale candidate can be refused between PF verification and
            // publish. Reconcile its exception before releasing the route.
            self.sync_firewall()?;
        }
        Ok(())
    }
    /// Ping the connected devices, and apply what the answers mean for their
    /// paths. See `mesh_health`.
    fn poll_mesh_health(&mut self) -> Result<()> {
        let (Some(interface), Some(map)) = (&self.mesh.interface, &self.meshmap) else {
            self.mesh_health.clear();
            self.pinger = None;
            return Ok(());
        };
        let now = Instant::now();
        if self.pinger.as_ref().is_none_or(|(name, _)| name != interface) {
            self.pinger = match Pinger::new(interface) {
                Ok(pinger) => Some((interface.clone(), pinger)),
                Err(error) => {
                    // Without pings nothing may stay silent or use direct.
                    if let Some(broker) = self.mesh.transport.as_mut() {
                        broker.allow_direct(HashSet::new());
                    }
                    self.mesh_map_stale |= self.mesh_health.values().any(PeerHealth::silent);
                    self.mesh_health.clear();
                    self.update_stale_map()?;
                    return Err(error);
                }
            };
        }
        let Some((_, pinger)) = &mut self.pinger else { return Ok(()) };
        let busy = self.mesh_activity.busy(now, interface);
        if self.mesh_receiving.due(now) {
            if let Ok(bytes) = self.mesh.device.received_bytes() {
                self.mesh_receiving.sample(now, bytes);
            }
        }
        // Without a device's own route, its traffic would go to the exit. The
        // exit itself would become a VPN peer.
        let may_silence = self.saved.mesh_exit_peer.is_none() && self.exit_key.is_none();
        let nodes = self.mesh.device.external_nodes().unwrap_or_default();
        let answers: HashSet<Ipv4Addr> = pinger.receive().into_iter().collect();
        let peers: Vec<_> = map
            .peers
            .iter()
            .flatten()
            .map(|peer| {
                let address = peer.base.ip_addresses.iter().flatten().find_map(|ip| match ip {
                    IpAddr::V4(ip) => Some(*ip),
                    IpAddr::V6(_) => None,
                });
                (peer.base.public_key, peer.base.identifier.clone(), address)
            })
            .collect();
        self.mesh_health.retain(|key, _| peers.iter().any(|(known, ..)| known == key));
        let mut known = self.saved.mesh_answering.clone();
        known.retain(|id| peers.iter().any(|(_, identifier, _)| identifier == id));
        for (key, identifier, address) in &peers {
            let health = self
                .mesh_health
                .entry(*key)
                .or_insert_with(|| PeerHealth::new(now, known.contains(identifier)));
            let node = nodes.iter().find(|node| node.public_key == *key);
            let was_silent = health.silent();
            if !was_silent && address.is_some_and(|address| answers.contains(&address)) {
                health.answered(now);
            }
            let ping = health.poll(
                now,
                Observation {
                    connected: node.is_some_and(|node| node.state == NodeState::Connected),
                    direct: node.is_some_and(|node| {
                        self.mesh
                            .transport
                            .as_ref()
                            .is_some_and(|broker| broker.connection_type(node) == "direct")
                    }),
                    may_silence,
                    receiving: self.mesh_receiving.from(now, key),
                    allow_direct: !self.saved.mesh_relay_only,
                    busy,
                },
            );
            if let (true, Some(address)) = (ping, address) {
                pinger.send(*address);
            }
            self.mesh_map_stale |= was_silent != health.silent();
            if health.answers() {
                known.insert(identifier.clone());
            } else {
                known.remove(identifier);
            }
        }
        if let Some(broker) = self.mesh.transport.as_mut() {
            broker.allow_direct(
                self.mesh_health
                    .iter()
                    .filter(|(_, health)| health.direct_allowed())
                    .map(|(key, _)| key.0)
                    .collect(),
            );
        }
        self.update_stale_map()?;
        if known != self.saved.mesh_answering {
            self.saved.mesh_answering = known;
            self.store.save(&self.saved)?;
        }
        Ok(())
    }
    fn update_stale_map(&mut self) -> Result<()> {
        if self.mesh_map_stale {
            let effective = self.meshmap.as_ref().map(|map| self.effective_meshmap(map));
            self.mesh.device.set_config(&effective)?;
            self.mesh_map_stale = false;
        }
        Ok(())
    }
    /// Forget everything learned about the devices' paths.
    fn reset_mesh_health(&mut self) {
        self.mesh_health.clear();
        self.pinger = None;
        self.mesh_activity = MeshActivity::default();
        self.mesh_receiving = Receiving::default();
        self.mesh_map_stale = false;
    }
    fn stop_mesh_device(&mut self) -> Result<()> {
        if let Some(broker) = self.mesh.transport.as_mut() {
            broker.close();
        }
        let policy = self.sync_firewall();
        // Keep routes/journal if PF revocation failed; send gate is closed.
        // Device still stops so no stale permission can keep transmitting.
        if policy.is_err() {
            self.mesh.device.stop();
            self.mesh.interface = None;
            return policy;
        }
        self.mesh.stop(&self.store)
    }
    fn prepare_api(&mut self) -> Result<()> {
        self.api
            .set_technology(self.saved.network_preferences.vpn_protocol.technology());
        let transport_due = self.api.transport_due();
        self.api.prepare_transport()?;
        if transport_due && self.exit_routes.interface().is_some() {
            self.exit_routes
                .update_transports(&self.exit_transport_ips(), &self.store)?;
        }
        self.sync_firewall()
    }
    /// Whether own split defaults carry traffic through a tunnel that has
    /// completed its handshake. Only then may a probe use the system route.
    fn tunnel_established(&self) -> bool {
        if self.gateway.is_some() {
            if self.openvpn.is_some() {
                return self.openvpn_connected;
            }
            return self.vpn_key.is_some_and(|key| {
                self.vpn.device.external_nodes().unwrap_or_default().iter().any(|n| {
                    n.is_vpn && n.public_key == key && n.state == NodeState::Connected
                })
            });
        }
        self.exit_routes.interface().is_some()
            && self.exit_key.is_some_and(|key| {
                self.mesh.device.external_nodes().unwrap_or_default().iter().any(|n| {
                    n.is_exit && n.public_key == key && n.state == NodeState::Connected
                })
            })
    }
    fn vpn_interface(&self) -> Option<&str> {
        self.openvpn_interface
            .as_deref()
            .or(self.vpn.interface.as_deref())
    }
    /// Call Nord's Meshnet API for this Mac's device, as `signed_in` does.
    fn mesh_call<T>(&mut self, mut call: impl FnMut(&MeshApi, &str, &str) -> Result<T>) -> Result<T> {
        self.prepare_api()?;
        self.signed_in(|engine, token| {
            let id = engine
                .saved
                .mesh_id
                .as_deref()
                .context("Enable Meshnet first to register this device")?;
            call(&MeshApi::with_client(engine.api.client()), token, id)
        })
    }
    /// Make a call with the saved token. Every authenticated call except a new
    /// sign-in must go through here: Nord can end an access token early, for
    /// example after a change to the account's devices, while the session it
    /// belongs to can still be renewed.
    fn signed_in<T>(&mut self, mut call: impl FnMut(&Self, &str) -> Result<T>) -> Result<T> {
        retry_after_renewal(
            self,
            |engine| call(engine, engine.token()?),
            Self::check_session,
        )
    }
    fn check_session(&mut self, may_renew: bool) -> Session {
        if self.saved.auth_required {
            return Session::Ended;
        }
        let live = self
            .prepare_api()
            .and_then(|_| self.api.credentials(self.token()?).map(drop));
        let renew = may_renew
            && self.saved.renew_token.is_some()
            && (live.is_err() || live_renewal_due(self.last_live_renewal.map(|at| at.elapsed())));
        if renew && live.is_ok() {
            self.last_live_renewal = Some(Instant::now());
        }
        let session = judge_session(live, renew.then_some(|| self.renew_account()));
        if session == Session::Ended {
            self.require_sign_in();
        }
        session
    }
    fn own_interfaces(&self) -> Vec<&str> {
        self.vpn
            .interface
            .iter()
            .chain(self.openvpn_interface.iter())
            .chain(self.mesh.interface.iter())
            .map(String::as_str)
            .collect()
    }
    fn token(&self) -> Result<&str> {
        if self.saved.auth_required { return Err(crate::auth::AuthenticationRejected.into()); }
        self.saved
            .token
            .as_deref()
            .context("Sign in with a Nord account token first")
    }
    fn catalog(&mut self) -> Result<Vec<Country>> {
        if self.countries.is_empty() {
            self.prepare_api()?;
            self.countries = self.api.countries()?;
        }
        Ok(self.countries.clone())
    }
    pub fn status(&mut self) -> Status {
        let nodes = self.vpn.device.external_nodes().unwrap_or_default();
        let vpn_node = nodes
            .iter()
            .find(|n| n.is_vpn && Some(n.public_key) == self.vpn_key);
        let state = if self.saved.auth_required {
            "authentication_required"
        } else if self.paused() {
            "paused"
        } else if self.saved.vpn_enabled && self.internet_online == Some(false) {
            "waiting_for_network"
        } else if self.openvpn.is_some() {
            if self.openvpn_connected {
                "connected"
            } else {
                "connecting"
            }
        } else if self.suppress_auto_vpn() && self.saved.vpn_enabled {
            "trusted_network"
        } else if self.vpn.interface.is_none() {
            if self.saved.vpn_enabled {
                "reconnecting"
            } else {
                "disconnected"
            }
        } else {
            match vpn_node.map(|n| n.state) {
                Some(NodeState::Connected) if self.gateway.is_some() => "connected",
                _ => "connecting",
            }
        };
        self.observe_vpn_connection(state == "connected");
        let mapped = || self.meshmap.iter().flat_map(|map| map.peers.iter().flatten());
        let os = |key: PublicKey| {
            mapped()
                .find(|peer| peer.base.public_key == key)
                .and_then(|peer| self.file_peers.iter().find(|device| device.identifier == peer.base.identifier))
                .map(|device| device.os.clone())
                .filter(|os| !os.is_empty())
        };
        let now = Instant::now();
        let mut peers: Vec<Peer> = self
            .mesh
            .device
            .external_nodes()
            .unwrap_or_default()
            .into_iter()
            .filter(|n| !n.is_vpn)
            .map(|n| Peer {
                os: os(n.public_key),
                contact: self.mesh_health.get(&n.public_key)
                    .filter(|_| n.state == NodeState::Connected)
                    .map(|health| health.contact(now)),
                retry_in: None,
                connection_type: self.mesh.transport.as_ref()
                    .map(|broker| broker.connection_type(&n))
                    .unwrap_or("unknown").into(),
                name: n
                    .nickname
                    .or(n.hostname)
                    .unwrap_or_else(|| "Meshnet device".into()),
                addresses: n.ip_addresses,
                state: match n.state {
                    NodeState::Connected => "connected",
                    NodeState::Connecting => "connecting",
                    _ => "disconnected",
                }
                .into(),
            })
            .collect();
        // The library does not know the devices this Mac is silent towards.
        if self.mesh.interface.is_some() {
            peers.extend(mapped().filter_map(|peer| {
                let health = self.mesh_health.get(&peer.base.public_key)?;
                Some(Peer {
                    connection_type: "unknown".into(),
                    contact: Some(health.contact(now)),
                    retry_in: Some(health.retry_in(now)?),
                    os: os(peer.base.public_key),
                    name: peer.base.nickname.as_ref().filter(|name| !name.is_empty())
                        .unwrap_or(&peer.base.hostname).as_str().to_owned(),
                    addresses: peer.base.ip_addresses.clone().unwrap_or_default(),
                    state: "connecting".into(),
                })
            }));
            peers.sort_by_key(|peer| peer.name.to_lowercase());
        }
        let scope_summary = self.mesh.transport.as_ref()
            .map(|broker| broker.summary()).unwrap_or_default();
        let mesh_transport = MeshTransportSummary {
            diagnostics: self.mesh.transport.as_ref().map(|broker| broker.diagnostics()),
            ready_endpoints: scope_summary.ready,
            pending_endpoints: scope_summary.pending,
            direct_peers: peers.iter().filter(|peer| peer.connection_type == "direct").count(),
            relay_peers: peers.iter().filter(|peer| peer.connection_type == "relay").count(),
        };
        let location = self.server.as_ref().and_then(|s| s.locations.first());
        Status {
            version: crate::VERSION,
            source: "libtelio",
            logged_in: self.saved.token.is_some() && !self.saved.auth_required,
            auth_required: self.saved.auth_required,
            vpn: state.into(),
            meshnet: if self.saved.auth_required {
                "authentication_required"
            } else if self.saved.mesh_enabled && self.internet_online == Some(false) {
                "waiting_for_network"
            } else if self.mesh.interface.is_some() && self.meshmap.is_some() {
                "connected"
            } else {
                if self.saved.mesh_enabled {
                    "reconnecting"
                } else {
                    "disconnected"
                }
            }
            .into(),
            country: location.map(|l| l.country.name.clone()),
            country_code: location.map(|l| l.country.code.clone()),
            server: self.server.as_ref().map(|s| s.hostname.clone()),
            vpn_interface: self.vpn_interface().map(str::to_string),
            mesh_interface: self.mesh.interface.clone(),
            mesh_name: self.meshmap.as_ref().map(|m| m.hostname.0.clone()),
            mesh_addresses: self
                .meshmap
                .as_ref()
                .and_then(|m| m.ip_addresses.clone())
                .unwrap_or_default(),
            peers,
            mesh_transport,
            connected_since: self.since,
            error: self.error.clone().or_else(|| self.saved.auth_required.then(|| crate::auth::SIGN_IN_AGAIN.into())),
            vpn_desired: self.saved.vpn_enabled,
            meshnet_desired: self.saved.mesh_enabled,
            network: match self.internet_online {
                Some(true) => "online",
                Some(false) => "offline",
                None => "checking",
            },
            preferences: Preferences {
                auto_connect_vpn: self.saved.auto_connect_vpn,
                auto_connect_meshnet: self.saved.auto_connect_meshnet,
                auto_connect_location: self.saved.auto_connect_location.clone(),
                quick_connect_location: self.saved.quick_connect_location.clone(),
            },
            recent_countries: self.saved.recent_countries.clone(),
            city: location.and_then(|l| l.country.city.as_ref().map(|c| c.name.clone())),
            paused_until: self.saved.paused_until,
            firewall: self.firewall.status(),
            network_preferences: self.saved.network_preferences.clone(),
            mesh_direct: !self.saved.mesh_relay_only,
            statistics: self.traffic.sample(
                self.openvpn_interface
                    .as_deref()
                    .or(self.vpn.interface.as_deref()),
            ),
            post_quantum_active: self.vpn_quantum && state == "connected",
            vpn_protocol: self
                .session_protocol
                .unwrap_or(self.saved.network_preferences.vpn_protocol),
            vpn_group: self
                .session_group
                .unwrap_or(self.saved.network_preferences.vpn_group),
            mesh_routing: MeshRoutingStatus {
                exit_peer: self.saved.mesh_exit_peer.clone(),
                exit_name: self.exit_name.clone(),
                state: if self.saved.auth_required {
                    "authentication_required"
                } else if self.saved.mesh_exit_peer.is_none() {
                    "disconnected"
                } else if self.internet_online == Some(false) {
                    "waiting_for_network"
                } else if self.exit_connected() {
                    "connected"
                } else {
                    "reconnecting"
                },
                hosting: self.host.active(),
                hosting_desired: self.saved.mesh_hosting,
                hosting_supported: true,
            },
            network_policy: NetworkPolicyStatus {
                current_network: self.current_network.clone(),
                trusted_networks: self.saved.trusted_networks.clone(),
                trusted: self.trusted(),
            },
        }
    }
    fn observe_vpn_connection(&mut self, connected: bool) {
        if !connected {
            self.since = None;
            return;
        }
        if self.since.is_some() {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.since = Some(now);
        // Record the actual connected server location, including recommended
        // connections. An attempted request alone never enters the history.
        if let Some(location) = self.server.as_ref().and_then(|s| s.locations.first()) {
            self.saved.record_country(RecentCountry {
                code: location.country.code.clone(),
                name: location.country.name.clone(),
                connected_at: now,
            });
            if self.store.save(&self.saved).is_err() {
                self.error = Some("Connected, but recent countries could not be saved".into());
            }
        }
    }
    fn connect(&mut self, country: Option<&str>) -> Result<()> {
        self.api
            .set_technology(self.saved.network_preferences.vpn_protocol.technology());
        if let Some(protocol) = self.saved.network_preferences.vpn_protocol.openvpn() {
            return self.connect_openvpn(country, protocol);
        }
        Network::check_conflicts(&self.own_interfaces(), false)?;
        let (key, server) = if let (Some(key), Some(server)) = (&self.vpn_secret, &self.server) {
            (key.clone(), server.clone())
        } else {
            let catalog = self.catalog()?;
            (
                // The key is not tied to a server; moving on keeps it.
                match &self.vpn_secret {
                    Some(key) => key.clone(),
                    None => self.signed_in(|engine, token| engine.api.credentials(token))?,
                },
                if let Some(id) = self.saved.server_id {
                    self.api
                        .server_by_id_in_group(id, self.saved.network_preferences.vpn_group)?
                } else {
                    self.api.select_server_in_group(
                        country,
                        self.saved.city,
                        self.saved.server_hostname.as_deref(),
                        &catalog,
                        &self.failed_servers.failed,
                        self.saved.network_preferences.vpn_group,
                    )?
                },
            )
        };
        self.failed_servers.chosen(server.station);
        let pubkey = server
            .public_key()
            .inspect_err(|_| self.suspect_server(server.station))?;
        self.vpn.stop(&self.store)?;
        self.gateway = None;
        self.server = None;
        self.vpn_key = None;
        self.since = None;
        self.server = Some(server.clone());
        self.sync_firewall()?;
        let result = (|| {
            self.vpn.start(key.clone(),&self.store)?;
            self.vpn
                .network
                .set_dns_servers(&self.saved.network_preferences.dns_servers);
            self.vpn
                .network
                .set_post_quantum(self.saved.network_preferences.post_quantum);
            self.sync_firewall()?;
            let config = Arc::new(VpnConnectionConfigBuilder::new(
                pubkey,
                (server.station, 51820).into(),
            ))
            .with_identifier(server.hostname.clone())
            .with_allowed_ips(vec!["0.0.0.0/0".parse()?, "::/0".parse()?]);
            let config = if self.saved.network_preferences.post_quantum {
                config.force_pq()
            } else {
                config
            }
            .build();
            if self.saved.network_preferences.post_quantum {
                self.vpn.device.connect_vpn_post_quantum(config)?;
            } else {
                self.vpn.device.connect_exit_node(config)?;
            }
            if !self.saved.network_preferences.post_quantum {
                self.gateway = Some(
                    self.vpn.network.configure(
                        self.vpn
                            .interface
                            .as_deref()
                            .context("VPN interface missing")?,
                        &[],
                        Some(server.station),
                        &self.store,
                    )?,
                );
            }
            Ok(())
        })();
        if let Err(error) = result {
            let _ = self.vpn.stop(&self.store);
            return Err(error);
        }
        self.server = Some(server);
        self.vpn_key = Some(pubkey);
        self.vpn_secret = Some(key);
        self.vpn_started = Some(Instant::now());
        self.vpn_quantum = self.saved.network_preferences.post_quantum;
        self.session_protocol = Some(VpnProtocol::NordLynx);
        self.session_group = Some(self.saved.network_preferences.vpn_group);
        self.notify_mesh_path();
        self.saved.vpn_enabled = true;
        self.saved.country = country.map(str::to_uppercase);
        self.store.save(&self.saved)?;
        Ok(())
    }
    fn disconnect(&mut self) -> Result<()> {
        self.manual_vpn = false;
        self.saved.vpn_enabled = false;
        self.saved.paused_until = None;
        self.store.save(&self.saved)?;
        self.traffic.sample(
            self.openvpn_interface
                .as_deref()
                .or(self.vpn.interface.as_deref()),
        );
        self.vpn.stop(&self.store)?;
        self.vpn_quantum = false;
        self.session_protocol = None;
        self.session_group = None;
        if let Some(mut openvpn) = self.openvpn.take() {
            openvpn.stop()?;
        }
        self.openvpn_interface = None;
        self.openvpn_endpoint = None;
        self.openvpn_connected = false;
        self.traffic.sample(None);
        self.server = None;
        self.vpn_key = None;
        self.since = None;
        self.gateway = None;
        self.vpn_secret = None;
        self.failed_servers.clear();
        self.vpn_started = None;
        self.notify_mesh_path();
        self.sync_firewall()?;
        Ok(())
    }
    fn connect_openvpn(
        &mut self,
        country: Option<&str>,
        protocol: crate::openvpn::Protocol,
    ) -> Result<()> {
        Network::check_conflicts(&self.own_interfaces(), false)?;
        self.prepare_api()?;
        let catalog = self.catalog()?;
        let server = if let Some(id) = self.saved.server_id {
            self.api
                .server_by_id_in_group(id, self.saved.network_preferences.vpn_group)?
        } else {
            self.api.select_server_in_group(
                country,
                self.saved.city,
                self.saved.server_hostname.as_deref(),
                &catalog,
                &self.failed_servers.failed,
                self.saved.network_preferences.vpn_group,
            )?
        };
        self.failed_servers.chosen(server.station);
        let endpoint = crate::openvpn::Endpoint {
            address: server.station,
            hostname: server.hostname.clone(),
            protocol,
        };
        self.api.prepare_profile_transport()?;
        self.sync_firewall()?;
        let material = self
            .api
            .openvpn_material(&endpoint)
            .inspect_err(|_| self.suspect_server(server.station))?;
        let credentials = self.signed_in(|engine, token| engine.api.openvpn_credentials(token))?;
        self.openvpn_endpoint = Some(Endpoint {
            address: server.station,
            port: material.port,
            protocol: match protocol {
                crate::openvpn::Protocol::Udp => TransportProtocol::Udp,
                crate::openvpn::Protocol::Tcp => TransportProtocol::Tcp,
            },
        });
        self.server = Some(server);
        self.sync_firewall()?;
        self.openvpn = Some(crate::openvpn::OpenVpn::start(
            endpoint,
            credentials,
            material,
            &self.store,
        )?);
        self.openvpn_connected = false;
        self.since = None;
        self.session_protocol = Some(self.saved.network_preferences.vpn_protocol);
        self.session_group = Some(self.saved.network_preferences.vpn_group);
        Ok(())
    }
    fn poll_openvpn(&mut self) -> Result<()> {
        let Some(openvpn) = self.openvpn.as_mut() else {
            return Ok(());
        };
        match openvpn.poll()? {
            crate::openvpn::OpenVpnState::Connected { interface, .. } => {
                if self.openvpn_interface.as_deref() != Some(&interface) || !self.openvpn_connected
                {
                    self.openvpn_interface = Some(interface.clone());
                    self.sync_firewall()?;
                    self.vpn
                        .network
                        .set_dns_servers(&self.saved.network_preferences.dns_servers);
                    self.gateway = Some(self.vpn.network.configure_vpn_routes(
                        &interface,
                        self.server.as_ref().context("Missing VPN server")?.station,
                        &self.store,
                    )?);
                    self.openvpn_connected = true;
                    self.error = None;
                    self.notify_mesh_path();
                }
            }
            crate::openvpn::OpenVpnState::Failed => {
                self.suspend_vpn();
                self.leave_vpn_server();
                self.vpn_retry.failed(Instant::now());
                self.error = Some("OpenVPN disconnected; reconnecting".into());
            }
            _ => {
                self.openvpn_connected = false;
                self.since = None;
                if self.openvpn_interface.is_some() {
                    self.vpn.network.clear(&self.store)?;
                    self.openvpn_interface = None;
                    self.sync_firewall()?;
                    self.notify_mesh_path();
                }
            }
        }
        Ok(())
    }
    fn poll_quantum_routes(&mut self) -> Result<()> {
        if !self.vpn_quantum || self.gateway.is_some() || !self.saved.vpn_enabled {
            return Ok(());
        }
        let connected = self.vpn_key.is_some_and(|key| {
            self.vpn
                .device
                .external_nodes()
                .unwrap_or_default()
                .iter()
                .any(|node| {
                    node.is_vpn && node.public_key == key && node.state == NodeState::Connected
                })
        });
        if !connected {
            return Ok(());
        }
        // The PQ call starts an asynchronous key exchange. Until it completes,
        // libtelio intentionally has no data peer. Keep PF armed and API probes
        // on the physical route rather than routing them into an unfinished VPN
        // and mistaking that for lost internet. This matches Nord's client order.
        self.gateway = Some(
            self.vpn.network.configure(
                self.vpn
                    .interface
                    .as_deref()
                    .context("VPN interface missing")?,
                &[],
                Some(self.server.as_ref().context("Missing VPN server")?.station),
                &self.store,
            )?,
        );
        self.notify_mesh_path();
        Ok(())
    }
    fn effective_meshmap(&self, config: &Config) -> Config {
        self.runtime_meshmap(config, self.host.active())
    }
    /// Without the devices this Mac is silent towards for the moment.
    fn runtime_meshmap(&self, config: &Config, hosting: bool) -> Config {
        let mut effective = Self::meshmap_hosting(config, hosting);
        if let Some(peers) = &mut effective.peers {
            peers.retain(|peer| {
                !self.mesh_health.get(&peer.base.public_key).is_some_and(PeerHealth::silent)
            });
        }
        effective
    }
    fn meshmap_hosting(config: &Config, hosting: bool) -> Config {
        let mut effective = config.clone();
        // API grants alone never turn this Mac into a router. Hosting must be
        // explicitly configured and enforced before forwarding is admitted.
        if !hosting {
            for peer in effective.peers.iter_mut().flatten() {
                peer.allow_peer_traffic_routing = false;
                peer.allow_peer_local_network_access = false;
            }
        }
        effective
    }
    fn mask_host_grants(&self) -> Result<()> {
        if self.mesh.interface.is_some() {
            if let Some(map) = &self.meshmap {
                self.mesh
                    .device
                    .set_config(&Some(self.runtime_meshmap(map, false)))?;
            }
        }
        Ok(())
    }
    fn stop_hosting_runtime(&mut self) -> Result<()> {
        self.mask_host_grants()?;
        self.host.clear(&self.store)
    }
    fn host_policy(&self) -> Result<crate::mesh_host::HostPolicy> {
        let map = self.meshmap.as_ref().context("Meshnet is not ready")?;
        let mut peers = Vec::new();
        for peer in map
            .peers
            .iter()
            .flatten()
            .filter(|p| p.allow_peer_traffic_routing)
        {
            for address in peer.ip_addresses.iter().flatten() {
                if let IpAddr::V4(address) = address {
                    peers.push(crate::mesh_host::HostPeer {
                        address: *address,
                        allow_lan: peer.allow_peer_local_network_access,
                    });
                }
            }
        }
        Ok(crate::mesh_host::HostPolicy {
            mesh_interface: self
                .mesh
                .interface
                .clone()
                .context("Meshnet is not ready")?,
            egress_interface: Network::gateway()?.interface,
            peers,
            lan_networks: crate::mesh_host::local_networks()?,
        })
    }
    fn sync_hosting(&mut self) -> Result<()> {
        let result = self.update_hosting();
        self.hosting_problems.record(result)
    }
    fn update_hosting(&mut self) -> Result<()> {
        if !self.saved.mesh_hosting {
            return Ok(());
        }
        if self.saved.vpn_enabled
            || self.vpn_interface().is_some()
            || self.saved.mesh_exit_peer.is_some()
        {
            self.stop_hosting_runtime()?;
            bail!(
                "Disconnect the VPN and Meshnet exit before sharing this Mac's internet connection"
            );
        }
        if self.saved.network_preferences.kill_switch == KillSwitchMode::Strict {
            self.stop_hosting_runtime()?;
            bail!("Turn off Keep blocked before sharing this Mac's direct internet connection");
        }
        let policy = self.host_policy()?;
        let result = (|| {
            if self.host.matches_policy(&policy) {
                self.host.verify()?;
            } else {
                self.mask_host_grants()?;
                self.host.configure(policy, &self.store)?;
                if let Some(config) = &self.meshmap {
                    self.mesh
                        .device
                        .set_config(&Some(self.effective_meshmap(config)))?;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = self.mask_host_grants();
        }
        result
    }
    fn advertise_hosting(&mut self, enabled: bool) -> Result<()> {
        if self.advertised_hosting == Some(enabled) {
            return Ok(());
        }
        self.mesh_call(|api, token, id| api.set_routing_supported(token, id, enabled))?;
        self.advertised_hosting = Some(enabled);
        Ok(())
    }
    fn enable_mesh(&mut self) -> Result<()> {
        if self.mesh.interface.is_some() {
            return Ok(());
        }
        Network::check_conflicts(&self.own_interfaces(), true)?;
        self.token()?;
        let key = if let Some(key) = &self.saved.mesh_key {
            key.clone()
        } else {
            SecretKey::gen()
        };
        if self.saved.mesh_id.is_none() {
            // Save the generated identity before registration so retries use the same key/hardware ID.
            self.saved.mesh_key = Some(key.clone());
            self.store.save(&self.saved)?;
            let id = self.signed_in(|engine, token| {
                engine.api.register(token, &key.public(), &engine.saved.hardware_id)
            })?;
            self.saved.mesh_id = Some(id);
            self.store.save(&self.saved)?;
        }
        self.prepare_api()?;
        let config = if let Some(config) = &self.meshmap {
            config.clone()
        } else {
            self.signed_in(|engine, token| {
                engine.api.meshmap(
                    token,
                    engine
                        .saved
                        .mesh_id
                        .as_deref()
                        .context("Missing Meshnet identity")?,
                )
            })?
        };
        let addresses = config.ip_addresses.clone().unwrap_or_default();
        if addresses.is_empty() {
            bail!("Nord has not assigned this device a Meshnet address yet. Retry shortly");
        }
        let result = (|| {
            self.meshmap = Some(config.clone());
            self.sync_firewall()?;
            self.reset_mesh_health();
            self.mesh.start(key,&self.store)?;
            if let Some(broker)=self.mesh.transport.as_mut(){
                broker.update_map(&config);
                broker.allow_direct(HashSet::new());
            }
            self.sync_firewall()?;
            self.mesh
                .device
                .set_config(&Some(self.effective_meshmap(&config)))?;
            self.mesh
                .device
                .enable_magic_dns(&["103.86.96.100".parse()?, "103.86.99.100".parse()?])?;
            self.mesh.network.configure(
                self.mesh
                    .interface
                    .as_deref()
                    .context("Missing Meshnet interface")?,
                &addresses,
                None,
                &self.store,
            )?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = self.stop_mesh_device();
            return Err(error);
        }
        self.meshmap = Some(config);
        self.saved.mesh_enabled = true;
        self.store.save(&self.saved)?;
        self.last_mesh_refresh = Instant::now();
        self.sync_hosting()?;
        Ok(())
    }
    fn disable_mesh(&mut self) -> Result<()> {
        self.transfers.stop()?;
        // Remove exit defaults while Auto protection still follows exit intent.
        // Sync only after clearing all Meshnet intent below: old observed peer
        // transports must not prevent the user from stopping Meshnet.
        self.clear_exit_runtime()?;
        self.saved.mesh_exit_peer = None;
        self.stop_hosting_runtime()?;
        self.saved.mesh_hosting = false;
        self.saved.mesh_enabled = false;
        self.store.save(&self.saved)?;
        self.stop_mesh_device()?;
        self.meshmap = None;
        self.sync_firewall()?;
        Ok(())
    }
    fn execute(&mut self, request: Request) -> Result<Response> {
        match request {
            Request::Status {} | Request::Start {} => {}
            Request::ClearRecents {} => {
                // Observe the active connection before clearing, so its first
                // observation cannot immediately reinsert it in this response.
                let _ = self.status();
                self.saved.recent_countries.clear();
                self.store.save(&self.saved)?;
            }
            Request::Stop { unblock } => {
                // Preserve login, Meshnet identity and startup preferences.
                // Clear both intentions before stopping either tunnel.
                self.saved.vpn_enabled = false;
                self.saved.mesh_enabled = false;
                self.store.save(&self.saved)?;
                let vpn = self.disconnect();
                let mesh = self.disable_mesh();
                vpn?;
                mesh?;
                if unblock {
                    self.firewall.release()?;
                }
            }
            Request::Countries {} => {
                return Ok(Response {
                    ok: true,
                    status: None,
                    countries: Some(self.catalog()?),
                    error: None,
                    ..Default::default()
                })
            }
            Request::Cities { country } => {
                let catalog = self.catalog()?;
                let country = catalog
                    .iter()
                    .find(|c| c.code.eq_ignore_ascii_case(&country))
                    .context("Unknown VPN country")?;
                return Ok(Response {
                    ok: true,
                    cities: Some(country.cities.clone()),
                    ..Default::default()
                });
            }
            Request::Groups {} => {
                self.prepare_api()?;
                return Ok(Response {
                    ok: true,
                    groups: Some(self.api.available_groups()?),
                    ..Default::default()
                });
            }
            Request::Servers { country, city } => {
                let catalog = self.catalog()?;
                self.prepare_api()?;
                let servers = self.api.server_candidates_in_group(
                    country.as_deref(),
                    city,
                    &catalog,
                    self.saved.network_preferences.vpn_group,
                )?;
                return Ok(Response {
                    ok: true,
                    servers: Some(servers.iter().map(Server::summary).collect()),
                    ..Default::default()
                });
            }
            Request::MeshDevices {} => {
                return Ok(Response {
                    ok: true,
                    mesh: Some(self.mesh_call(|api, token, id| api.overview(token, id))?),
                    ..Default::default()
                });
            }
            Request::FileTransferStart {} => {
                if self.mesh.interface.is_none() || !self.saved.mesh_enabled {
                    bail!("Enable Meshnet before using file transfers");
                }
                self.refresh_meshmap()?;
                let auth = serde_json::to_vec(&self.file_context()?)?;
                self.transfers.start(&auth)?;
                self.last_transfer_refresh = Instant::now();
            }
            Request::FileTransferStop {} => {
                self.transfers.stop()?;
            }
            Request::MeshDirect { enabled } => {
                let mut updated = self.saved.clone();
                updated.mesh_relay_only = !enabled;
                self.store.save(&updated)?;
                self.saved = updated;
            }
            Request::MeshPeerUpdate { peer_id, changes } => {
                self.mesh_call(|api, token, id| api.update_peer(token, id, &peer_id, &changes))
                    .map_err(|error| GrantsUnchanged::if_refused(error, ""))?;
                self.refresh_meshmap()?;
            }
            Request::MeshNickname { nickname } => {
                self.mesh_call(|api, token, id| api.rename_self(token, id, &nickname))?;
                self.refresh_meshmap()?;
            }
            Request::MeshPeerRemove { peer_id } => {
                let mut repeated = false;
                self.mesh_call(|api, token, id| {
                    api.remove_peer(token, id, &peer_id, std::mem::replace(&mut repeated, true))
                })
                .map_err(|error| {
                    GrantsUnchanged::if_refused(error, ". You can remove the device in your Nord Account on the web, under Meshnet")
                })?;
                self.refresh_meshmap()?;
            }
            Request::Login { token } => {
                self.held_sign_in = None;
                if token.len() < 16
                    || token.len() > 512
                    || !token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                {
                    bail!("Invalid account token format");
                }
                self.prepare_api()?;
                self.finish_sign_in(SignIn::AccessToken(token))?;
            }
            Request::LoginResetMeshnet {} => {
                let updated = self
                    .held_sign_in
                    .take()
                    .context("Sign in again before setting up Meshnet")?
                    .into_new_device(&self.saved)?;
                // Stop everything that uses the old device before forgetting it.
                self.transfers.stop()?;
                self.suspend_mesh();
                self.store.save(&updated)?;
                self.saved = updated;
                self.resume_after_sign_in();
                self.sync_firewall()?;
            }
            Request::LoginCancel {} => self.held_sign_in = None,
            Request::Logout {} => {
                self.held_sign_in = None;
                self.prepare_api()?;
                self.disconnect()?;
                self.disable_mesh()?;
                if let Some(id) = self.saved.mesh_id.clone() {
                    self.signed_in(|engine, token| engine.api.unregister(token, &id))?;
                }
                let network_preferences = self.saved.network_preferences.clone();
                self.saved = PrivateState {
                    mesh_relay_only: self.saved.mesh_relay_only,
                    hardware_id: uuid::Uuid::new_v4().to_string(),
                    network_preferences,
                    ..Default::default()
                };
                self.store.save(&self.saved)?;
                self.sync_firewall()?;
            }
            Request::Connect {
                country,
                city,
                server,
                quick,
            } => {
                self.token()?;
                let country = if quick {
                    match &self.saved.quick_connect_location {
                        AutoConnectLocation::LastCountry {} => self.saved.country.clone(),
                        AutoConnectLocation::Recommended {} => None,
                        AutoConnectLocation::Country { code } => Some(code.clone()),
                    }
                } else {
                    country.map(|c| c.to_uppercase())
                };
                if let Some(hostname) = &server {
                    if hostname.len() > 100
                        || !hostname.ends_with(".nordvpn.com")
                        || !hostname
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
                    {
                        bail!("Choose a NordVPN server hostname from the server list");
                    }
                }
                if let Some(code) = &country {
                    if code.len() != 2 || !code.bytes().all(|c| c.is_ascii_alphabetic()) {
                        bail!("Country must be a two-letter ISO code");
                    }
                    // Reject a known-unavailable location before interrupting
                    // the active tunnel. With no catalog yet, keep offline
                    // connection requests queueable until the network returns.
                    if !self.countries.is_empty() && !self.countries.iter().any(|c| c.code == *code)
                    {
                        bail!("No NordVPN servers found for that country");
                    }
                }
                let mut server_id = None;
                if city.is_some() || server.is_some() {
                    let catalog = self.catalog()?;
                    self.prepare_api()?;
                    let selected = self.api.select_server_in_group(
                        country.as_deref(),
                        city,
                        server.as_deref(),
                        &catalog,
                        &[],
                        self.saved.network_preferences.vpn_group,
                    )?;
                    if server.is_some() {
                        server_id = Some(selected.id);
                    }
                }
                // Arm the new VPN intent before releasing exit defaults, so
                // Auto protection never opens a physical-internet transition.
                self.manual_vpn = true;
                self.saved.vpn_enabled = true;
                self.saved.paused_until = None;
                self.store.save(&self.saved)?;
                self.sync_firewall()?;
                self.stop_exit()?;
                self.stop_hosting_runtime()?;
                self.saved.mesh_hosting = false;
                if self.saved.country != country
                    || self.saved.city != city
                    || self.saved.server_hostname != server
                {
                    self.suspend_vpn();
                    self.forget_vpn_server();
                    self.failed_servers.clear();
                }
                self.saved.country = country.map(|c| c.to_uppercase());
                self.saved.city = city;
                self.saved.server_hostname = server;
                self.saved.server_id = server_id;
                self.store.save(&self.saved)?;
                self.vpn_retry.reset(Instant::now());
                self.next_probe = Instant::now();
            }
            Request::Disconnect {} => self.disconnect()?,
            Request::Pause { seconds } => {
                self.token()?;
                if !(60..=86400).contains(&seconds) {
                    bail!("Pause must last between one minute and 24 hours");
                }
                if !self.saved.vpn_enabled {
                    bail!("Connect the VPN before pausing it");
                }
                self.saved.paused_until = Some(Self::now_seconds() + seconds);
                self.store.save(&self.saved)?;
                self.suspend_vpn();
                self.sync_firewall()?;
            }
            Request::Resume {} => {
                self.token()?;
                self.manual_vpn = true;
                self.saved.paused_until = None;
                self.saved.vpn_enabled = true;
                self.store.save(&self.saved)?;
                self.sync_firewall()?;
                self.stop_exit()?;
                self.stop_hosting_runtime()?;
                self.saved.mesh_hosting = false;
                self.store.save(&self.saved)?;
                self.vpn_retry.reset(Instant::now());
                self.next_probe = Instant::now();
            }
            Request::NetworkPreferences {
                kill_switch,
                allow_lan,
                dns_servers,
                vpn_protocol,
                post_quantum,
                vpn_group,
            } => {
                if kill_switch == Some(KillSwitchMode::Strict) && self.saved.mesh_hosting {
                    bail!("Turn off Meshnet traffic hosting before enabling Keep blocked");
                }
                if let Some(servers) = &dns_servers {
                    NetworkPreferences::validate_dns(servers)?;
                }
                let protocol = vpn_protocol.unwrap_or(self.saved.network_preferences.vpn_protocol);
                let quantum = post_quantum.unwrap_or(self.saved.network_preferences.post_quantum);
                let group = vpn_group.unwrap_or(self.saved.network_preferences.vpn_group);
                group.validate_technology(protocol.technology())?;
                if quantum && protocol != VpnProtocol::NordLynx {
                    bail!("Post-quantum protection requires NordLynx");
                }
                let dns_changed = dns_servers
                    .as_ref()
                    .is_some_and(|s| s != &self.saved.network_preferences.dns_servers);
                let transport_changed = protocol != self.saved.network_preferences.vpn_protocol
                    || quantum != self.saved.network_preferences.post_quantum
                    || group != self.saved.network_preferences.vpn_group;
                let mut updated = self.saved.clone();
                if let Some(mode) = kill_switch {
                    updated.network_preferences.kill_switch = mode;
                }
                if let Some(allow) = allow_lan {
                    updated.network_preferences.allow_lan = allow;
                }
                if let Some(servers) = dns_servers {
                    updated.network_preferences.dns_servers = servers;
                }
                updated.network_preferences.vpn_protocol = protocol;
                updated.network_preferences.post_quantum = quantum;
                updated.network_preferences.vpn_group = group;
                if transport_changed {
                    updated.server_id = None;
                    updated.server_hostname = None;
                }
                self.store.save(&updated)?;
                self.saved = updated;
                self.api.set_technology(protocol.technology());
                self.sync_firewall()?;
                if dns_changed || transport_changed {
                    self.suspend_vpn();
                    if transport_changed {
                        self.forget_vpn_server();
                        self.failed_servers.clear();
                    }
                    if dns_changed && self.exit_routes.interface().is_some() {
                        self.clear_exit_runtime()?;
                        self.exit_retry.reset(Instant::now());
                    }
                    self.vpn_retry.reset(Instant::now());
                }
            }
            Request::Meshnet { enabled } => {
                if enabled {
                    self.token()?;
                    self.saved.mesh_enabled = true;
                    self.store.save(&self.saved)?;
                    self.mesh_retry.reset(Instant::now());
                    self.next_probe = Instant::now();
                } else {
                    self.disable_mesh()?
                }
            }
            Request::TrustNetwork { id, label, trusted } => {
                if !crate::network_trust::valid_id(&id) {
                    bail!("Invalid network identifier");
                }
                if trusted {
                    self.refresh_trust();
                    if self.current_network.as_ref().map(|n| &n.id) != Some(&id) {
                        bail!("Only the current recognized network can be trusted");
                    }
                    let label = crate::network_trust::validate_label(
                        label.as_deref().unwrap_or("Current network"),
                    )?;
                    if !self.saved.trusted_networks.iter().any(|n| n.id == id)
                        && self.saved.trusted_networks.len() >= 32
                    {
                        bail!("Remove a trusted network before adding another");
                    }
                    self.saved.trusted_networks.retain(|n| n.id != id);
                    self.saved
                        .trusted_networks
                        .push(crate::network_trust::TrustedNetwork { id, label });
                } else {
                    self.saved.trusted_networks.retain(|n| n.id != id);
                }
                self.store.save(&self.saved)?;
                self.refresh_trust();
                self.sync_firewall()?;
                self.vpn_retry.reset(Instant::now());
                self.next_probe = Instant::now();
            }
            Request::MeshRoute { peer_id } => {
                if let Some(id) = peer_id {
                    uuid::Uuid::parse_str(&id).context("Choose a linked Meshnet device")?;
                    self.token()?;
                    self.prepare_api()?;
                    self.saved.mesh_enabled = true;
                    self.store.save(&self.saved)?;
                    self.enable_mesh()?;
                    self.refresh_meshmap()?;
                    let peer = self
                        .file_peers
                        .iter()
                        .find(|p| p.identifier == id)
                        .context("The selected device is no longer linked")?;
                    if !peer.traffic_routing_supported || !peer.peer_allows_traffic_routing {
                        bail!("The selected device has not granted traffic routing");
                    }
                    self.saved.mesh_exit_peer = Some(id);
                    self.saved.vpn_enabled = false;
                    self.store.save(&self.saved)?;
                    self.sync_firewall()?;
                    self.disconnect()?;
                    self.stop_hosting_runtime()?;
                    self.saved.mesh_hosting = false;
                    self.clear_exit_runtime()?;
                    self.store.save(&self.saved)?;
                    self.start_exit()?;
                    self.exit_retry.reset(Instant::now());
                } else {
                    self.stop_exit()?;
                }
            }
            Request::MeshHost { enabled } => {
                if enabled {
                    self.token()?;
                    if self.saved.network_preferences.kill_switch == KillSwitchMode::Strict {
                        bail!("Turn off Keep blocked before sharing this Mac's direct internet connection");
                    }
                    if self.saved.vpn_enabled
                        || self.vpn_interface().is_some()
                        || self.saved.mesh_exit_peer.is_some()
                    {
                        bail!("Disconnect the VPN and Meshnet exit before sharing this Mac's internet connection");
                    }
                    if self.mesh.interface.is_none() {
                        bail!("Turn on Meshnet before sharing this Mac's internet connection");
                    }
                    self.refresh_meshmap()?;
                    self.saved.mesh_hosting = true;
                    self.store.save(&self.saved)?;
                    self.sync_hosting()?;
                    self.advertise_hosting(true)?;
                } else {
                    self.stop_hosting_runtime()?;
                    self.saved.mesh_hosting = false;
                    self.store.save(&self.saved)?;
                    if self.saved.mesh_id.is_some() {
                        self.advertise_hosting(false)?;
                    }
                }
            }
            Request::Preferences {
                auto_connect_vpn,
                auto_connect_meshnet,
                auto_connect_location,
                quick_connect_location,
            } => {
                // Validate before changing any persisted setting.
                let location = auto_connect_location
                    .map(AutoConnectLocation::validated)
                    .transpose()?;
                let quick_location = quick_connect_location
                    .map(AutoConnectLocation::validated)
                    .transpose()?;
                if let Some(AutoConnectLocation::Country { code }) = &quick_location {
                    if !self.catalog()?.iter().any(|c| c.code == *code) {
                        bail!("No NordVPN servers found for that Quick connect country");
                    }
                }
                if let Some(AutoConnectLocation::Country { code }) = &location {
                    if !self.catalog()?.iter().any(|c| c.code == *code) {
                        bail!("No NordVPN servers found for that auto-connect country");
                    }
                }
                if auto_connect_vpn == Some(true) || auto_connect_meshnet == Some(true) {
                    self.token()?;
                }
                if let Some(location) = location {
                    self.saved.auto_connect_location = location;
                }
                if let Some(location) = quick_location {
                    self.saved.quick_connect_location = location;
                }
                if let Some(value) = auto_connect_vpn {
                    self.saved.auto_connect_vpn = value;
                    // This preference must not replace an explicitly selected
                    // Meshnet internet route or turn sharing into VPN routing.
                    if value && self.saved.mesh_exit_peer.is_none() && !self.saved.mesh_hosting {
                        if !self.saved.vpn_enabled {
                            self.saved.apply_vpn_startup_location();
                        }
                        self.saved.vpn_enabled = true;
                    }
                }
                if let Some(value) = auto_connect_meshnet {
                    self.saved.auto_connect_meshnet = value;
                    if value {
                        self.saved.mesh_enabled = true;
                    }
                }
                self.store.save(&self.saved)?;
                self.sync_firewall()?;
                self.vpn_retry.reset(Instant::now());
                self.mesh_retry.reset(Instant::now());
                self.next_probe = Instant::now();
            }
        }
        Ok(Response {
            ok: true,
            status: Some(self.status()),
            countries: None,
            error: None,
            ..Default::default()
        })
    }
    pub fn handle(&mut self, request: Request) -> Response {
        // A rejected candidate token must not invalidate the current account.
        let signing_in = matches!(&request, Request::Login { .. } | Request::LoginResetMeshnet {});
        let permission_write = matches!(
            &request,
            Request::MeshPeerUpdate { .. }
                | Request::MeshPeerRemove { .. }
        );
        let is_read = matches!(
            request,
            Request::Status {}
                | Request::Countries {}
                | Request::Cities { .. }
                | Request::Servers { .. }
                | Request::Groups {}
                | Request::MeshDevices {}
        );
        let auth_was_required = self.saved.auth_required;
        let previous_error = begin_request_error(&mut self.error, is_read);
        match self.execute(request) {
            Ok(response) => response,
            Err(error) => {
                if error.is::<GrantsUnchanged>() {
                    // Confirm it with a fresh map, without dropping connections.
                    self.next_mesh_refresh = Instant::now();
                } else if permission_write {
                    // A lost HTTP reply can still mean the server applied a
                    // revocation. Never retain old grants until a fresh map.
                    self.suspend_mesh();
                    self.meshmap = None;
                    self.file_peers.clear();
                }
                let message = if signing_in && crate::auth::rejected(&error) {
                    "Nord did not accept this sign-in. Try again, or use a new access token. Your saved account has not changed.".into()
                } else { error.to_string() };
                // The app displays this text, sign-in errors included: never put
                // a URL, token or response body in an error.
                // The failure reaches the caller in this response only. The
                // status error keeps reporting persistent conditions.
                if !signing_in { self.require_sign_in_if_rejected(&error); }
                let superseded = self.saved.auth_required && !auth_was_required;
                end_failed_request_error(&mut self.error, previous_error, superseded);
                let code = error.is::<MeshDeviceMissing>().then_some(MeshDeviceMissing::CODE);
                Response { status: Some(self.status()), code, ..Response::failure(message) }
            }
        }
    }
    fn notify_mesh_path(&self) {
        if self.mesh.interface.is_some() {
            let _ = self.mesh.device.notify_wakeup();
            let _ = self.mesh.device.notify_network_change();
        }
    }
    fn finish_sign_in(&mut self, sign_in: SignIn) -> Result<()> {
        self.held_sign_in = None;
        if let Err(error) = self.validate_sign_in(sign_in.token()) {
            if let (true, Some(mesh_id)) = (error.is::<MeshDeviceMissing>(), &self.saved.mesh_id) {
                self.held_sign_in = Some(HeldSignIn {
                    sign_in,
                    mesh_id: mesh_id.clone(),
                    held: Instant::now(),
                });
            }
            return Err(error);
        }
        let mut updated = self.saved.clone();
        forget_unconfirmed_device(&mut updated, sign_in.token());
        sign_in.apply(&mut updated);
        self.store.save(&updated)?;
        self.saved = updated;
        self.resume_after_sign_in();
        Ok(())
    }
    fn validate_sign_in(&self, token: &str) -> Result<()> {
        self.api.credentials(token)?;
        if let Some(id) = &self.saved.mesh_id {
            Self::check_saved_device(&self.saved, token, self.api.meshmap(token, id))?;
        }
        Ok(())
    }
    /// A new sign-in must own the already registered machine. Never attach this
    /// Mac's private identity to another Nord account or unregister it. The
    /// saved token already proved that, so with it only a missing device counts.
    fn check_saved_device(saved: &PrivateState, token: &str, map: Result<Config>) -> Result<()> {
        let unchanged = saved.token.as_deref() == Some(token);
        match map {
            Ok(map) if !unchanged => Self::validate_login_identity(saved, &map),
            Err(error) if !unchanged || error.is::<crate::api::NotFound>() => Err(Self::mesh_check_error(error)),
            _ => Ok(()),
        }
    }
    /// Only a missing device may lead to a new one. An outage or a refusal must
    /// never offer to replace a device that still exists.
    fn mesh_check_error(error: anyhow::Error) -> anyhow::Error {
        if error.is::<crate::api::NotFound>() {
            return MeshDeviceMissing.into();
        }
        anyhow::anyhow!(
            "Nord accepted your sign-in, but Northstar could not check this Mac's Meshnet device ({}). Try again in a few minutes. Nothing has changed.",
            if crate::auth::rejected(&error) { "Nord did not accept the request".into() } else { error.to_string() }
        )
    }
    fn validate_login_identity(saved: &PrivateState, map: &Config) -> Result<()> {
        anyhow::ensure!(saved.mesh_id.as_deref() == Some(map.identifier.as_str())
            && saved.mesh_key.as_ref().is_some_and(|key| key.public() == map.public_key),
            "Nord returned a different Meshnet device for this Mac, so Northstar did not sign in. Nothing has changed.");
        Ok(())
    }
    fn resume_after_sign_in(&mut self) {
        self.suspend_vpn();
        self.suspend_mesh();
        self.forget_vpn_server();
        self.meshmap = None;
        self.file_peers.clear();
        let now = Instant::now();
        self.vpn_retry.reset(now);
        self.mesh_retry.reset(now);
        self.exit_retry.reset(now);
        self.next_mesh_refresh = now;
        self.next_probe = now;
        self.next_account_renewal = now;
    }
    // A background failure is a persistent condition: report it in status.
    fn account_error(&mut self, error: &anyhow::Error) {
        self.error = Some(error.to_string());
        self.require_sign_in_if_rejected(error);
    }
    fn require_sign_in_if_rejected(&mut self, error: &anyhow::Error) {
        if crate::auth::rejected(error) { self.require_sign_in(); }
    }
    fn require_sign_in(&mut self) {
        if self.saved.auth_required { return; }
        // Preserve connection intent, PF policy, settings and device identity.
        // Stop using cached credentials/grants and wait for an explicit sign-in.
        self.saved.auth_required = true;
        let saved = self.store.save(&self.saved);
        let _ = self.transfers.stop();
        self.suspend_vpn();
        self.suspend_mesh();
        self.forget_vpn_server();
        self.meshmap = None;
        self.file_peers.clear();
        if let Err(e) = saved { self.error = Some(e.to_string()); }
        if let Err(e) = self.sync_firewall() { self.error = Some(e.to_string()); }
    }
    fn save_auth(&mut self, sign_in: SignIn) -> Result<()> {
        let mut updated = self.saved.clone();
        sign_in.apply(&mut updated);
        self.store.save(&updated)?;
        self.saved = updated;
        Ok(())
    }
    fn renew_account(&mut self) -> Result<()> {
        self.prepare_api()?;
        let id = if let Some(id) = &self.saved.renewal_id {
            uuid::Uuid::parse_str(id).context("Invalid saved account renewal state")?
        } else {
            let id = uuid::Uuid::new_v4();
            let mut updated = self.saved.clone();
            updated.renewal_id = Some(id.to_string());
            self.store.save(&updated)?;
            self.saved = updated;
            id
        };
        let tokens = crate::oauth::renew(
            &self.api.client(),
            self.saved
                .renew_token
                .as_deref()
                .context("Account renewal is not available")?,
            id,
        )?;
        self.save_auth(SignIn::Session(tokens))
    }
    fn file_context(&self) -> Result<FileAuth> {
        let map = self.meshmap.as_ref().context("Meshnet is not ready")?;
        let peers = map
            .peers
            .iter()
            .flatten()
            .map(|peer| {
                let permissions = self
                    .file_peers
                    .iter()
                    .find(|p| p.identifier == peer.base.identifier);
                FilePeer {
                    public_key: peer.base.public_key,
                    addresses: peer.base.ip_addresses.clone().unwrap_or_default(),
                    allow_send_files: permissions.is_some_and(|p| p.allow_peer_send_files),
                    peer_allows_send_files: permissions.is_some_and(|p| p.peer_allows_send_files),
                    always_accept_files: permissions.is_some_and(|p| p.always_accept_files),
                }
            })
            .collect();
        Ok(FileAuth {
            private_key: STANDARD.encode(
                self.saved
                    .mesh_key
                    .as_ref()
                    .context("Missing Meshnet key")?
                    .as_bytes(),
            ),
            addresses: map.ip_addresses.clone().unwrap_or_default(),
            peers,
        })
    }
    fn refresh_meshmap(&mut self) -> Result<()> {
        let mut applying_snapshot = false;
        let result = (|| {
            self.prepare_api()?;
            let (config, peers) = self.signed_in(|engine, token| {
                engine.api.mesh_snapshot(
                    token,
                    engine
                        .saved
                        .mesh_id
                        .as_deref()
                        .context("Enable Meshnet first")?,
                )
            })?;
            applying_snapshot = true;
            let exit_key = self
                .saved
                .mesh_exit_peer
                .as_deref()
                .and_then(|id| Self::authorized_mesh_exit_key(&config, &peers, id));
            let exit_unavailable = self.saved.mesh_exit_peer.is_some() && exit_key.is_none();
            if (self.exit_key.is_some() || self.exit_routes.interface().is_some())
                && (exit_key.is_none() || self.exit_key != exit_key)
            {
                // libtelio classifies an exit absent from the new Mesh map as
                // a VPN peer, which bypasses ordinary incoming grants. Detach
                // before publishing a removal, revoked grant or rotated key.
                if let Err(error) = self.clear_exit_runtime() {
                    self.suspend_mesh();
                    self.file_peers = peers;
                    self.meshmap = Some(config);
                    return Err(error);
                }
                self.exit_retry.reset(Instant::now());
            }
            let addresses_changed = self.meshmap.as_ref().and_then(|m| m.ip_addresses.as_ref())
                != config.ip_addresses.as_ref();
            // Prepare transport bypasses and PF exceptions before libtelio can
            // act on newly advertised relay or direct endpoints.
            self.file_peers = peers;
            self.meshmap = Some(config.clone());
            if let Some(broker)=self.mesh.transport.as_mut(){broker.update_map(&config);}
            if self.exit_routes.interface().is_some() {
                self.exit_routes
                    .update_transports(&self.exit_transport_ips(), &self.store)?;
            }
            self.sync_firewall()?;
            if self.mesh.interface.is_some() {
                self.mesh
                    .device
                    .set_config(&Some(self.effective_meshmap(&config)))?;
                if addresses_changed {
                    self.mesh.network.configure(
                        self.mesh
                            .interface
                            .as_deref()
                            .context("Missing Meshnet interface")?,
                        config
                            .ip_addresses
                            .as_deref()
                            .context("Meshnet map has no addresses")?,
                        None,
                        &self.store,
                    )?;
                }
            }
            applying_snapshot = false;
            self.meshmap = Some(config);
            self.sync_hosting()?;
            self.advertise_hosting(self.host.active())?;
            if exit_unavailable {
                bail!("The selected Meshnet exit device is unavailable or its routing permission was revoked");
            }
            self.last_mesh_refresh = Instant::now();
            self.next_mesh_refresh = Instant::now() + Duration::from_secs(30);
            self.sync_firewall()?;
            if self.transfers.running() {
                let auth = serde_json::to_vec(&self.file_context()?)?;
                self.transfers.update(&auth)?;
                self.last_transfer_refresh = Instant::now();
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = self.transfers.stop();
            self.file_peers.clear();
            if applying_snapshot || self.saved.mesh_hosting || self.host.active() {
                self.suspend_mesh();
                self.meshmap = None;
            }
            self.next_mesh_refresh = Instant::now() + Duration::from_secs(15);
        }
        result
    }
    // Recovery never changes saved user intent or the account/device identity.
    fn suspend_vpn(&mut self) {
        if self.vpn.interface.is_none() && self.openvpn.is_none() {
            return;
        }
        self.traffic.sample(
            self.openvpn_interface
                .as_deref()
                .or(self.vpn.interface.as_deref()),
        );
        if let Err(e) = self.vpn.stop(&self.store) {
            self.error = Some(e.to_string());
        }
        self.traffic.sample(None);
        if let Some(mut openvpn) = self.openvpn.take() {
            if let Err(e) = openvpn.stop() {
                self.error = Some(e.to_string());
            }
        }
        self.openvpn_connected = false;
        self.openvpn_interface = None;
        self.openvpn_endpoint = None;
        self.vpn_key = None;
        self.vpn_quantum = false;
        self.session_protocol = None;
        self.session_group = None;
        self.vpn_started = None;
        self.since = None;
        self.gateway = None;
        self.notify_mesh_path();
    }
    /// Drop a server that failed, so that the next attempt takes the next best
    /// one in the chosen place. An exactly chosen server is found again.
    fn leave_vpn_server(&mut self) {
        if let Some(server) = self.server.take() {
            self.suspect_server(server.station);
        }
    }
    fn suspect_server(&mut self, station: IpAddr) {
        self.failed_servers.suspect(station);
        self.next_probe = Instant::now();
    }
    /// Choose the server and fetch the key again, without blaming the server.
    fn forget_vpn_server(&mut self) {
        self.server = None;
        self.vpn_secret = None;
        self.vpn_failures = 0;
    }
    fn suspend_mesh(&mut self) {
        if self.mesh.interface.is_none() {
            return;
        }
        let _ = self.transfers.stop();
        if let Err(e) = self.clear_exit_runtime() {
            self.error = Some(e.to_string());
        }
        if let Err(e) = self.stop_hosting_runtime() {
            self.error = Some(e.to_string());
        }
        if let Err(e) = self.stop_mesh_device() {
            self.error = Some(e.to_string());
        }
    }
    pub fn tick(&mut self) {
        let observed_path = PathState::read();
        // A new path is untrusted until freshly recognized. Re-arm protection
        // before any router lookup, API probe or transport recovery can block.
        let path_changed = observed_path.generation != self.network_generation;
        if path_changed && self.trusted() {
            self.current_network = None;
            if let Err(e) = self.sync_firewall() {
                self.account_error(&e);
                self.suspend_vpn();
                self.suspend_mesh();
                return;
            }
        }
        let was_trusted = self.trusted();
        if self.last_trust_check.elapsed() >= Duration::from_secs(10) || path_changed {
            self.refresh_trust();
            if path_changed || was_trusted != self.trusted() {
                if let Err(e) = self.sync_firewall() {
                    self.account_error(&e);
                    self.suspend_vpn();
                    self.suspend_mesh();
                    return;
                }
            }
        }
        if let Err(e) = self.poll_openvpn() {
            self.account_error(&e);
            self.suspend_vpn();
            self.vpn_retry.failed(Instant::now());
        }
        if self
            .saved
            .paused_until
            .is_some_and(|until| until <= Self::now_seconds())
        {
            self.saved.paused_until = None;
            if let Err(e) = self.store.save(&self.saved) {
                self.account_error(&e);
            }
            self.vpn_retry.reset(Instant::now());
            self.next_probe = Instant::now();
            if let Err(e) = self.sync_firewall() {
                self.account_error(&e);
                self.suspend_vpn();
                return;
            }
        }
        if self.last_firewall_check.elapsed() >= Duration::from_secs(5) {
            self.last_firewall_check = Instant::now();
            self.traffic.sample(
                self.openvpn_interface
                    .as_deref()
                    .or(self.vpn.interface.as_deref()),
            );
            if self.host.active() {
                let verified = self.host.verify();
                if let Err(e) = self.hosting_problems.record(verified) {
                    self.account_error(&e);
                    let _ = self.mask_host_grants();
                    self.suspend_mesh();
                    return;
                }
            }
            // Solve only here: during a request, `handle` holds the shown error.
            if self.host.active() || !self.saved.mesh_hosting {
                self.hosting_problems.solve(&mut self.error);
            }
            let checked = self.sync_firewall().and_then(|_| self.firewall.verify());
            if let Err(e) = self.firewall_problems.record(checked) {
                self.account_error(&e);
                self.suspend_vpn();
                self.suspend_mesh();
                // Block direct traffic again now, not at the next check.
                if let Err(e) = self.sync_firewall() {
                    self.account_error(&e);
                }
                return;
            }
            self.firewall_problems.solve(&mut self.error);
        }
        if self.held_sign_in.as_ref().is_some_and(HeldSignIn::expired) {
            self.held_sign_in = None;
        }
        if self.saved.token.is_none() || self.saved.auth_required {
            return;
        }
        if self.saved.renew_token.is_some()
            && self
                .saved
                .token_expires_at
                .is_some_and(|expiry| expiry <= Self::now_seconds() + 3600)
            && Instant::now() >= self.next_account_renewal
        {
            self.next_account_renewal = Instant::now() + Duration::from_secs(60);
            if let Err(error) = self.renew_account() {
                if crate::auth::rejected(&error) {
                    // The current token can still work until it expires.
                    self.next_account_renewal = Instant::now() + LIVE_RENEWAL_INTERVAL;
                    if self.check_session(false) == Session::Ended {
                        self.account_error(&error);
                    }
                } else {
                    self.account_error(&error);
                }
                if self.saved.auth_required { return; }
            }
        }
        if self.transfers.running()
            && self.last_transfer_refresh.elapsed() >= Duration::from_secs(15)
        {
            let result = self.refresh_meshmap();
            self.last_transfer_refresh = Instant::now();
            if let Err(error) = result {
                self.account_error(&error);
                if self.saved.auth_required { return; }
                let _ = self.transfers.stop();
                self.error = Some(
                    "File transfers stopped because their permissions could not be refreshed"
                        .into(),
                );
            }
        }
        let now = Instant::now();
        let path = PathState::read();
        if path.generation != self.network_generation {
            self.network_generation = path.generation;
            self.failed_servers.probed(false);
            let _ = self.vpn.device.notify_sleep();
            let _ = self.mesh.device.notify_sleep();
            self.suspend_vpn();
            self.suspend_mesh();
            let _ = self.vpn.device.notify_wakeup();
            let _ = self.mesh.device.notify_wakeup();
            self.vpn_retry.reset(now);
            self.mesh_retry.reset(now);
            self.next_probe = now;
            self.probe_failures = 0;
            self.tunnel_probe_failures = 0;
        }
        if !path.available || path.sleeping {
            self.internet_online = Some(false);
            self.failed_servers.probed(false);
            self.suspend_vpn();
            self.suspend_mesh();
            return;
        }
        if let Err(error)=self.poll_mesh_transport(){
            if let Some(broker)=self.mesh.transport.as_mut(){broker.revoke();}
            let _=self.sync_firewall();
            self.account_error(&error);
        }
        if let Err(e) = self.poll_mesh_health() {
            self.account_error(&e);
        }
        if let Err(e) = self.poll_quantum_routes() {
            self.account_error(&e);
            self.suspend_vpn();
            self.vpn_retry.failed(Instant::now());
        }
        if !self.saved.vpn_enabled && !self.saved.mesh_enabled {
            return;
        }
        // Probe the actual internet as well as the local link: Wi-Fi can remain
        // associated while its upstream is down. The probe measures only the
        // physical path; tunnel health has its own interface, route and
        // handshake checks below.
        if now >= self.next_probe {
            if self.api.transport_due() {
                if let Err(e) = self.prepare_api() {
                    self.account_error(&e);
                    self.next_probe = Instant::now() + Duration::from_secs(5);
                    return;
                }
            }
            if let Some(gateway) = &self.gateway {
                let addresses = self.api.addresses();
                if let Err(e) = self
                    .vpn
                    .network
                    .add_probe_routes(gateway, addresses, &self.store)
                {
                    self.error = Some(e.to_string());
                }
            }
            // Only an established tunnel is probed, and its failure alone never
            // means lost internet: a probe bound to the physical interface
            // decides that. Unbound probes would follow the split defaults into
            // a tunnel that may still be handshaking.
            let tunnel_ok = probe_tunnel(self.tunnel_established(), self.probe_failures)
                .then(|| self.api.reachable(None));
            if tunnel_ok == Some(true) {
                self.failed_servers.clear();
            }
            let physical_ok = tunnel_ok == Some(true) || {
                let interface = probe_interface(self.gateway.as_ref(), Network::gateway);
                self.api.reachable(interface.as_deref())
            };
            self.failed_servers.probed(physical_ok);
            let outcome = probe_outcome(tunnel_ok, physical_ok);
            let network_ok = outcome != ProbeOutcome::NetworkDown;
            self.next_probe = Instant::now()
                + Duration::from_secs(if outcome == ProbeOutcome::Online { 10 } else { 2 });
            self.probe_failures = if network_ok { 0 } else { self.probe_failures + 1 };
            let verdict = probe_verdict(self.internet_online, network_ok, self.probe_failures);
            if verdict == ProbeVerdict::Tolerated {
                return;
            }
            if verdict == ProbeVerdict::Offline {
                self.internet_online = Some(false);
                self.tunnel_probe_failures = 0;
                let vpn_was_active = self.vpn_interface().is_some();
                self.suspend_vpn();
                // Stop the broken route before refreshing account/server data.
                // A dead cached endpoint must not trap every recovery attempt.
                if vpn_was_active {
                    self.forget_vpn_server();
                }
                self.suspend_mesh();
                return;
            }
            self.internet_online = Some(true);
            if verdict == (ProbeVerdict::Online { recovering: true }) {
                self.vpn_retry.reset(Instant::now());
                self.mesh_retry.reset(Instant::now());
            }
            self.tunnel_probe_failures = if outcome == ProbeOutcome::TunnelDown {
                self.tunnel_probe_failures + 1
            } else {
                0
            };
            if self.tunnel_probe_failures >= 2 {
                // The upstream works but the established tunnel does not carry
                // traffic: replace the server (or restart the exit) without
                // declaring the network offline.
                self.tunnel_probe_failures = 0;
                if self.vpn_interface().is_some() {
                    self.suspend_vpn();
                    self.leave_vpn_server();
                    self.forget_vpn_server();
                    self.vpn_retry.reset(Instant::now());
                } else {
                    self.suspend_mesh();
                    self.mesh_retry.reset(Instant::now());
                }
            }
        }
        if self.internet_online != Some(true) {
            return;
        }
        let now = Instant::now();
        if self.last_network_check.elapsed() >= Duration::from_secs(5) {
            self.last_network_check = now;
            let awaiting_quantum = self.vpn_quantum && self.gateway.is_none();
            let vpn_bad = !awaiting_quantum
                && self.vpn_interface().is_some_and(|i| {
                    !Network::interface_up(i)
                        || !Network::route_uses("1.1.1.1", i)
                        || !Network::route_uses("200.1.1.1", i)
                });
            let gateway_changed = self
                .gateway
                .as_ref()
                .is_some_and(|old| Network::gateway().is_ok_and(|current| &current != old));
            let handshake_stalled = self.vpn_started.is_some_and(|started| {
                started.elapsed() > Duration::from_secs(if self.vpn_quantum { 60 } else { 20 })
                    && !self
                        .vpn
                        .device
                        .external_nodes()
                        .unwrap_or_default()
                        .iter()
                        .any(|n| {
                            n.is_vpn
                                && Some(n.public_key) == self.vpn_key
                                && n.state == NodeState::Connected
                        })
            });
            if vpn_bad || gateway_changed || handshake_stalled {
                self.suspend_vpn();
                // No answer to the handshake can be the server's failure. A
                // changed route or gateway is local, and the server can stay.
                if handshake_stalled && !vpn_bad && !gateway_changed {
                    self.leave_vpn_server();
                }
                self.vpn_failures += 1;
                if self.vpn_failures >= 3 {
                    self.forget_vpn_server();
                }
                self.vpn_retry.reset(now);
            }
            if self
                .mesh
                .interface
                .as_deref()
                .is_some_and(|i| !Network::interface_up(i) || !Network::route_uses("100.64.0.2", i))
            {
                self.suspend_mesh();
                self.mesh_retry.reset(now);
            }
        }
        if self.saved.vpn_enabled
            && !self.suppress_auto_vpn()
            && !self.paused()
            && self.vpn.interface.is_none()
            && self.openvpn.is_none()
            && !self.failed_servers.undecided()
            && self.vpn_retry.due(now)
        {
            let country = self.saved.country.clone();
            match self.connect(country.as_deref()) {
                Ok(()) => {
                    self.vpn_retry.reset(Instant::now());
                    self.error = None;
                }
                Err(e) => {
                    self.account_error(&e);
                    if self.saved.auth_required { return; }
                    self.vpn_retry.failed(Instant::now());
                }
            }
        }
        if self.saved.mesh_enabled
            && self.mesh.interface.is_none()
            && self.mesh_retry.due(Instant::now())
        {
            match self.enable_mesh() {
                Ok(()) => {
                    self.mesh_retry.reset(Instant::now());
                    self.error = None;
                }
                Err(e) => {
                    self.account_error(&e);
                    if self.saved.auth_required { return; }
                    self.mesh_retry.failed(Instant::now());
                }
            }
        }
        // Avoid an account API refresh through a tunnel still handshaking.
        let vpn_ready = if self.openvpn.is_some() {
            self.openvpn_connected
        } else {
            self.vpn.interface.is_none()
                || self
                    .vpn
                    .device
                    .external_nodes()
                    .unwrap_or_default()
                    .iter()
                    .any(|n| n.is_vpn && n.state == NodeState::Connected)
        };
        if self.mesh.interface.is_some() && vpn_ready && Instant::now() >= self.next_mesh_refresh {
            // Only a successful authoritative snapshot renews file grants.
            let result = self.refresh_meshmap();
            if let Err(e) = result {
                self.account_error(&e);
                if self.saved.auth_required { return; }
            }
        }
        if self.saved.mesh_exit_peer.is_some()
            && self.mesh.interface.is_some()
            && self.last_exit_check.elapsed() >= Duration::from_secs(5)
        {
            self.last_exit_check = Instant::now();
            let result = if self.exit_routes.interface().is_some() {
                self.exit_routes
                    .update_transports(&self.exit_transport_ips(), &self.store)
            } else if self.exit_retry.due(Instant::now()) {
                self.refresh_meshmap().and_then(|_| self.start_exit())
            } else {
                Ok(())
            };
            if let Err(e) = result {
                self.account_error(&e);
                self.exit_retry.failed(Instant::now());
            }
        }
        // Observe independently of GUI/CLI polling so headless connections
        // also populate recent countries once the handshake has succeeded.
        let connected = self.openvpn_connected
            || self
                .vpn
                .device
                .external_nodes()
                .unwrap_or_default()
                .iter()
                .any(|n| {
                    n.is_vpn
                        && Some(n.public_key) == self.vpn_key
                        && n.state == NodeState::Connected
                });
        self.observe_vpn_connection(connected);
    }
    pub fn shutdown(&mut self) -> Result<()> {
        self.transfers.stop()?;
        self.clear_exit_runtime()?;
        self.stop_hosting_runtime()?;
        self.vpn.network.clear(&self.store)?;
        if let Some(mut openvpn) = self.openvpn.take() {
            openvpn.stop()?;
        }
        let vpn = self.vpn.stop(&self.store);
        let mesh = self.stop_mesh_device();
        vpn?;
        mesh
    }
}

// The status error reports persistent conditions of the connection or
// service: background connection and recovery failures, cleanup failures and
// failures to save state. A failed one-shot request is reported only in its
// own response. A successful change request clears the error, because the
// user's new intent supersedes it; the background loop reports it again if
// the condition persists.
//
// Returns the error to restore if the request fails.
fn begin_request_error(error: &mut Option<String>, is_read: bool) -> Option<String> {
    if is_read { error.clone() } else { error.take() }
}
// After a failed request, keep any persistent condition raised while it ran
// (for example a firewall or cleanup failure). Otherwise restore the error
// from before the request, unless the request changed the account state that
// error described (a rejected account now requires sign-in).
fn end_failed_request_error(error: &mut Option<String>, previous: Option<String>, superseded: bool) {
    if error.is_none() && !superseded {
        *error = previous;
    }
}

#[cfg(test)]
#[path = "auth_vm_tests.rs"]
mod auth_vm_tests;

#[cfg(test)]
#[path = "mesh_permissions_vm_tests.rs"]
mod mesh_permissions_vm_tests;

/// Meaning of one reachability probe, given the previous network state and
/// the consecutive failure count including this probe.
#[derive(Debug, PartialEq, Eq)]
enum ProbeVerdict {
    Online { recovering: bool },
    /// One failure while online is tolerated; the next probe follows in 2 s.
    Tolerated,
    Offline,
}
fn probe_verdict(previous: Option<bool>, online: bool, failures: u32) -> ProbeVerdict {
    if online {
        ProbeVerdict::Online {
            recovering: previous == Some(false),
        }
    } else if previous == Some(true) && failures < 2 {
        ProbeVerdict::Tolerated
    } else {
        ProbeVerdict::Offline
    }
}
/// Outcome of one probe round. `tunnel` is the result through an established
/// tunnel when one was probed; `physical` is true when the tunnel answered or
/// the probe bound to the physical interface did.
#[derive(Debug, PartialEq, Eq)]
enum ProbeOutcome {
    Online,
    /// The upstream answers but the established tunnel does not.
    TunnelDown,
    NetworkDown,
}
fn probe_outcome(tunnel: Option<bool>, physical: bool) -> ProbeOutcome {
    match (tunnel, physical) {
        (_, false) => ProbeOutcome::NetworkDown,
        (Some(false), true) => ProbeOutcome::TunnelDown,
        _ => ProbeOutcome::Online,
    }
}
/// Probe through the tunnel only after its handshake completed, and not
/// while a network failure is pending: then the physical probe alone decides,
/// so genuine upstream loss is confirmed without an extra tunnel timeout.
fn probe_tunnel(established: bool, network_failures: u32) -> bool {
    established && network_failures == 0
}
/// Physical interface for the reachability probe. The gateway recorded when
/// own split routes were installed wins; otherwise the current physical
/// default. A failed lookup leaves the probe unbound, which follows the system
/// route: VPN split routes always have a recorded gateway, so this never
/// sends the probe into Northstar's own unfinished tunnel.
fn probe_interface(
    recorded: Option<&Gateway>,
    lookup: impl FnOnce() -> Result<Gateway>,
) -> Option<String> {
    recorded
        .map(|gateway| gateway.interface.clone())
        .or_else(|| lookup().ok().map(|gateway| gateway.interface))
        .filter(|interface| !interface.starts_with("utun"))
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
