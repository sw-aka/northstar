//! Account-level Meshnet management. Network interfaces remain owned by Engine.
//!
//! Wire formats follow NordSecurity/nordvpn-linux core/mesh.go and
//! core/mesh/json.go. Responses, identifiers, emails and keys must never be logged.

use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client, RequestBuilder, Response};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{io::Read, net::IpAddr, time::Duration};
use uuid::Uuid;

const API: &str = "https://api.nordvpn.com/v1/meshnet/machines";
const MAX_RESPONSE: u64 = 4 * 1024 * 1024;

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

/// These are grants to the invited device, never requests to change its grants
/// to us. Default is no access; the caller must deliberately choose each grant.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InvitationPermissions {
    pub allow_incoming_connections: bool,
    pub allow_peer_traffic_routing: bool,
    pub allow_peer_local_network_access: bool,
    pub allow_peer_send_files: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct MeshInvitation {
    /// A one-invitation identifier, not the user's Nord access token.
    #[serde(alias = "token")]
    pub identifier: String,
    pub email: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub allow_incoming_connections: bool,
    #[serde(default)]
    pub allow_peer_traffic_routing: bool,
    #[serde(default)]
    pub allow_peer_local_network_access: bool,
    // Older API responses omit the fileshare grant. Preserve unknown instead of
    // presenting a missing field as an authoritative denial.
    #[serde(default)]
    pub allow_peer_send_files: Option<bool>,
}

#[derive(Serialize)]
pub struct MeshInvitations {
    pub sent: Vec<MeshInvitation>,
    pub received: Vec<MeshInvitation>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InvitationAction {
    Accept,
    Reject,
    Revoke,
}

fn machine_id(value: &str) -> Result<String> {
    let id = Uuid::parse_str(value)
        .map_err(|_| anyhow::anyhow!("Invalid Meshnet device or invitation identifier"))?;
    if id.is_nil() {
        bail!("Invalid Meshnet device or invitation identifier");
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

fn validate_email(value: &str) -> Result<()> {
    let parts: Vec<_> = value.split('@').collect();
    if value.len() > 254
        || !value.is_ascii()
        || value
            .bytes()
            .any(|c| c.is_ascii_whitespace() || c.is_ascii_control())
        || parts.len() != 2
        || parts[0].is_empty()
        || parts[1].is_empty()
    {
        bail!("Enter a valid email address for the Meshnet invitation");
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
                .user_agent(concat!(
                    "Northstar/",
                    env!("CARGO_PKG_VERSION"),
                    " (independent macOS client)"
                ))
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
        // Never propagate reqwest errors: URLs may contain invitation IDs and
        // transport error strings may include private request information.
        let response = request
            .send()
            .map_err(|_| anyhow::anyhow!("Cannot reach Nord's Meshnet API"))?;
        match response.status().as_u16() {
            200..=299 => Ok(response),
            401 => Err(crate::auth::AuthenticationRejected.into()),
            403 => bail!("Nord did not allow this Meshnet operation"),
            404 => bail!(
                "The Meshnet device or invitation is no longer available. Refresh and try again"
            ),
            409 => {
                bail!("This Meshnet change conflicts with an existing device, name or invitation")
            }
            429 => bail!("Nord is limiting Meshnet requests. Wait before trying again"),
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

    pub fn peers(&self, token: &str, machine: &str) -> Result<Vec<MeshDevice>> {
        let mut peers: Vec<MeshDevice> = self.json(
            self.client
                .get(format!("{}/peers", self.machine_path(machine)?))
                .basic_auth("token", Some(token)),
        )?;
        sort_peers(&mut peers);
        Ok(peers)
    }

    fn peer(&self, token: &str, machine: &str, peer: &str) -> Result<MeshDevice> {
        let peer = machine_id(peer)?;
        let machine = machine_id(machine)?;
        if peer == machine {
            bail!("Use this device's name setting to edit Northstar itself");
        }
        self.peers(token, &machine)?
            .into_iter()
            .find(|p| p.identifier.eq_ignore_ascii_case(&peer))
            .context("The Meshnet device is no longer available. Refresh and try again")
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
        self.response(
            self.client
                .patch(format!(
                    "{}/peers/{}",
                    self.machine_path(machine)?,
                    machine_id(peer)?
                ))
                .basic_auth("token", Some(token))
                .json(&update),
        )?;
        Ok(())
    }

    pub fn rename_self(&self, token: &str, machine: &str, nickname: &str) -> Result<()> {
        validate_nickname(nickname)?;
        let map = self.map(token, machine)?;
        // The machine PATCH schema includes endpoints/support; preserve both
        // rather than accidentally clearing reachability or advertising routing.
        self.response(
            self.client
                .patch(self.machine_path(machine)?)
                .basic_auth("token", Some(token))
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
        self.response(self.client.patch(self.machine_path(machine)?).basic_auth("token",Some(token))
            .json(&serde_json::json!({"nickname":map.device.nickname,"endpoints":map.endpoints,"traffic_routing_supported":supported})))?;
        Ok(())
    }

    /// Removing one's own other device unregisters it account-wide. Removing an
    /// external device only unpairs it. Caller must obtain an explicit choice.
    /// This method can never unregister this Northstar device.
    pub fn remove_peer(&self, token: &str, machine: &str, peer: &str) -> Result<()> {
        let current = self.peer(token, machine, peer)?;
        let path = if current.is_local {
            self.machine_path(peer)?
        } else {
            format!(
                "{}/peers/{}",
                self.machine_path(machine)?,
                machine_id(peer)?
            )
        };
        self.response(self.client.delete(path).basic_auth("token", Some(token)))?;
        Ok(())
    }

    pub fn invitations(&self, token: &str, machine: &str) -> Result<MeshInvitations> {
        let path = self.machine_path(machine)?;
        let sent = self.json(
            self.client
                .get(format!("{path}/invitations/sent"))
                .basic_auth("token", Some(token)),
        )?;
        let received = self.json(
            self.client
                .get(format!("{path}/invitations/received"))
                .basic_auth("token", Some(token)),
        )?;
        Ok(MeshInvitations { sent, received })
    }

    pub fn invite(
        &self,
        token: &str,
        machine: &str,
        email: &str,
        permissions: &InvitationPermissions,
    ) -> Result<()> {
        validate_email(email)?;
        let mut body =
            serde_json::to_value(permissions).context("Cannot prepare Meshnet invitation")?;
        body.as_object_mut()
            .context("Cannot prepare Meshnet invitation")?
            .insert("email".into(), email.into());
        self.response(
            self.client
                .post(format!("{}/invitations", self.machine_path(machine)?))
                .basic_auth("token", Some(token))
                .json(&body),
        )?;
        Ok(())
    }

    pub fn respond_invitation(
        &self,
        token: &str,
        machine: &str,
        invitation: &str,
        action: InvitationAction,
        permissions: Option<&InvitationPermissions>,
    ) -> Result<()> {
        let path = format!(
            "{}/invitations/{}",
            self.machine_path(machine)?,
            machine_id(invitation)?
        );
        let request = match action {
            InvitationAction::Accept => {
                let permissions = permissions
                    .context("Choose permissions before accepting the Meshnet invitation")?;
                self.client.post(format!("{path}/accept")).json(permissions)
            }
            InvitationAction::Reject => {
                if permissions.is_some() {
                    bail!("Rejecting an invitation does not accept permissions");
                }
                self.client.post(format!("{path}/reject"))
            }
            InvitationAction::Revoke => {
                if permissions.is_some() {
                    bail!("Revoking an invitation does not accept permissions");
                }
                self.client.delete(path)
            }
        };
        self.response(request.basic_auth("token", Some(token)))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "mesh_tests.rs"]
mod tests;
