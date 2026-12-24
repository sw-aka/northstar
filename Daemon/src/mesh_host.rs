//! Explicit IPv4 Meshnet exit hosting. Never enables account peer grants.
//!
//! Requires dedicated filter/NAT hooks installed by the administrator installer.
//! This module deliberately rejects pre-existing forwarding and foreign NAT.
//! IPv6 forwarding is blocked; local Meshnet IPv6 remains available.

use crate::store::Store;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::CStr,
    fs,
    io::Write,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::unix::fs::MetadataExt,
    process::{Command, Stdio},
};

pub const ANCHOR: &str = "dev.northstar.host";
const JOURNAL: &str = "mesh-host.json";
const FORWARDING: &str = "net.inet.ip.forwarding";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostPeer {
    pub address: Ipv4Addr,
    pub allow_lan: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LanNetwork {
    pub address: Ipv4Addr,
    pub prefix: u8,
}
impl LanNetwork {
    pub fn new(address: Ipv4Addr, prefix: u8) -> Result<Self> {
        if prefix == 0 || prefix > 32 {
            bail!("Invalid local network prefix");
        }
        let mask = u32::MAX << (32 - prefix);
        Ok(Self {
            address: Ipv4Addr::from(u32::from(address) & mask),
            prefix,
        })
    }
    fn text(&self) -> String {
        format!("{}/{}", self.address, self.prefix)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostPolicy {
    pub mesh_interface: String,
    pub egress_interface: String,
    pub peers: Vec<HostPeer>,
    pub lan_networks: Vec<LanNetwork>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    #[serde(default)]
    original_forwarding: Option<u8>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    policy: Option<HostPolicy>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LocalAddress {
    interface: String,
    flags: u32,
    address: IpAddr,
    netmask: Option<IpAddr>,
    broadcast_or_destination: Option<IpAddr>,
}

pub struct MeshHost {
    journal: Journal,
    running: bool,
    expected_rules: Option<(String, String)>,
    local_snapshot: Option<Vec<LocalAddress>>,
}

fn tool(program: &str, args: &[&str], input: Option<&str>) -> Result<String> {
    let mut process = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot run Meshnet hosting system tool")?;
    if let Some(input) = input {
        process
            .stdin
            .take()
            .context("Cannot open Meshnet hosting input")?
            .write_all(input.as_bytes())?;
    }
    let output = process.wait_with_output()?;
    if !output.status.success() {
        bail!("A macOS Meshnet hosting operation failed");
    }
    let mut result = String::from_utf8_lossy(&output.stdout).into_owned();
    if program == "/sbin/pfctl" && args == ["-E"] {
        result.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok(result)
}
fn pf(args: &[&str], input: Option<&str>) -> Result<String> {
    tool("/sbin/pfctl", args, input)
}
fn forwarding() -> Result<u8> {
    let value = tool("/usr/sbin/sysctl", &["-n", FORWARDING], None)?;
    match value.trim() {
        "0" => Ok(0),
        "1" => Ok(1),
        _ => bail!("Cannot establish IPv4 forwarding ownership"),
    }
}
fn set_forwarding(value: u8) -> Result<()> {
    tool(
        "/usr/sbin/sysctl",
        &["-w", &format!("{FORWARDING}={value}")],
        None,
    )?;
    if forwarding()? != value {
        bail!("IPv4 forwarding did not reach the requested state");
    }
    Ok(())
}
fn token(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.trim().split_once(':')?;
        let value = value.trim();
        (name.trim().eq_ignore_ascii_case("token")
            && !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.into())
    })
}
fn has_reference(value: &str) -> Result<bool> {
    Ok(pf(&["-s", "References"], None)?
        .split(|c: char| !c.is_ascii_digit())
        .any(|part| part == value))
}
fn physical_interface(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 16
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && !name.starts_with("utun")
        && name != "lo0"
}
fn mesh_interface(name: &str) -> bool {
    name.strip_prefix("utun")
        .is_some_and(|n| !n.is_empty() && n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit()))
}
fn overlay(address: Ipv4Addr) -> bool {
    let octets = address.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}
impl HostPolicy {
    fn normalized(mut self) -> Self {
        self.peers.sort_by_key(|peer| peer.address);
        self.lan_networks.sort();
        self.lan_networks.dedup();
        self
    }
    fn validate(&self) -> Result<()> {
        if !mesh_interface(&self.mesh_interface)
            || !physical_interface(&self.egress_interface)
            || self.peers.len() > 1024
            || self.lan_networks.len() > 1024
        {
            bail!("Invalid Meshnet hosting network policy");
        }
        let mut peers = BTreeSet::new();
        for peer in &self.peers {
            if !overlay(peer.address) || !peers.insert(peer.address) {
                bail!("Invalid or duplicate Meshnet routing peer");
            }
        }
        for network in &self.lan_networks {
            if LanNetwork::new(network.address, network.prefix)? != *network {
                bail!("Local network prefixes must be canonical");
            }
        }
        Ok(())
    }
}

/// Deterministic, exact-address NAT without `pass`. Only Engine-approved peer
/// source addresses can be translated. IPv6 is never translated or forwarded.
pub fn rules(policy: &HostPolicy, blocked: bool) -> Result<String> {
    rules_with_forwarding_guard(policy, blocked, true)
}
fn rules_with_forwarding_guard(
    policy: &HostPolicy,
    blocked: bool,
    guard_forwarding: bool,
) -> Result<String> {
    policy.validate()?;
    let mesh = &policy.mesh_interface;
    let mut text = String::from("# Northstar Meshnet exit hosting: IPv4 only.\n");
    let addresses = policy
        .peers
        .iter()
        .map(|p| p.address.to_string())
        .collect::<Vec<_>>();
    if !blocked && !addresses.is_empty() {
        text.push_str(&format!(
            "nat on {} inet from {{ {} }} to any tagged NORTHSTAR_HOST -> ({})\n",
            policy.egress_interface,
            addresses.join(", "),
            policy.egress_interface
        ));
    }
    // Global IPv4 forwarding must not turn any other interface into a router.
    // These classification passes are deliberately NOT quick: local multicast,
    // DHCP and neighbour discovery still reach the ordinary firewall policy.
    // Darwin's dynamic (self) group can be empty, so use the parser's static
    // self expansion and verify its getifaddrs snapshot before reusing policy.
    if guard_forwarding {
        text.push_str(&format!("pass in on ! {mesh} all tag NORTHSTAR_HOST_FOREIGN no state label \"northstar-host-classify\"\n"));
        text.push_str(&format!("pass in on ! {mesh} to self tag NORTHSTAR_HOST_LOCAL no state label \"northstar-host-self\"\n"));
        text.push_str(&format!("pass in on ! {mesh} to {{ 224.0.0.0/4, 255.255.255.255, self:broadcast, ff00::/8, fe80::/10 }} tag NORTHSTAR_HOST_LOCAL no state label \"northstar-host-link\"\n"));
        text.push_str(&format!("block in quick on ! {mesh} all tagged NORTHSTAR_HOST_FOREIGN label \"northstar-host-foreign\"\n"));
    }
    // This pass is only delivery to this Meshnet interface itself; libtelio's
    // normal per-peer incoming permission still applies before the kernel.
    text.push_str(&format!(
        "pass in quick on {mesh} from any to ({mesh}) no state label \"northstar-host-local\"\n"
    ));
    text.push_str(&format!(
        "block in quick on {mesh} inet6 all label \"northstar-host-ipv6\"\n"
    ));
    if !blocked {
        // These destinations are never exit targets, including for LAN-granted
        // peers. Prevent peer-to-peer forwarding and loopback/multicast misuse.
        text.push_str(&format!("block in quick on {mesh} inet to {{ 0.0.0.0/8, 100.64.0.0/10, 127.0.0.0/8, 169.254.0.0/16, 224.0.0.0/4, 240.0.0.0/4 }} label \"northstar-host-reserved\"\n"));
        let mut lan = BTreeSet::from([
            "10.0.0.0/8".to_string(),
            "172.16.0.0/12".into(),
            "192.168.0.0/16".into(),
        ]);
        lan.extend(policy.lan_networks.iter().map(LanNetwork::text));
        for peer in &policy.peers {
            if !peer.allow_lan {
                text.push_str(&format!("block in quick on {mesh} inet from {} to {{ self, {} }} label \"northstar-host-no-lan\"\n", peer.address, lan.iter().cloned().collect::<Vec<_>>().join(", ")));
            }
            // Tag permitted inbound packets without creating a floating state.
            // The outbound physical leg creates the if-bound NAT/filter state;
            // a route change to another interface cannot carry that state along.
            text.push_str(&format!("pass in quick on {mesh} inet proto tcp from {} to any flags any tag NORTHSTAR_HOST no state label \"northstar-host-peer\"\n", peer.address));
            text.push_str(&format!("pass in quick on {mesh} inet proto udp from {} to any tag NORTHSTAR_HOST no state label \"northstar-host-peer\"\n", peer.address));
            text.push_str(&format!("pass in quick on {mesh} inet proto icmp from {} to any tag NORTHSTAR_HOST no state label \"northstar-host-peer\"\n", peer.address));
        }
        if !addresses.is_empty() {
            text.push_str(&format!("pass out quick on {} inet tagged NORTHSTAR_HOST keep state (if-bound) label \"northstar-host-egress\"\n", policy.egress_interface));
            text.push_str(&format!("pass out quick on {mesh} inet to {{ {} }} tagged NORTHSTAR_HOST no state label \"northstar-host-return\"\n", addresses.join(", ")));
        }
    }
    text.push_str(
        "block out quick all tagged NORTHSTAR_HOST label \"northstar-host-wrong-egress\"\n",
    );
    text.push_str(&format!(
        "block in quick on {mesh} all label \"northstar-host-deny\"\n"
    ));
    Ok(text)
}

/// Refuse foreign translation rather than trying to share ownership of the
/// machine-wide forwarding switch. This includes Internet Sharing child NAT.
fn foreign_translation_present() -> Result<bool> {
    let mut pending = vec![String::new()];
    let mut visited = BTreeSet::new();
    while let Some(anchor) = pending.pop() {
        if !visited.insert(anchor.clone()) {
            continue;
        }
        if visited.len() > 1025 {
            bail!("Too many PF anchors to verify Meshnet hosting");
        }
        let text = if anchor.is_empty() {
            pf(&["-sn"], None)?
        } else {
            pf(&["-a", &anchor, "-sn"], None)?
        };
        if anchor != ANCHOR
            && text.lines().any(|line| {
                matches!(
                    line.split_whitespace().next(),
                    Some("nat" | "rdr" | "binat")
                )
            })
        {
            return Ok(true);
        }
        let children = if anchor.is_empty() {
            pf(&["-s", "Anchors"], None)?
        } else {
            pf(&["-a", &anchor, "-s", "Anchors"], None)?
        };
        for name in children.lines().map(str::trim).filter(|s| !s.is_empty()) {
            if name.len() > 1024
                || name.split('/').count() > 16
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
                || name
                    .split('/')
                    .any(|n| n.is_empty() || n == "." || n == "..")
                || (!anchor.is_empty() && !name.starts_with(&format!("{anchor}/")))
            {
                bail!("Cannot safely inspect the PF hosting hierarchy");
            }
            pending.push(name.into());
        }
        if pending.len() + visited.len() > 1025 {
            bail!("Too many PF anchors to verify Meshnet hosting");
        }
    }
    Ok(false)
}
fn no_foreign_translation() -> Result<()> {
    if foreign_translation_present()? {
        bail!("Another network sharing or NAT configuration is active; Meshnet hosting cannot own forwarding");
    }
    Ok(())
}

pub fn validate_hooks(filter: &str, translation: &str) -> Result<()> {
    let first = filter.lines().map(str::trim).find(|line| {
        line.starts_with("anchor ") || line.starts_with("pass ") || line.starts_with("block ")
    });
    if !matches!(
        first,
        Some("anchor \"dev.northstar.host\" all" | "anchor \"dev.northstar.host\"")
    ) {
        bail!("Northstar's Meshnet hosting filter hook is missing or bypassed; reinstall its background service");
    }
    let first_nat = translation.lines().map(str::trim).find(|line| {
        line.starts_with("nat-anchor ")
            || line.starts_with("nat ")
            || line.starts_with("rdr ")
            || line.starts_with("binat ")
    });
    if !matches!(
        first_nat,
        Some("nat-anchor \"dev.northstar.host\" all" | "nat-anchor \"dev.northstar.host\"")
    ) {
        bail!("Northstar's Meshnet hosting NAT hook is missing or bypassed; reinstall its background service");
    }
    Ok(())
}

fn preflight() -> Result<()> {
    validate_hooks(&pf(&["-sr"], None)?, &pf(&["-sn"], None)?)?;
    no_foreign_translation()?;
    let sharing = Command::new("/usr/bin/pgrep")
        .args(["-x", "InternetSharing"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if sharing.success() || sharing.code() != Some(1) {
        bail!("Disable macOS Internet Sharing before enabling Meshnet hosting");
    }
    Ok(())
}

fn apply_rules(policy: &HostPolicy, blocked: bool) -> Result<()> {
    apply_rules_guard(policy, blocked, true)
}
fn apply_rules_guard(policy: &HostPolicy, blocked: bool, guard_forwarding: bool) -> Result<()> {
    let text = rules_with_forwarding_guard(policy, blocked, guard_forwarding)?;
    pf(&["-n", "-a", ANCHOR, "-f", "-"], Some(&text))?;
    pf(&["-a", ANCHOR, "-f", "-"], Some(&text))?;
    Ok(())
}
fn evict_peers(policy: &HostPolicy) -> Result<()> {
    for peer in &policy.peers {
        let address = peer.address.to_string();
        pf(&["-k", &address], None)?;
        pf(&["-k", "0.0.0.0/0", "-k", &address], None)?;
    }
    Ok(())
}

impl MeshHost {
    pub fn recover(store: &Store) -> Result<Self> {
        let path = store.directory.join(JOURNAL);
        let journal = if path.exists() {
            let metadata = fs::symlink_metadata(&path)?;
            if !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0
                || metadata.len() > 256 * 1024
            {
                bail!("Unsafe Meshnet hosting journal");
            }
            serde_json::from_slice::<Journal>(&fs::read(path)?)
                .context("Cannot read Meshnet hosting journal")?
        } else {
            Journal::default()
        };
        if journal.original_forwarding.is_some_and(|v| v != 0)
            || journal.token.as_ref().is_some_and(|t| {
                t.is_empty() || t.len() > 20 || !t.bytes().all(|b| b.is_ascii_digit())
            })
        {
            bail!("Invalid Meshnet forwarding ownership journal");
        }
        if let Some(policy) = &journal.policy {
            policy.validate()?;
        }
        let mut host = Self {
            journal,
            running: false,
            expected_rules: None,
            local_snapshot: None,
        };
        host.clear(store)?;
        Ok(host)
    }
    fn save(&self, store: &Store) -> Result<()> {
        store.write(JOURNAL, &serde_json::to_vec(&self.journal)?)
    }
    pub fn active(&self) -> bool {
        self.running
    }
    pub fn matches_policy(&self, policy: &HostPolicy) -> bool {
        self.running
            && self.journal.policy.as_ref() == Some(&policy.clone().normalized())
            && self
                .local_snapshot
                .as_ref()
                .is_some_and(|old| local_addresses().is_ok_and(|current| &current == old))
    }

    pub fn configure(&mut self, policy: HostPolicy, store: &Store) -> Result<()> {
        policy.validate()?;
        let policy = policy.normalized();
        if self.matches_policy(&policy) {
            return self.verify();
        }
        if self.journal.policy.as_ref().is_some_and(|old| {
            old.mesh_interface != policy.mesh_interface
                || old.egress_interface != policy.egress_interface
        }) {
            bail!("Stop Meshnet hosting before changing its network interfaces");
        }
        self.running = false;
        self.expected_rules = None;
        self.local_snapshot = None;
        if validate_hooks(&pf(&["-sr"], None)?, &pf(&["-sn"], None)?).is_err() {
            crate::firewall::restore_hooks()?;
        }
        preflight()?;
        let local_snapshot = local_addresses()?;
        if local_networks()? != policy.lan_networks {
            bail!("Local network boundaries changed; refresh Meshnet hosting policy");
        }
        if self.journal.original_forwarding.is_none() {
            if forwarding()? != 0 {
                bail!("IPv4 forwarding is already enabled by another service; Meshnet hosting left it unchanged");
            }
            self.journal.original_forwarding = Some(0);
            self.save(store)?;
        }
        let live_reference = if let Some(token) = &self.journal.token {
            has_reference(token)?
        } else {
            false
        };
        if !live_reference {
            self.journal.token = Some(
                token(&pf(&["-E"], None)?)
                    .context("Cannot retain a PF reference for Meshnet hosting")?,
            );
            self.save(store)?;
        }
        let previous = self.journal.policy.replace(policy.clone());
        self.save(store)?;
        // Block first, then revoke old states, install the new narrow policy,
        // and enable global forwarding last. A partial failure remains blocked.
        apply_rules(&policy, true)?;
        if let Some(previous) = &previous {
            evict_peers(previous)?;
        }
        evict_peers(&policy)?;
        apply_rules(&policy, false)?;
        if let Err(error) = set_forwarding(1) {
            let _ = apply_rules(&policy, true);
            let _ = evict_peers(&policy);
            return Err(error);
        }
        self.expected_rules = Some((
            pf(&["-a", ANCHOR, "-sr"], None)?,
            pf(&["-a", ANCHOR, "-sn"], None)?,
        ));
        if local_addresses()? != local_snapshot {
            apply_rules(&policy, true)?;
            bail!("Local interface addresses or network boundaries changed during Meshnet hosting setup; retry the connection");
        }
        self.local_snapshot = Some(local_snapshot);
        self.running = true;
        Ok(())
    }

    /// Call with Engine's PF health poll. On failure Engine must additionally
    /// mask libtelio's local routing grants before retrying or stopping Meshnet.
    pub fn verify(&mut self) -> Result<()> {
        if !self.running {
            return Ok(());
        }
        let result = (|| {
            preflight()?;
            if self
                .local_snapshot
                .as_ref()
                .is_none_or(|old| !local_addresses().is_ok_and(|current| &current == old))
            {
                bail!("Local interface addresses or network boundaries changed; Meshnet hosting needs reconfiguration");
            }
            if forwarding()? != 1
                || !pf(&["-s", "info"], None)?
                    .lines()
                    .any(|line| line.trim_start().starts_with("Status: Enabled"))
            {
                bail!("Meshnet hosting forwarding or firewall was disabled outside Northstar");
            }
            let actual = (
                pf(&["-a", ANCHOR, "-sr"], None)?,
                pf(&["-a", ANCHOR, "-sn"], None)?,
            );
            if self.expected_rules.as_ref() != Some(&actual) {
                bail!("Meshnet hosting rules changed outside Northstar");
            }
            Ok(())
        })();
        if result.is_err() {
            self.running = false;
            if let Some(policy) = &self.journal.policy {
                let _ = apply_rules(policy, true);
                let _ = evict_peers(policy);
            }
        }
        result
    }

    pub fn clear(&mut self, store: &Store) -> Result<()> {
        self.running = false;
        self.expected_rules = None;
        self.local_snapshot = None;
        if self.journal.original_forwarding.is_none()
            && self.journal.policy.is_none()
            && self.journal.token.is_none()
        {
            let filter = pf(&["-a", ANCHOR, "-sr"], None)?;
            let nat = pf(&["-a", ANCHOR, "-sn"], None)?;
            if !filter.trim().is_empty() || !nat.trim().is_empty() {
                // Our service lock excludes another live Northstar owner. Only
                // recognize our labelled stale filter policy; an arbitrary
                // occupant of the namespace must not be silently overwritten.
                let known = !filter.trim().is_empty()
                    && filter
                        .lines()
                        .all(|line| line.contains("label \"northstar-host-"))
                    && nat.lines().all(|line| {
                        line.trim_start().starts_with("nat on ")
                            && !line.split_whitespace().any(|word| word == "pass")
                    });
                if !known {
                    bail!("Northstar's hosting anchor contains an unknown policy; hosting cleanup needs administrator attention");
                }
                pf(&["-a", ANCHOR, "-f", "/dev/null"], None)?;
            }
            return Ok(());
        }
        if let Some(policy) = &self.journal.policy {
            apply_rules(policy, true)?;
            evict_peers(policy)?;
        }
        if self.journal.original_forwarding == Some(0) && forwarding()? == 1 {
            // A newly started foreign sharing service may now depend on this
            // global bit. Keep our deny guard and report incomplete cleanup.
            if foreign_translation_present()? {
                if let Some(policy) = &self.journal.policy {
                    apply_rules_guard(policy, true, false)?;
                }
                bail!("Another sharing service started; Northstar stopped its own hosted traffic and left the new forwarding owner unchanged");
            }
            let sharing = Command::new("/usr/bin/pgrep")
                .args(["-x", "InternetSharing"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if sharing.success() || sharing.code() != Some(1) {
                if sharing.success() {
                    if let Some(policy) = &self.journal.policy {
                        apply_rules_guard(policy, true, false)?;
                    }
                }
                bail!("Another sharing service started; Northstar kept its peer traffic blocked and left global forwarding unchanged");
            }
            set_forwarding(0)?;
        }
        // Our callers must have disabled libtelio routing grants before removing
        // this guard. The ordinary Meshnet interface may remain available.
        pf(&["-a", ANCHOR, "-f", "/dev/null"], None)?;
        if let Some(token) = &self.journal.token {
            if has_reference(token)? {
                pf(&["-X", token], None)?;
            }
        }
        self.journal = Journal::default();
        self.save(store)
    }
}

#[cfg(test)]
#[path = "mesh_host_vm_tests.rs"]
mod vm_tests;

/// Include actual physical IPv4 subnets in the LAN restriction. RFC1918 alone
/// misses local networks with public addresses. This reads interface metadata.
pub fn local_networks() -> Result<Vec<LanNetwork>> {
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        bail!("Cannot enumerate local network prefixes");
    }
    let result = (|| {
        let mut networks = BTreeSet::new();
        let mut cursor = head;
        unsafe {
            while !cursor.is_null() {
                let entry = &*cursor;
                cursor = entry.ifa_next;
                let name = CStr::from_ptr(entry.ifa_name).to_string_lossy();
                if !physical_interface(&name)
                    || entry.ifa_addr.is_null()
                    || entry.ifa_netmask.is_null()
                    || (*entry.ifa_addr).sa_family as i32 != libc::AF_INET
                {
                    continue;
                }
                let address = &*entry.ifa_addr.cast::<libc::sockaddr_in>();
                let mask = &*entry.ifa_netmask.cast::<libc::sockaddr_in>();
                let address = Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes());
                let mask = u32::from_be_bytes(mask.sin_addr.s_addr.to_ne_bytes());
                let prefix = mask.leading_ones() as u8;
                if prefix == 0 || mask != u32::MAX << (32 - prefix) {
                    bail!("Cannot safely establish local IPv4 network boundaries");
                }
                networks.insert(LanNetwork::new(address, prefix)?);
            }
        }
        Ok(networks.into_iter().collect())
    })();
    unsafe {
        libc::freeifaddrs(head);
    }
    result
}

unsafe fn snapshot_address(address: *const libc::sockaddr, family: i32) -> Option<IpAddr> {
    if address.is_null() {
        return None;
    }
    match family {
        libc::AF_INET => {
            let a = unsafe { &*address.cast::<libc::sockaddr_in>() };
            Some(IpAddr::V4(Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes())))
        }
        libc::AF_INET6 => {
            let a = unsafe { &*address.cast::<libc::sockaddr_in6>() };
            let mut bytes = a.sin6_addr.s6_addr;
            if bytes[0] == 0xfe && bytes[1] & 0xc0 == 0x80 {
                bytes[2] = 0;
                bytes[3] = 0;
            }
            Some(IpAddr::V6(Ipv6Addr::from(bytes)))
        }
        _ => None,
    }
}

fn local_addresses() -> Result<Vec<LocalAddress>> {
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        bail!("Cannot enumerate local addresses for Meshnet hosting");
    }
    let mut result = BTreeSet::new();
    let mut cursor = head;
    unsafe {
        while !cursor.is_null() {
            let entry = &*cursor;
            cursor = entry.ifa_next;
            if entry.ifa_addr.is_null() {
                continue;
            }
            let family = (*entry.ifa_addr).sa_family as i32;
            if let Some(address) = snapshot_address(entry.ifa_addr, family) {
                if !address.is_unspecified() && !address.is_multicast() {
                    result.insert(LocalAddress {
                        interface: CStr::from_ptr(entry.ifa_name)
                            .to_string_lossy()
                            .into_owned(),
                        flags: entry.ifa_flags,
                        address,
                        netmask: snapshot_address(entry.ifa_netmask, family),
                        broadcast_or_destination: if entry.ifa_flags
                            & (libc::IFF_BROADCAST | libc::IFF_POINTOPOINT) as u32
                            != 0
                        {
                            snapshot_address(entry.ifa_dstaddr, family)
                        } else {
                            None
                        },
                    });
                }
            }
        }
        libc::freeifaddrs(head);
    }
    Ok(result.into_iter().collect())
}

#[cfg(test)]
#[path = "mesh_host_tests.rs"]
mod tests;
