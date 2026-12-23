use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutoConnectLocation {
    LastCountry {},
    Recommended {},
    Country { code: String },
}
impl Default for AutoConnectLocation {
    fn default() -> Self {
        Self::LastCountry {}
    }
}
impl AutoConnectLocation {
    pub fn validated(self) -> Result<Self> {
        if let Self::Country { code } = self {
            if code.len() != 2 || !code.bytes().all(|c| c.is_ascii_alphabetic()) {
                bail!("Auto-connect country must be a two-letter ISO code");
            }
            Ok(Self::Country {
                code: code.to_uppercase(),
            })
        } else {
            Ok(self)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentCountry {
    pub code: String,
    pub name: String,
    pub connected_at: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivateState {
    pub token: Option<String>,
    pub auth_required: bool,
    pub renew_token: Option<String>,
    pub token_expires_at: Option<u64>,
    pub renewal_id: Option<String>,
    pub mesh_key: Option<telio_crypto::SecretKey>,
    pub mesh_id: Option<String>,
    pub hardware_id: String,
    pub mesh_enabled: bool,
    pub vpn_enabled: bool,
    pub country: Option<String>,
    pub auto_connect_vpn: bool,
    pub auto_connect_meshnet: bool,
    pub auto_connect_location: AutoConnectLocation,
    pub recent_countries: Vec<RecentCountry>,
    pub quick_connect_location: AutoConnectLocation,
    pub city: Option<u64>,
    pub server_hostname: Option<String>,
    pub server_id: Option<u64>,
    pub paused_until: Option<u64>,
    pub network_preferences: NetworkPreferences,
    pub trusted_networks: Vec<crate::network_trust::TrustedNetwork>,
    pub mesh_exit_peer: Option<String>,
    pub mesh_hosting: bool,
    /// Never let a Meshnet device use a direct path.
    pub mesh_relay_only: bool,
    /// Identifiers of devices that have answered a ping.
    pub mesh_answering: std::collections::BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkPreferences {
    pub kill_switch: crate::firewall::KillSwitchMode,
    pub allow_lan: bool,
    pub dns_servers: Vec<std::net::IpAddr>,
    pub vpn_protocol: VpnProtocol,
    pub post_quantum: bool,
    pub vpn_group: crate::api::VpnGroup,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpnProtocol {
    #[default]
    #[serde(rename = "nordlynx")]
    NordLynx,
    OpenvpnUdp,
    OpenvpnTcp,
}
impl VpnProtocol {
    pub fn technology(self) -> &'static str {
        match self {
            Self::NordLynx => "wireguard_udp",
            Self::OpenvpnUdp => "openvpn_udp",
            Self::OpenvpnTcp => "openvpn_tcp",
        }
    }
    pub fn openvpn(self) -> Option<crate::openvpn::Protocol> {
        match self {
            Self::NordLynx => None,
            Self::OpenvpnUdp => Some(crate::openvpn::Protocol::Udp),
            Self::OpenvpnTcp => Some(crate::openvpn::Protocol::Tcp),
        }
    }
}
impl Default for NetworkPreferences {
    fn default() -> Self {
        Self {
            kill_switch: crate::firewall::KillSwitchMode::Off,
            allow_lan: true,
            dns_servers: vec![],
            vpn_protocol: VpnProtocol::NordLynx,
            post_quantum: false,
            vpn_group: crate::api::VpnGroup::default(),
        }
    }
}
impl NetworkPreferences {
    pub fn validate_dns(servers: &[std::net::IpAddr]) -> Result<()> {
        if servers.len() > 3 {
            bail!("Use at most three DNS servers");
        }
        for ip in servers {
            if ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_multicast()
                || matches!(ip, std::net::IpAddr::V4(ip) if ip.is_broadcast())
            {
                bail!("DNS servers must be unicast IP addresses");
            }
        }
        Ok(())
    }
}
impl PrivateState {
    pub fn apply_startup_preferences(&mut self) {
        if self.auto_connect_vpn && self.mesh_exit_peer.is_none() && !self.mesh_hosting {
            self.apply_vpn_startup_location();
        }
        self.vpn_enabled = self.mesh_exit_peer.is_none()
            && !self.mesh_hosting
            && (self.vpn_enabled || self.auto_connect_vpn);
        self.mesh_enabled |= self.mesh_exit_peer.is_some() || self.mesh_hosting;
        self.mesh_enabled |= self.auto_connect_meshnet;
    }
    pub fn apply_vpn_startup_location(&mut self) {
        if !matches!(
            self.auto_connect_location,
            AutoConnectLocation::LastCountry {}
        ) {
            self.city = None;
            self.server_hostname = None;
            self.server_id = None;
        }
        self.country = match &self.auto_connect_location {
            AutoConnectLocation::LastCountry {} => self.country.clone(),
            AutoConnectLocation::Recommended {} => None,
            AutoConnectLocation::Country { code } => Some(code.clone()),
        };
    }
    pub fn record_country(&mut self, country: RecentCountry) {
        self.recent_countries.retain(|c| c.code != country.code);
        self.recent_countries.insert(0, country);
        self.recent_countries.truncate(5);
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
pub struct Store {
    pub directory: PathBuf,
}
impl Store {
    pub fn new(path: &Path) -> Result<Self> {
        if !path.exists() {
            fs::create_dir(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        let m = fs::symlink_metadata(path)?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            bail!("State directory must be owned by the service user with mode 0700");
        }
        Ok(Self {
            directory: path.into(),
        })
    }
    pub fn load(&self) -> Result<PrivateState> {
        let path = self.directory.join("account.json");
        if !path.exists() {
            return Ok(PrivateState {
                hardware_id: uuid::Uuid::new_v4().to_string(),
                ..Default::default()
            });
        }
        let m = fs::symlink_metadata(&path)?;
        if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            bail!("Unsafe credential file permissions");
        }
        serde_json::from_slice(&fs::read(path)?).context("Cannot read saved account state")
    }
    pub fn save(&self, state: &PrivateState) -> Result<()> {
        self.write("account.json", &serde_json::to_vec(state)?)
    }
    pub fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        let temp = self.directory.join(format!(".{name}.new"));
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(temp, self.directory.join(name))?;
        Ok(())
    }
}
