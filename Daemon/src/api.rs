use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use std::{net::IpAddr, time::Duration};
use telio_crypto::{PublicKey, SecretKey};
use telio_model::config::Config;

const API: &str = "https://api.nordvpn.com/v1";
const SERVER_INDEX_LIMIT: usize = 32768;

#[derive(Deserialize)]
struct ServerIndexEntry {
    id: u64,
    hostname: String,
}
fn server_index_query() -> [(&'static str, String); 3] {
    [
        ("limit", SERVER_INDEX_LIMIT.to_string()),
        ("fields[servers.id]", String::new()),
        ("fields[servers.hostname]", String::new()),
    ]
}
fn validate_server_hostname(hostname: &str) -> Result<()> {
    let lowercase = hostname.to_ascii_lowercase();
    let label = lowercase.strip_suffix(".nordvpn.com").unwrap_or("");
    if label.is_empty()
        || label.len() > 63
        || !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !label.as_bytes()[0].is_ascii_alphanumeric()
        || !label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
    {
        bail!("Choose a NordVPN server hostname from the server list");
    }
    Ok(())
}
fn exact_server_id(entries: &[ServerIndexEntry], hostname: &str) -> Result<u64> {
    validate_server_hostname(hostname)?;
    if entries.len() >= SERVER_INDEX_LIMIT {
        bail!(
            "Nord's server index reached its safety limit; exact server selection is unavailable"
        );
    }
    let mut matching = entries
        .iter()
        .filter(|entry| entry.hostname.eq_ignore_ascii_case(hostname));
    let entry = matching
        .next()
        .context("The selected VPN server was not found")?;
    if entry.id == 0 || matching.next().is_some() {
        bail!("Nord returned an ambiguous or invalid exact server identity");
    }
    Ok(entry.id)
}

/// Public server categories Northstar can actually connect to. Dedicated
/// products and retired obfuscation/P2P IDs are deliberately not selectable.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VpnGroup {
    #[default]
    Standard,
    DoubleVpn,
    OnionOverVpn,
}
impl VpnGroup {
    pub const ALL: [Self; 3] = [Self::Standard, Self::DoubleVpn, Self::OnionOverVpn];
    pub fn api_id(self) -> u64 {
        match self {
            Self::Standard => 11,
            Self::DoubleVpn => 1,
            Self::OnionOverVpn => 3,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::DoubleVpn => "Double VPN",
            Self::OnionOverVpn => "Onion over VPN",
        }
    }
    pub fn validate_technology(self, technology: &str) -> Result<()> {
        if technology_id(technology).is_none() {
            bail!("Unsupported VPN protocol for server selection");
        }
        if self == Self::OnionOverVpn && technology == "wireguard_udp" {
            bail!("Onion over VPN requires OpenVPN UDP or TCP");
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct GroupAvailability {
    pub group: VpnGroup,
    pub name: &'static str,
}
fn technology_id(technology: &str) -> Option<u64> {
    match technology {
        "wireguard_udp" => Some(35),
        "openvpn_udp" => Some(3),
        "openvpn_tcp" => Some(5),
        _ => None,
    }
}

pub struct NordApi {
    client: Client,
    bootstrap: crate::bootstrap::Bootstrap,
    technology: &'static str,
    /// Reachability client and the physical interface it is bound to.
    probe: Option<(String, Client)>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Country {
    pub id: u64,
    pub name: String,
    pub code: String,
    #[serde(default)]
    pub cities: Vec<City>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct City {
    pub id: u64,
    pub name: String,
}
#[derive(Clone, Serialize)]
pub struct ServerSummary {
    pub hostname: String,
    pub country_code: String,
    pub country_name: String,
    pub city_id: Option<u64>,
    pub city_name: Option<String>,
    pub load: u32,
    pub groups: Vec<VpnGroup>,
}
#[derive(Clone, Deserialize)]
pub struct Server {
    #[serde(default)]
    pub id: u64,
    pub hostname: String,
    pub station: IpAddr,
    technologies: Vec<Technology>,
    pub locations: Vec<Location>,
    #[serde(default)]
    pub load: u32,
    #[serde(default)]
    status: String,
    #[serde(default)]
    groups: Vec<ServerGroup>,
}
#[derive(Clone, Deserialize)]
struct ServerGroup {
    id: u64,
}
#[derive(Clone, Deserialize)]
struct Technology {
    id: u64,
    #[serde(default)]
    identifier: String,
    #[serde(default)]
    pivot: TechnologyStatus,
    #[serde(default)]
    metadata: Vec<Metadata>,
}
#[derive(Clone, Default, Deserialize)]
struct TechnologyStatus {
    #[serde(default)]
    status: String,
}
#[derive(Clone, Deserialize)]
struct Metadata {
    name: String,
    value: String,
}
#[derive(Clone, Deserialize)]
pub struct Location {
    pub country: ServerCountry,
}
#[derive(Clone, Deserialize)]
pub struct ServerCountry {
    pub name: String,
    pub code: String,
    #[serde(default)]
    pub city: Option<City>,
}
#[derive(Deserialize)]
struct Credentials {
    nordlynx_private_key: String,
}
#[derive(Deserialize)]
struct Registration {
    identifier: String,
}

impl Server {
    pub fn summary(&self) -> ServerSummary {
        let country = self.locations.first().map(|l| &l.country);
        ServerSummary {
            hostname: self.hostname.clone(),
            country_code: country.map(|c| c.code.clone()).unwrap_or_default(),
            country_name: country.map(|c| c.name.clone()).unwrap_or_default(),
            city_id: country.and_then(|c| c.city.as_ref().map(|c| c.id)),
            city_name: country.and_then(|c| c.city.as_ref().map(|c| c.name.clone())),
            load: self.load,
            groups: VpnGroup::ALL
                .into_iter()
                .filter(|group| self.groups.iter().any(|g| g.id == group.api_id()))
                .collect(),
        }
    }
    fn matches_group(&self, group: VpnGroup, technology: &str) -> bool {
        self.status == "online"
            && self.groups.iter().any(|g| g.id == group.api_id())
            && self.technologies.iter().any(|t| {
                Some(t.id) == technology_id(technology)
                    && t.identifier == technology
                    && t.pivot.status == "online"
            })
    }
    fn matches_location(&self, code: Option<&str>, city: Option<u64>) -> bool {
        if code.is_none() && city.is_none() {
            return true;
        }
        self.locations.iter().any(|location| {
            code.is_none_or(|code| location.country.code.eq_ignore_ascii_case(code))
                && city
                    .is_none_or(|city| location.country.city.as_ref().is_some_and(|c| c.id == city))
        })
    }
    pub fn public_key(&self) -> Result<PublicKey> {
        self.technologies
            .iter()
            .filter(|t| t.id == 35)
            .flat_map(|t| &t.metadata)
            .find(|m| m.name == "public_key")
            .context("Server has no WireGuard public key")?
            .value
            .parse()
            .context("Invalid WireGuard public key")
    }
}
fn validate_exact_server(
    server: Server,
    hostname: &str,
    technology: &str,
    group: VpnGroup,
    code: Option<&str>,
    city: Option<u64>,
) -> Result<Server> {
    if !server.hostname.eq_ignore_ascii_case(hostname)
        || !server.matches_group(group, technology)
        || !server.matches_location(code, city)
        || !server.station.is_ipv4()
    {
        bail!("The selected VPN server is unavailable for this hostname, location, group and protocol");
    }
    Ok(server)
}

/// Nord lists the best server first. Take the best one that has not failed, or
/// start again from the top once every server in the list has.
fn choose_server(servers: Vec<Server>, avoid: &[IpAddr]) -> Result<Server> {
    let index = servers
        .iter()
        .position(|s| !avoid.contains(&s.station))
        .unwrap_or(0);
    servers
        .into_iter()
        .nth(index)
        .context("Nord returned no available VPN servers")
}

impl NordApi {
    /// Probe Nord's API. With an interface, the probe is bound to it
    /// (IP_BOUND_IF) and measures that physical path even while split
    /// defaults point into a tunnel. `None` follows the system route, so the
    /// caller uses it only for a tunnel whose handshake has completed.
    pub fn reachable(&mut self, interface: Option<&str>) -> bool {
        let client = match interface {
            None => &self.client,
            Some(name) => {
                if self.probe.as_ref().is_none_or(|(bound, _)| bound != name) {
                    match self.bootstrap.client_on(Some(name)) {
                        Ok(client) => self.probe = Some((name.to_string(), client)),
                        Err(_) => return false,
                    }
                }
                match &self.probe {
                    Some((_, client)) => client,
                    None => return false,
                }
            }
        };
        client
            .head(format!("{API}/servers/countries"))
            .timeout(Duration::from_secs(3))
            .send()
            .map(|_| true) // Any authenticated HTTPS response proves the network path.
            .unwrap_or(false)
    }
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: crate::bootstrap::client_builder().build()?,
            bootstrap: crate::bootstrap::Bootstrap::new(),
            technology: "wireguard_udp",
            probe: None,
        })
    }
    pub fn set_technology(&mut self, technology: &'static str) {
        self.technology = technology;
    }
    pub fn transport_due(&self) -> bool {
        self.bootstrap.due()
    }
    pub fn prepare_transport(&mut self) -> Result<()> {
        if self.bootstrap.due() {
            self.bootstrap.resolve()?;
            self.client = self.bootstrap.client()?;
            self.probe = None;
        }
        Ok(())
    }
    pub fn prepare_profile_transport(&mut self) -> Result<()> {
        self.prepare_transport()?;
        self.bootstrap.resolve_profiles()?;
        self.client = self.bootstrap.client()?;
        self.probe = None;
        Ok(())
    }
    pub fn addresses(&self) -> impl Iterator<Item = IpAddr> + '_ {
        self.bootstrap
            .addresses
            .iter()
            .chain(self.bootstrap.profile_addresses.iter())
            .copied()
    }
    pub fn client(&self) -> Client {
        self.client.clone()
    }
    pub fn openvpn_credentials(&self, token: &str) -> Result<crate::openvpn::Credentials> {
        #[derive(Deserialize)]
        struct Credentials {
            username: String,
            password: String,
        }
        let value: Credentials = self.json(
            self.client
                .get(format!("{API}/users/services/credentials"))
                .basic_auth("token", Some(token)),
        )?;
        Ok(crate::openvpn::Credentials {
            username: value.username,
            password: value.password,
        })
    }
    pub fn openvpn_material(
        &self,
        endpoint: &crate::openvpn::Endpoint,
    ) -> Result<crate::openvpn::Material> {
        use std::io::Read;
        let response = self
            .client
            .get(endpoint.profile_url()?)
            .send()
            .map_err(|_| anyhow::anyhow!("Cannot download Nord's OpenVPN connection material"))?;
        if !response.status().is_success() {
            bail!("Nord's OpenVPN connection material is unavailable");
        }
        let mut bytes = Vec::new();
        response
            .take(128 * 1024 + 1)
            .read_to_end(&mut bytes)
            .context("Cannot read Nord's OpenVPN connection material")?;
        if bytes.len() > 128 * 1024 {
            bail!("Nord's OpenVPN connection material exceeded its size limit");
        }
        let profile = String::from_utf8(bytes).context("Nord's OpenVPN material is not text")?;
        crate::openvpn::Material::from_profile(&profile, endpoint)
    }
    // Do not propagate URLs, response bodies, tokens, or private keys into logs/errors.
    fn json<T: serde::de::DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let request = request.build().map_err(|_| anyhow::anyhow!("Cannot prepare Nord API request"))?;
        let authenticated = request.headers().contains_key(reqwest::header::AUTHORIZATION);
        let response = self.client.execute(request)
            .map_err(|_| anyhow::anyhow!("Cannot reach Nord's API"))?;
        let status = response.status();
        if authenticated && status.as_u16() == 401 {
            return Err(crate::auth::AuthenticationRejected.into());
        }
        if !status.is_success() {
            if status.as_u16() == 401 || status.as_u16() == 403 {
                bail!("Nord rejected authentication or this operation (HTTP {}). Check your account token and subscription", status.as_u16());
            }
            if status.as_u16() == 404 {
                return Err(NotFound.into());
            }
            bail!("Nord API returned HTTP {}", status.as_u16());
        }
        use std::io::Read;
        let mut bytes = Vec::new();
        response
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow::anyhow!("Cannot read Nord's API response"))?;
        if bytes.len() > 4 * 1024 * 1024 {
            bail!("Nord API response exceeded its size limit");
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Nord API returned an unexpected response"))
    }
    pub fn credentials(&self, token: &str) -> Result<SecretKey> {
        let credentials: Credentials = self.json(
            self.client
                .get(format!("{API}/users/services/credentials"))
                .basic_auth("token", Some(token)),
        )?;
        credentials
            .nordlynx_private_key
            .parse()
            .context("Nord returned an invalid VPN key")
    }
    pub fn countries(&self) -> Result<Vec<Country>> {
        let mut result: Vec<Country> =
            self.json(self.client.get(format!("{API}/servers/countries")))?;
        result.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }
    pub fn server_by_id(&self, id: u64) -> Result<Server> {
        self.server_by_id_in_group(id, VpnGroup::Standard)
    }
    pub fn server_by_id_in_group(&self, id: u64, group: VpnGroup) -> Result<Server> {
        group.validate_technology(self.technology)?;
        let servers: Vec<Server> =
            self.json(self.client.get(format!("{API}/servers")).query(&[
                ("filters[servers.id]", id.to_string()),
                ("filters[servers_groups]", group.api_id().to_string()),
                (
                    "filters[servers_technologies][identifier]",
                    self.technology.to_string(),
                ),
            ]))?;
        let server = servers
            .into_iter()
            .find(|s| s.id == id && s.matches_group(group, self.technology))
            .context("The selected VPN server is unavailable for this group and protocol")?;
        if !server.station.is_ipv4() {
            bail!("An IPv4 VPN endpoint is required");
        }
        Ok(server)
    }
    pub fn server_candidates(
        &self,
        code: Option<&str>,
        city: Option<u64>,
        countries: &[Country],
    ) -> Result<Vec<Server>> {
        self.server_candidates_in_group(code, city, countries, VpnGroup::Standard)
    }
    pub fn server_candidates_in_group(
        &self,
        code: Option<&str>,
        city: Option<u64>,
        countries: &[Country],
        group: VpnGroup,
    ) -> Result<Vec<Server>> {
        self.group_candidates(code, city, countries, group, 100)
    }
    fn group_candidates(
        &self,
        code: Option<&str>,
        city: Option<u64>,
        countries: &[Country],
        group: VpnGroup,
        limit: u16,
    ) -> Result<Vec<Server>> {
        let query = recommendation_query(self.technology, group, code, city, countries, limit)?;
        let servers: Vec<Server> = self.json(
            self.client
                .get(format!("{API}/servers/recommendations"))
                .query(&query),
        )?;
        // Remote filters are not a security/protection guarantee. A stale or
        // ignored filter must never turn a specialty request into regular VPN.
        Ok(servers
            .into_iter()
            .filter(|s| {
                s.matches_group(group, self.technology)
                    && s.matches_location(code, city)
                    && s.station.is_ipv4()
            })
            .collect())
    }
    /// Actual currently matching recommendations for the selected protocol,
    /// not every historical category in /servers/groups. At most three GETs.
    pub fn available_groups(&self) -> Result<Vec<GroupAvailability>> {
        VpnGroup::Standard.validate_technology(self.technology)?;
        let mut groups = Vec::new();
        for group in VpnGroup::ALL {
            if group.validate_technology(self.technology).is_err() {
                continue;
            }
            if !self.group_candidates(None, None, &[], group, 1)?.is_empty() {
                groups.push(GroupAvailability {
                    group,
                    name: group.label(),
                });
            }
        }
        Ok(groups)
    }
    pub fn select_server(
        &self,
        code: Option<&str>,
        city: Option<u64>,
        hostname: Option<&str>,
        countries: &[Country],
        avoid: &[IpAddr],
    ) -> Result<Server> {
        self.select_server_in_group(code, city, hostname, countries, avoid, VpnGroup::Standard)
    }
    pub fn select_server_in_group(
        &self,
        code: Option<&str>,
        city: Option<u64>,
        hostname: Option<&str>,
        countries: &[Country],
        avoid: &[IpAddr],
        group: VpnGroup,
    ) -> Result<Server> {
        if let Some(hostname) = hostname {
            validate_server_hostname(hostname)?;
            // Retain all configured constraints, but never look for an exact
            // hostname within a changing top-100 recommendation sample. Nord's
            // hostname filters are ignored; its numeric-ID filter is supported.
            let _ = recommendation_query(self.technology, group, code, city, countries, 1)?;
            let index: Vec<ServerIndexEntry> = self.json(
                self.client
                    .get(format!("{API}/servers"))
                    .query(&server_index_query()),
            )?;
            let id = exact_server_id(&index, hostname)?;
            let server = self.server_by_id_in_group(id, group)?;
            return validate_exact_server(server, hostname, self.technology, group, code, city);
        }
        let servers = self.server_candidates_in_group(code, city, countries, group)?;
        let server = choose_server(servers, avoid)?;
        if let Some(code) = code {
            if !server
                .locations
                .iter()
                .any(|l| l.country.code.eq_ignore_ascii_case(code))
            {
                bail!("Nord's recommendation did not match the requested country");
            }
        }
        if let Some(city) = city {
            if !server
                .locations
                .iter()
                .any(|l| l.country.city.as_ref().is_some_and(|c| c.id == city))
            {
                bail!("Nord's recommendation did not match the requested city");
            }
        }
        if !server.station.is_ipv4() {
            bail!("An IPv4 VPN endpoint is required");
        }
        Ok(server)
    }
    pub fn register(&self, token: &str, key: &PublicKey, hardware_id: &str) -> Result<String> {
        let result: Registration = self.json(
            self.client
                .post(format!("{API}/meshnet/machines"))
                .basic_auth("token", Some(token))
                .json(&serde_json::json!({
                    "public_key": key.to_string(), "hardware_identifier": hardware_id,
                    "os": "macos", "os_version": format!("Northstar {}", crate::VERSION),
                    "traffic_routing_supported": false
                })),
        )?;
        Ok(result.identifier)
    }
    pub fn meshmap(&self, token: &str, id: &str) -> Result<Config> {
        self.json(
            self.client
                .get(format!("{API}/meshnet/machines/{id}/map"))
                .basic_auth("token", Some(token)),
        )
    }
    pub fn mesh_snapshot(
        &self,
        token: &str,
        id: &str,
    ) -> Result<(Config, Vec<crate::mesh::MeshDevice>)> {
        let value: serde_json::Value = self.json(
            self.client
                .get(format!("{API}/meshnet/machines/{id}/map"))
                .basic_auth("token", Some(token)),
        )?;
        let peers =
            serde_json::from_value(value.get("peers").cloned().unwrap_or(serde_json::json!([])))
                .context("Nord returned an invalid Meshnet permission map")?;
        let config =
            serde_json::from_value(value).context("Nord returned an invalid Meshnet map")?;
        Ok((config, peers))
    }
    pub fn unregister(&self, token: &str, id: &str) -> Result<()> {
        let request = self.client.delete(format!("{API}/meshnet/machines/{id}"));
        let response = crate::mesh::authorize_change(request, token)
            .send()
            .map_err(|_| anyhow::anyhow!("Cannot reach Nord's API to unregister this device"))?;
        if response.status().as_u16() == 401 {
            return Err(crate::auth::AuthenticationRejected.into());
        }
        if !response.status().is_success() && response.status().as_u16() != 404 {
            bail!(
                "Could not unregister this Meshnet device (HTTP {})",
                response.status().as_u16()
            );
        }
        Ok(())
    }
}

/// Nord has no such resource. For a Meshnet machine's map, the machine was
/// removed from the account or never belonged to it.
#[derive(Debug)]
pub struct NotFound;
impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Nord API returned HTTP 404")
    }
}
impl std::error::Error for NotFound {}

fn recommendation_query(
    technology: &str,
    group: VpnGroup,
    code: Option<&str>,
    city: Option<u64>,
    countries: &[Country],
    limit: u16,
) -> Result<Vec<(&'static str, String)>> {
    group.validate_technology(technology)?;
    let mut query = vec![
        (
            "filters[servers_technologies][identifier]",
            technology.to_string(),
        ),
        ("filters[servers_groups]", group.api_id().to_string()),
        ("limit", limit.to_string()),
    ];
    if let Some(code) = code {
        let country = countries
            .iter()
            .find(|c| c.code.eq_ignore_ascii_case(code))
            .context("No NordVPN servers found for that country")?;
        query.push(("filters[country_id]", country.id.to_string()));
    }
    if let Some(city) = city {
        query.push(("filters[country_city_id]", city.to_string()));
    }
    Ok(query)
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
