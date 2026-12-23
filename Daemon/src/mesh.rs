//! Account-level Meshnet management. Network interfaces remain owned by Engine.
//!
//! Wire formats follow NordSecurity/nordvpn-linux core/mesh.go and
//! core/mesh/json.go. Responses, identifiers, emails and keys must never be logged.

use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{io::Read, net::IpAddr, time::Duration};
use uuid::Uuid;

const API: &str = "https://api.nordvpn.com/v1/meshnet/machines";
const MAX_RESPONSE: u64 = 4 * 1024 * 1024;
const MAX_ERROR_RESPONSE: u64 = 16 * 1024;

/// Nord answered that it did not carry out a request.
#[derive(Debug)]
pub struct Refused {
    pub message: &'static str,
    /// HTTP status and, if Nord gave one, its numeric error code.
    pub status: Option<(u16, Option<u32>)>,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)?;
        match self.status {
            Some((status, Some(code))) => write!(f, " (HTTP {status}, Nord code {code})"),
            Some((status, None)) => write!(f, " (HTTP {status})"),
            None => Ok(()),
        }
    }
}
impl std::error::Error for Refused {}
/// Only the number: the message in the body is never shown or logged.
fn error_code(response: Response) -> Option<u32> {
    #[derive(Deserialize)]
    struct Body {
        errors: Code,
    }
    #[derive(Deserialize)]
    struct Code {
        code: u32,
    }
    serde_json::from_reader::<_, Body>(response.take(MAX_ERROR_RESPONSE))
        .ok()
        .map(|body| body.errors.code)
}
/// Authorize a change (any request but a read) in the form of Nord's own client,
/// which also names the app and platform in `Nord-Agent`. Northstar gives its own
/// name there. Nord refused changes in the Basic form that reads use.
pub fn authorize_change(request: RequestBuilder, token: &str) -> RequestBuilder {
    let agent = format!(r#"{{"App":"Northstar","Platform":"macOS","AppVersion":"{}"}}"#, crate::VERSION);
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Ok(agent) = HeaderValue::from_str(&agent) {
        headers.insert("nord-agent", agent);
    }
    // `headers` replaces the content type of a JSON body instead of repeating it.
    request.headers(headers).bearer_auth(format!("token:{token}"))
}

fn null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub struct MeshApi {
    client: Client,
    base: String,
}

/// Deliberately excludes public keys and physical transport endpoints.
#[derive(Clone, Serialize, Deserialize)]
pub struct MeshDevice {
    pub identifier: String,
    pub hostname: String,
    #[serde(default, deserialize_with = "null_default")]
    pub nickname: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub os_version: String,
    #[serde(default, deserialize_with = "null_default")]
    pub ip_addresses: Vec<IpAddr>,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub user_email: String,
    #[serde(default)]
    pub traffic_routing_supported: bool,
    #[serde(default)]
    pub allow_incoming_connections: bool,
    #[serde(default)]
    pub allow_outgoing_connections: bool,
    #[serde(default)]
    pub allow_peer_traffic_routing: bool,
    #[serde(default)]
    pub peer_allows_traffic_routing: bool,
    #[serde(default)]
    pub allow_peer_local_network_access: bool,
    #[serde(default)]
    pub peer_allows_local_network_access: bool,
    #[serde(default)]
    pub allow_peer_send_files: bool,
    #[serde(default)]
    pub peer_allows_send_files: bool,
    #[serde(default)]
    pub always_accept_files: bool,
}

#[derive(Serialize)]
pub struct MeshOverview {
    pub device: MeshDevice,
    pub peers: Vec<MeshDevice>,
}

#[derive(Deserialize)]
struct MachineMap {
    #[serde(flatten)]
    device: MeshDevice,
    #[serde(default)]
    peers: Vec<MeshDevice>,
    #[serde(default)]
    endpoints: Vec<String>,
}

/// Partial edits are merged into a fresh peer snapshot before sending a complete
/// PATCH; changing a name must not revoke or grant unrelated permissions.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PeerChanges {
    pub nickname: Option<String>,
    pub allow_incoming_connections: Option<bool>,
    pub allow_peer_traffic_routing: Option<bool>,
    pub allow_peer_local_network_access: Option<bool>,
    pub allow_peer_send_files: Option<bool>,
    pub always_accept_files: Option<bool>,
}

#[derive(Serialize)]
struct PeerUpdate {
    nickname: String,
    allow_incoming_connections: bool,
    allow_peer_traffic_routing: bool,
    allow_peer_local_network_access: bool,
    allow_peer_send_files: bool,
    always_accept_files: bool,
}

impl PeerChanges {
    fn merge(&self, peer: &MeshDevice) -> Result<PeerUpdate> {
        if self.nickname.is_none()
            && self.allow_incoming_connections.is_none()
            && self.allow_peer_traffic_routing.is_none()
            && self.allow_peer_local_network_access.is_none()
            && self.allow_peer_send_files.is_none()
            && self.always_accept_files.is_none()
        {
            bail!("Choose a device name or permission to change");
        }
        if let Some(nickname) = &self.nickname {
            validate_nickname(nickname)?;
        }
        Ok(PeerUpdate {
            nickname: self
                .nickname
                .clone()
                .unwrap_or_else(|| peer.nickname.clone()),
            allow_incoming_connections: self
                .allow_incoming_connections
                .unwrap_or(peer.allow_incoming_connections),
            allow_peer_traffic_routing: self
                .allow_peer_traffic_routing
                .unwrap_or(peer.allow_peer_traffic_routing),
            allow_peer_local_network_access: self
                .allow_peer_local_network_access
                .unwrap_or(peer.allow_peer_local_network_access),
            allow_peer_send_files: self
                .allow_peer_send_files
                .unwrap_or(peer.allow_peer_send_files),
            always_accept_files: self.always_accept_files.unwrap_or(peer.always_accept_files),
        })
    }
}

fn machine_id(value: &str) -> Result<String> {
    let id = Uuid::parse_str(value)
        .map_err(|_| anyhow::anyhow!("Invalid Meshnet device identifier"))?;
    if id.is_nil() {
        bail!("Invalid Meshnet device identifier");
    }
    Ok(id.hyphenated().to_string())
}

fn validate_nickname(value: &str) -> Result<()> {
    // Nord's nickname is a DNS label, not an arbitrary display name. Empty
    // restores the default generated hostname. Further reserved-name checks
    // belong to Nord's authoritative API.
    if value.len() > 25
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || value.starts_with('-')
        || value.ends_with('-')
        || value.contains("--")
    {
        bail!("Device names can contain up to 25 letters, numbers or single hyphens, with a letter or number at each end");
    }
    Ok(())
}

fn sort_peers(peers: &mut [MeshDevice]) {
    peers.sort_by(|a, b| {
        b.is_local
            .cmp(&a.is_local)
            .then_with(|| {
                let name = |p: &MeshDevice| {
                    if p.nickname.is_empty() {
                        &p.hostname
                    } else {
                        &p.nickname
                    }
                    .to_lowercase()
                };
                name(a).cmp(&name(b))
            })
            .then_with(|| a.identifier.cmp(&b.identifier))
    });
}

impl MeshApi {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(12))
                .connect_timeout(Duration::from_secs(6))
                .pool_max_idle_per_host(0)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(format!("Northstar/{} (independent macOS client)", crate::VERSION))
                .build()
                .map_err(|_| anyhow::anyhow!("Cannot initialize Meshnet account requests"))?,
            base: API.into(),
        })
    }

    /// Reuse NordApi's refreshed DNS-pinned HTTPS transport under PF lockdown.
    pub fn with_client(client: Client) -> Self {
        Self {
            client,
            base: API.into(),
        }
    }

    fn response(&self, request: RequestBuilder) -> Result<Response> {
        // Never propagate reqwest errors: URLs may contain device IDs and
        // transport error strings may include private request information.
        let response = request
            .send()
            .map_err(|_| anyhow::anyhow!("Cannot reach Nord's Meshnet API"))?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(response);
        }
        let refused = |message| Refused { message, status: Some((status, error_code(response))) };
        match status {
            401 => Err(anyhow::Error::new(crate::auth::AuthenticationRejected)
                .context(refused("Nord did not accept this request"))),
            403 => Err(refused("Nord did not allow this Meshnet operation").into()),
            404 => bail!(
                "The Meshnet device is no longer available. Refresh and try again"
            ),
            409 => Err(refused(
                "This Meshnet change conflicts with an existing device or name",
            )
            .into()),
            429 => Err(refused("Nord is limiting Meshnet requests. Wait before trying again").into()),
            status => bail!("Nord's Meshnet API returned HTTP {status}"),
        }
    }

    fn json<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let response = self.response(request)?;
        let mut bytes = Vec::new();
        response
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow::anyhow!("Cannot read Nord's Meshnet response"))?;
        if bytes.len() as u64 > MAX_RESPONSE {
            bail!("Nord's Meshnet response exceeded the size limit");
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Nord's Meshnet API returned an unexpected response"))
    }

    fn machine_path(&self, machine: &str) -> Result<String> {
        Ok(format!("{}/{}", self.base, machine_id(machine)?))
    }

    fn map(&self, token: &str, machine: &str) -> Result<MachineMap> {
        self.json(
            self.client
                .get(format!("{}/map", self.machine_path(machine)?))
                .basic_auth("token", Some(token)),
        )
    }

    pub fn overview(&self, token: &str, machine: &str) -> Result<MeshOverview> {
        let mut map = self.map(token, machine)?;
        map.device.is_local = true;
        sort_peers(&mut map.peers);
        Ok(MeshOverview {
            device: map.device,
            peers: map.peers,
        })
    }

    /// The peers come from the map, as in Nord's own client. Every change starts
    /// with this read, so a refusal here would look like a refused change.
    pub fn peers(&self, token: &str, machine: &str) -> Result<Vec<MeshDevice>> {
        Ok(self.overview(token, machine)?.peers)
    }

    fn peer(&self, token: &str, machine: &str, peer: &str) -> Result<MeshDevice> {
        self.find_peer(token, machine, peer)?
            .context("The Meshnet device is no longer available. Refresh and try again")
    }

    fn find_peer(&self, token: &str, machine: &str, peer: &str) -> Result<Option<MeshDevice>> {
        let peer = machine_id(peer)?;
        let machine = machine_id(machine)?;
        if peer == machine {
            bail!("Use this device's name setting to edit Northstar itself");
        }
        Ok(self
            .peers(token, &machine)?
            .into_iter()
            .find(|p| p.identifier.eq_ignore_ascii_case(&peer)))
    }

    pub fn update_peer(
        &self,
        token: &str,
        machine: &str,
        peer: &str,
        changes: &PeerChanges,
    ) -> Result<()> {
        let current = self.peer(token, machine, peer)?;
        let update = changes.merge(&current)?;
        let request = self.client.patch(format!(
            "{}/peers/{}",
            self.machine_path(machine)?,
            machine_id(peer)?
        ));
        self.response(authorize_change(request, token).json(&update))?;
        Ok(())
    }

    pub fn rename_self(&self, token: &str, machine: &str, nickname: &str) -> Result<()> {
        validate_nickname(nickname)?;
        let map = self.map(token, machine)?;
        // The machine PATCH schema includes endpoints/support; preserve both
        // rather than accidentally clearing reachability or advertising routing.
        self.response(
            authorize_change(self.client.patch(self.machine_path(machine)?), token)
                .json(&serde_json::json!({
                    "nickname": nickname,
                    "endpoints": map.endpoints,
                    "traffic_routing_supported": map.device.traffic_routing_supported,
                })),
        )?;
        Ok(())
    }

    /// Advertise only a locally configured and verified hosting datapath. Never
    /// change peer grants as a side effect of enabling the local host.
    pub fn set_routing_supported(&self, token: &str, machine: &str, supported: bool) -> Result<()> {
        let map = self.map(token, machine)?;
        if map.device.traffic_routing_supported == supported {
            return Ok(());
        }
        self.response(authorize_change(self.client.patch(self.machine_path(machine)?), token)
            .json(&serde_json::json!({"nickname":map.device.nickname,"endpoints":map.endpoints,"traffic_routing_supported":supported})))?;
        Ok(())
    }

    /// Removing one's own other device unregisters it account-wide. A device of
    /// another account is refused. Caller must obtain an explicit choice.
    /// This method can never unregister this Northstar device.
    /// With `repeated`, an earlier refused attempt may still have removed the
    /// device, so a missing one is a success.
    pub fn remove_peer(&self, token: &str, machine: &str, peer: &str, repeated: bool) -> Result<()> {
        let current = match self.find_peer(token, machine, peer)? {
            Some(device) => device,
            None if repeated => return Ok(()),
            None => bail!("The Meshnet device is no longer available. Refresh and try again"),
        };
        if !current.is_local {
            // Nothing was sent, so the running Meshnet connections stay valid.
            return Err(Refused {
                message: "This device belongs to another Nord account, and Northstar can only remove your own devices",
                status: None,
            }
            .into());
        }
        self.response(authorize_change(self.client.delete(self.machine_path(peer)?), token))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "mesh_tests.rs"]
mod tests;
