//! Northstar's scoped PF policy. Never disables PF globally or flushes global rules/states.
//!
//! PF is a local-administrator facility, not an Apple-supported product API. Root
//! transport exceptions match socket UID, destination, protocol and port; they do
//! not identify a particular executable. No destructor removes protection.
use crate::store::Store;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::CStr,
    fs,
    io::Write,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

pub const ANCHOR: &str = "dev.northstar";
const JOURNAL: &str = "firewall.json";

/// The installer's own hook script, part of this binary: root never runs a copy
/// from the app bundle, which an ordinary account can replace. It accepts only
/// the standard macOS configuration and refuses anything another product added.
const HOOK_INSTALLER: &str = include_str!("../../scripts/install-pf.sh");
/// A hook that stays this long was restored for good.
const REPAIR_SETTLED: Duration = Duration::from_secs(60);
static REPAIR: Mutex<HookRepair> = Mutex::new(HookRepair::new());
/// Counts installer runs. While the hook was missing, direct connections could
/// open, so each `Firewall` closes them before it reports protection again.
static RESTORED: AtomicU64 = AtomicU64::new(0);

struct HookRepair {
    /// Attempts since the hook last stayed in place.
    attempts: u32,
    /// The last attempt, and why it failed.
    last: Option<(Instant, Option<String>)>,
}
impl HookRepair {
    const fn new() -> Self {
        Self {
            attempts: 0,
            last: None,
        }
    }
    /// Retry soon at first: macOS may load its rules at the same moment while it
    /// starts. Then at most once a minute, as another product may keep PF.
    fn attempt(
        &mut self,
        now: Instant,
        install: impl FnOnce() -> std::result::Result<(), String>,
    ) -> Result<()> {
        if let Some((at, failure)) = &self.last {
            let elapsed = now.saturating_duration_since(*at);
            if failure.is_none() && elapsed >= REPAIR_SETTLED {
                self.attempts = 0;
            }
            let wait = match self.attempts {
                0 => 0,
                1 => 4,
                2 => 10,
                3 => 30,
                _ => 60,
            };
            if elapsed < Duration::from_secs(wait) {
                return Self::failed(
                    failure
                        .as_deref()
                        .unwrap_or("It was removed again right after it was restored."),
                );
            }
        }
        let failure = install().err();
        self.attempts = self.attempts.saturating_add(1);
        self.last = Some((now, failure.clone()));
        failure.map_or(Ok(()), |reason| Self::failed(&reason))
    }
    /// The hook is in place, whoever restored it.
    fn found(&mut self, now: Instant) {
        if self
            .last
            .as_ref()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= REPAIR_SETTLED)
        {
            *self = Self::new();
        }
    }
    /// The app offers its reinstall button beside this message.
    fn failed(reason: &str) -> Result<()> {
        bail!("Northstar could not restore its firewall hook. {reason} Reinstall Northstar's background service to try again.")
    }
}

/// Why the installer stopped: its own last message, without pfctl's notices.
fn installer_refusal(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty() && HOOK_INSTALLER.contains(&format!("echo '{line}' >&2")))
        .unwrap_or("macOS did not accept the change.")
        .to_string()
}

/// Put Northstar's root hooks back. A macOS update replaces /etc/pf.conf with
/// the standard file, which has none of them.
pub fn restore_hooks() -> Result<()> {
    REPAIR
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .attempt(Instant::now(), || {
            let output = Command::new("/bin/sh")
                .args(["-c", HOOK_INSTALLER, "northstar-install-pf"])
                .env_clear()
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .current_dir("/")
                .stdin(Stdio::null())
                .output()
                .map_err(|_| "The installer could not run.".to_string())?;
            // Also after a failure, which may come after the rules were loaded.
            RESTORED.fetch_add(1, Ordering::SeqCst);
            if !output.status.success() {
                return Err(installer_refusal(&String::from_utf8_lossy(&output.stderr)));
            }
            eprintln!("Northstar restored its missing firewall hook");
            Ok(())
        })
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KillSwitchMode {
    #[default]
    Off,
    Auto,
    Strict,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum TransportProtocol {
    Tcp,
    Udp,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Endpoint {
    pub address: IpAddr,
    pub port: u16,
    pub protocol: TransportProtocol,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PfPolicy {
    pub mode: KillSwitchMode,
    pub active: bool,
    pub allow_lan: bool,
    pub vpn_interface: Option<String>,
    pub mesh_interface: Option<String>,
    pub transports: Vec<Endpoint>,
}
impl Default for PfPolicy {
    fn default() -> Self {
        Self {
            mode: KillSwitchMode::Off,
            active: false,
            allow_lan: true,
            vpn_interface: None,
            mesh_interface: None,
            transports: vec![],
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct FirewallStatus {
    pub mode: KillSwitchMode,
    pub configured: bool,
    pub active: bool,
    pub error: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Journal {
    token: Option<String>,
    policy: Option<PfPolicy>,
    rules: Option<String>,
}

pub struct Firewall {
    directory: PathBuf,
    journal: Journal,
    error: Option<String>,
    verified: bool,
    // A failed activation must retry state eviction even if its rule transaction
    // was successful. Otherwise old floating states could remain unprotected.
    states_evicted: bool,
    // Process-local proof that an inactive policy was actually released. Never
    // trust only a recovery journal: a crash can interrupt its final write.
    inactive_confirmed: bool,
    // The value of RESTORED when existing connections were last accounted for.
    restored_seen: u64,
}

fn pfctl(args: &[&str], input: Option<&str>) -> Result<String> {
    let mut child = Command::new("/sbin/pfctl")
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot run the macOS packet firewall")?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .context("Cannot open firewall input")?
            .write_all(input.as_bytes())?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!("The macOS packet firewall rejected an operation");
    }
    // -E reports its token to stderr on macOS. No command here contains account data.
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if args == ["-E"] {
        text.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok(text)
}

fn token_from_output(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.trim().split_once(':')?;
        let value = value.trim();
        (name.trim().eq_ignore_ascii_case("token")
            && !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.to_string())
    })
}

/// Validate the root traversal, rather than assuming an anchor exists because its
/// child rules can be listed. A preceding quick pass/anchor could bypass us.
pub fn validate_root_rules(text: &str) -> Result<()> {
    let mut found = false;
    let mut host_seen = false;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if line == "anchor \"dev.northstar.host\" all" || line == "anchor \"dev.northstar.host\"" {
            if host_seen {
                bail!("Northstar's hosting hook is duplicated; reinstall its background service");
            }
            host_seen = true;
            continue;
        }
        if line == "anchor \"dev.northstar\" all" || line == "anchor \"dev.northstar\"" {
            found = true;
            break;
        }
        if line.starts_with("anchor ") || line.starts_with("pass ") {
            if !text.contains("anchor \"dev.northstar\"") {
                break;
            }
            bail!("Northstar's firewall hook must precede other pass rules and anchors; reinstall its background service");
        }
    }
    if !found {
        bail!("Northstar's firewall hook is not installed; reinstall its background service");
    }
    Ok(())
}

/// The hosting anchor is evaluated before this firewall. Hosting and blocking
/// are mutually exclusive, so any remaining host filter needs cleanup rather
/// than implicit trust. Even a labelled pass could bypass our final block.
fn validate_inactive_host_filter(text: &str) -> Result<()> {
    if !text.trim().is_empty() {
        bail!("Meshnet hosting rules remain before the kill switch; stop hosting and finish its cleanup before enabling protection");
    }
    Ok(())
}

fn revoked_transports(previous: Option<&PfPolicy>, next: &PfPolicy) -> Vec<Endpoint> {
    previous
        .into_iter()
        .flat_map(|policy| policy.transports.iter())
        .filter(|endpoint| !next.transports.contains(endpoint))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

// Darwin's pfctl exposes host/network kills, but not OpenBSD's `-k label`.
// Use the kernel's exact family/protocol/address/port matcher instead. This is
// a private PF ABI: its encoded size must match or ioctl fails, never widens.
// Layout/semantics: apple-oss-distributions/xnu bsd/net/{pfvar.h,pf_ioctl.c}.
#[repr(C, align(8))]
struct StateAddress {
    address: [u8; 16],
    mask: [u8; 16],
    dynamic: u64,
    kind: u8,
    flags: u8,
}
#[repr(C, align(4))]
struct StatePort {
    range: [u16; 2],
    operation: u8,
}
#[repr(C)]
struct StateHost {
    address: StateAddress,
    reserved: [u8; 3],
    negate: u8,
    port: StatePort,
}
#[repr(C)]
struct StateKill {
    family: u8,
    protocol: u8,
    variant: u8,
    reserved: u8,
    source: StateHost,
    destination: StateHost,
    interface: [u8; 16],
    owner: [u8; 64],
}
const _: () = assert!(std::mem::size_of::<StateKill>() == 216);
const _: () = assert!(std::mem::offset_of!(StateKill, destination) == 72);
const _: () = assert!(std::mem::offset_of!(StateHost, port) == 52);

fn transport_state_match(endpoint: &Endpoint) -> Result<StateKill> {
    if endpoint.port == 0
        || endpoint.address.is_unspecified()
        || endpoint.address.is_loopback()
        || endpoint.address.is_multicast()
    {
        bail!("Invalid transport state revocation target");
    }
    // All-zero address/mask means any source. Destination is always exact,
    // with a nonzero TCP/UDP port, so this cannot become a wildcard flush.
    let mut request: StateKill = unsafe { std::mem::zeroed() };
    match endpoint.address {
        IpAddr::V4(address) => {
            request.family = libc::AF_INET as u8;
            request.destination.address.address[..4].copy_from_slice(&address.octets());
            request.destination.address.mask[..4].fill(255);
        }
        IpAddr::V6(address) => {
            request.family = libc::AF_INET6 as u8;
            request.destination.address.address = address.octets();
            request.destination.address.mask.fill(255);
        }
    }
    request.protocol = match endpoint.protocol {
        TransportProtocol::Tcp => libc::IPPROTO_TCP,
        TransportProtocol::Udp => libc::IPPROTO_UDP,
    } as u8;
    request.destination.port.range = [endpoint.port.to_be(); 2];
    request.destination.port.operation = 2; // PF_OP_EQ.
    Ok(request)
}

fn revoke_transport_states(endpoint: &Endpoint) -> Result<()> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let mut request = transport_state_match(endpoint)?;
    let device = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open("/dev/pf")
        .context("Cannot open PF to revoke a transport connection")?;
    let operation = 0xc0000000u64
        | ((std::mem::size_of::<StateKill>() as u64) << 16)
        | ((b'D' as u64) << 8)
        | 41;
    if unsafe { libc::ioctl(device.as_raw_fd(), operation as libc::c_ulong, &mut request) } != 0 {
        bail!("PF could not selectively revoke a transport connection; protection needs repair");
    }
    Ok(())
}

/// Translation rules with `pass` never reach the filter ruleset. Inspect the
/// recursively printed root and child translation rules, not just our hook.
pub fn validate_translation_rules(text: &str) -> Result<()> {
    for line in text.lines().map(str::trim) {
        let mut words = line.split_whitespace();
        if matches!(words.next(), Some("nat" | "rdr" | "binat")) && words.any(|word| word == "pass")
        {
            bail!("A PF translation rule bypasses filtering; disable the conflicting network sharing or firewall configuration before enabling protection");
        }
    }
    Ok(())
}

fn validate_anchor_name(name: &str, parent: &str) -> Result<()> {
    if name.len() > 1024
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        || name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || name.split('/').count() > 16
        || (!parent.is_empty() && !name.starts_with(&format!("{parent}/")))
    {
        bail!("Cannot safely inspect a PF anchor; protection cannot be verified");
    }
    Ok(())
}

/// macOS recursively prints filter anchors for `-a '*' -sr`, but does not
/// recursively print named translation children for `-sn`. Enumerate the kernel
/// hierarchy explicitly, with finite work and strict names, before inspecting
/// each anchor's own translation rules.
fn validate_all_translation_rules() -> Result<()> {
    let mut pending = vec![String::new()];
    let mut visited = BTreeSet::new();
    while let Some(anchor) = pending.pop() {
        if !visited.insert(anchor.clone()) {
            continue;
        }
        if visited.len() > 1025 {
            bail!("Too many PF anchors to verify protection safely");
        }
        let translation = if anchor.is_empty() {
            pfctl(&["-sn"], None)?
        } else {
            pfctl(&["-a", &anchor, "-sn"], None)?
        };
        validate_translation_rules(&translation)?;
        let children = if anchor.is_empty() {
            pfctl(&["-s", "Anchors"], None)?
        } else {
            pfctl(&["-a", &anchor, "-s", "Anchors"], None)?
        };
        for child in children.lines().map(str::trim).filter(|s| !s.is_empty()) {
            validate_anchor_name(child, &anchor)?;
            pending.push(child.to_owned());
            if pending.len() + visited.len() > 1025 {
                bail!("Too many PF anchors to verify protection safely");
            }
        }
    }
    Ok(())
}

fn validate_skip_interfaces(text: &str) -> Result<()> {
    let mut name = "";
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            name = line.split_whitespace().next().unwrap_or("");
        }
        if line
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "skip")
            && name != "lo0"
        {
            bail!("A network interface bypasses PF filtering; Northstar cannot claim protection");
        }
    }
    Ok(())
}

fn valid_interface(name: &str) -> bool {
    name.strip_prefix("utun").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.len() <= 4 && suffix.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Rule construction is deterministic and accepts typed addresses only. Rules
/// contain no hostnames, shell interpolation or account-derived arbitrary text.
pub fn rules(policy: &PfPolicy) -> Result<String> {
    if !policy.active || policy.mode == KillSwitchMode::Off {
        return Ok(String::new());
    }
    let mut text = String::from(
        "# Northstar: direct internet blocked; encrypted transports are explicit exceptions.\n",
    );
    text.push_str("pass quick on lo0 all no state label \"northstar-loopback\"\n");
    let interfaces: BTreeSet<_> = policy
        .vpn_interface
        .iter()
        .chain(policy.mesh_interface.iter())
        .collect();
    for interface in interfaces {
        if !valid_interface(interface) {
            bail!("Invalid Northstar tunnel interface");
        }
        // Stateless tunnel passes cannot become floating states that later
        // continue through Wi-Fi after a default-route change.
        text.push_str(&format!(
            "pass quick on {interface} all no state label \"northstar-tunnel\"\n"
        ));
    }
    // DHCP and IPv6 neighbour/router discovery are needed to regain a local
    // network. These fixed protocol exceptions do not allow general DNS/HTTP.
    text.push_str("pass out quick inet proto udp from any port 68 to any port 67 no state label \"northstar-dhcp\"\n");
    text.push_str("pass in quick inet proto udp from any port 67 to any port 68 no state label \"northstar-dhcp-reply\"\n");
    text.push_str("pass out quick inet6 proto udp from any port 546 to { fe80::/10, ff02::1:2 } port 547 no state label \"northstar-dhcp6\"\n");
    text.push_str("pass in quick inet6 proto udp from fe80::/10 port 547 to any port 546 no state label \"northstar-dhcp6-reply\"\n");
    text.push_str("pass out quick inet6 proto icmp6 from any to { fe80::/10, ff02::/16 } icmp6-type { 133, 135, 136, 143 } no state label \"northstar-ipv6-link\"\n");
    text.push_str("pass in quick inet6 proto icmp6 from fe80::/10 to any icmp6-type { 130, 134, 135, 136 } no state label \"northstar-ipv6-link-reply\"\n");
    if policy.allow_lan {
        text.push_str("pass out quick inet to { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 224.0.0.0/24 } no state label \"northstar-lan\"\n");
        text.push_str("pass out quick inet6 to { fc00::/7, fe80::/10, ff02::/16 } no state label \"northstar-lan6\"\n");
        text.push_str("pass in quick inet from { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16 } no state label \"northstar-lan-reply\"\n");
        text.push_str("pass in quick inet6 from { fc00::/7, fe80::/10 } no state label \"northstar-lan6-reply\"\n");
    }
    let endpoints: BTreeSet<_> = policy.transports.iter().collect();
    if endpoints.len() > 2048 {
        bail!("Too many firewall transport endpoints");
    }
    for endpoint in endpoints {
        if endpoint.port == 0
            || endpoint.address.is_unspecified()
            || endpoint.address.is_multicast()
            || endpoint.address.is_loopback()
        {
            bail!("Invalid firewall transport endpoint");
        }
        let family = if endpoint.address.is_ipv4() {
            "inet"
        } else {
            "inet6"
        };
        let protocol = match endpoint.protocol {
            TransportProtocol::Tcp => "tcp",
            TransportProtocol::Udp => "udp",
        };
        text.push_str(&format!("pass out quick {family} proto {protocol} to {} port {} user 0 keep state (if-bound) label \"northstar-transport\"\n", endpoint.address, endpoint.port));
    }
    // No interface list: a new Ethernet/Wi-Fi/tether interface is blocked before
    // the next daemon poll. Includes both IPv4 and IPv6, and non-TCP/UDP traffic.
    // Blocking inbound packets matters too: a later Apple/third-party inbound
    // pass could otherwise create a state whose direct replies bypass out rules.
    // Replies to our permitted root transports use their if-bound states above.
    text.push_str("block drop quick all label \"northstar-lock\"\n");
    Ok(text)
}

fn physical_addresses() -> Result<Vec<IpAddr>> {
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        bail!("Cannot enumerate interfaces to close existing direct connections");
    }
    let mut addresses = BTreeSet::new();
    let mut cursor = head;
    unsafe {
        while !cursor.is_null() {
            let entry = &*cursor;
            cursor = entry.ifa_next;
            let name = CStr::from_ptr(entry.ifa_name).to_string_lossy();
            if entry.ifa_addr.is_null()
                || entry.ifa_flags & libc::IFF_LOOPBACK as u32 != 0
                || name.starts_with("utun")
            {
                continue;
            }
            let address = match (*entry.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let address = &*(entry.ifa_addr.cast::<libc::sockaddr_in>());
                    Some(IpAddr::V4(Ipv4Addr::from(
                        address.sin_addr.s_addr.to_ne_bytes(),
                    )))
                }
                libc::AF_INET6 => {
                    let address = &*(entry.ifa_addr.cast::<libc::sockaddr_in6>());
                    let mut bytes = address.sin6_addr.s6_addr;
                    // BSD embeds the scope identifier in link-local addresses.
                    if bytes[0] == 0xfe && bytes[1] & 0xc0 == 0x80 {
                        bytes[2] = 0;
                        bytes[3] = 0;
                    }
                    Some(IpAddr::V6(Ipv6Addr::from(bytes)))
                }
                _ => None,
            };
            if let Some(address) = address {
                if !address.is_unspecified() && !address.is_multicast() && !address.is_loopback() {
                    addresses.insert(address);
                }
            }
        }
        libc::freeifaddrs(head);
    }
    Ok(addresses.into_iter().collect())
}

fn evict_direct_states() -> Result<()> {
    for address in physical_addresses()? {
        let address = address.to_string();
        let wildcard = if address.contains(':') {
            "::/0"
        } else {
            "0.0.0.0/0"
        };
        // Each kill is scoped to this Mac's physical addresses, never -F states.
        // This deliberately interrupts existing local/direct connections when
        // protection is enabled or narrowed, including allowed LAN connections.
        pfctl(&["-k", &address], None)?;
        pfctl(&["-k", wildcard, "-k", &address], None)?;
    }
    Ok(())
}

impl Firewall {
    pub fn new(store: &Store) -> Result<Self> {
        let path = store.directory.join(JOURNAL);
        let journal = if path.exists() {
            serde_json::from_slice(&fs::read(path)?)
                .context("Cannot read Northstar firewall recovery state")?
        } else {
            Journal::default()
        };
        Ok(Self {
            directory: store.directory.clone(),
            journal,
            error: None,
            verified: false,
            states_evicted: false,
            inactive_confirmed: false,
            restored_seen: RESTORED.load(Ordering::SeqCst),
        })
    }
    fn save(&self) -> Result<()> {
        Store::new(&self.directory)?.write(JOURNAL, &serde_json::to_vec(&self.journal)?)
    }
    fn preflight(&self) -> Result<()> {
        validate_root_rules(&pfctl(&["-sr"], None)?)?;
        validate_inactive_host_filter(&pfctl(&["-a", "dev.northstar.host", "-sr"], None)?)?;
        validate_all_translation_rules()?;
        validate_skip_interfaces(&pfctl(&["-s", "Interfaces", "-v"], None)?)
    }
    /// Only activation repairs the root rules. `verify` reports them missing, and
    /// the engine activates again at once. Until then nothing is blocked.
    fn ensure_root_hook(&mut self) -> Result<()> {
        if validate_root_rules(&pfctl(&["-sr"], None)?).is_err() {
            restore_hooks()?;
        } else {
            REPAIR
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .found(Instant::now());
        }
        self.distrust_restored_hooks();
        Ok(())
    }
    fn distrust_restored_hooks(&mut self) {
        let restored = RESTORED.load(Ordering::SeqCst);
        if restored != self.restored_seen {
            self.restored_seen = restored;
            self.verified = false;
            self.states_evicted = false;
        }
    }
    fn enabled() -> Result<bool> {
        Ok(pfctl(&["-s", "info"], None)?
            .lines()
            .any(|line| line.trim_start().starts_with("Status: Enabled")))
    }
    pub fn apply(&mut self, policy: &PfPolicy) -> Result<()> {
        let result = self.apply_inner(policy);
        if let Err(error) = &result {
            self.verified = false;
            self.inactive_confirmed = false;
            self.error = Some(error.to_string());
        } else {
            self.error = None;
        }
        result
    }
    fn apply_inner(&mut self, policy: &PfPolicy) -> Result<()> {
        if !policy.active || policy.mode == KillSwitchMode::Off {
            if self.inactive_confirmed
                && self.journal.policy.as_ref() == Some(policy)
                && self.journal.rules.is_none()
                && self.journal.token.is_none()
            {
                return Ok(());
            }
            self.release()?;
            self.journal.policy = Some(policy.clone());
            self.save()?;
            return Ok(());
        }
        self.distrust_restored_hooks();
        if self.journal.policy.as_ref() == Some(policy) && self.states_evicted && self.verified {
            // Engine explicitly verifies its cached policy every five seconds.
            // Avoid doing the same expensive PF inspection twice per poll.
            return Ok(());
        }
        self.inactive_confirmed = false;
        self.ensure_root_hook()?;
        self.preflight()?;
        // Trust state provenance only while the actual old rules still match.
        // Recovery, failed revocation and out-of-process rule changes all need
        // broad initial eviction; a verified update revokes exact tuples only.
        let must_evict = !self.states_evicted
            || !self.verified
            || self
                .journal
                .policy
                .as_ref()
                .is_none_or(|old| !old.active || old.mode == KillSwitchMode::Off)
            || Some(pfctl(&["-a", ANCHOR, "-sr"], None)?) != self.journal.rules;
        let revoked = revoked_transports(self.journal.policy.as_ref(), policy);
        let generated = rules(policy)?;
        pfctl(&["-n", "-a", ANCHOR, "-f", "-"], Some(&generated))?;
        // An anchor load is a PF transaction: validation failure leaves the old
        // rules in force. Never flush first; never replace the root ruleset here.
        pfctl(&["-a", ANCHOR, "-f", "-"], Some(&generated))?;
        self.journal.rules = Some(pfctl(&["-a", ANCHOR, "-sr"], None)?);
        self.journal.policy = Some(policy.clone());
        if must_evict || !revoked.is_empty() {
            self.states_evicted = false;
        }
        self.save()?;
        // Reuse only a live enable reference owned by our persisted lease.
        let references = pfctl(&["-s", "References"], None)?;
        let has_reference = self.journal.token.as_ref().is_some_and(|token| {
            references
                .split(|c: char| !c.is_ascii_digit())
                .any(|value| value == token)
        });
        if !has_reference {
            let output = pfctl(&["-E"], None)?;
            self.journal.token =
                Some(token_from_output(&output).context("PF did not return an enable reference")?);
            self.save()?;
        }
        if must_evict {
            evict_direct_states()?;
        } else {
            for endpoint in &revoked {
                revoke_transport_states(endpoint)?;
            }
        }
        self.states_evicted = true;
        self.verify()
    }
    pub fn verify(&mut self) -> Result<()> {
        let result: Result<()> = (|| {
            if !self
                .journal
                .policy
                .as_ref()
                .is_some_and(|p| p.active && p.mode != KillSwitchMode::Off)
            {
                self.verified = false;
                return Ok(());
            }
            self.distrust_restored_hooks();
            self.preflight()?;
            if !Self::enabled()? {
                bail!("PF protection was disabled outside Northstar");
            }
            let actual = pfctl(&["-a", ANCHOR, "-sr"], None)?;
            if Some(&actual) != self.journal.rules.as_ref() || !actual.contains("northstar-lock") {
                bail!("Northstar's firewall rules changed outside the service");
            }
            if !self.states_evicted {
                bail!("Existing direct connections have not been closed");
            }
            self.verified = true;
            Ok(())
        })();
        if let Err(error) = &result {
            self.verified = false;
            self.error = Some(error.to_string());
        }
        result
    }
    /// Explicit user action only. Empty our anchor before releasing our own
    /// reference; other PF users' rules and enable references remain untouched.
    pub fn release(&mut self) -> Result<()> {
        pfctl(&["-a", ANCHOR, "-f", "-"], Some(""))?;
        self.verified = false;
        self.states_evicted = false;
        self.journal.rules = None;
        if let Some(token) = self.journal.token.take() {
            let references = pfctl(&["-s", "References"], None)?;
            if references
                .split(|c: char| !c.is_ascii_digit())
                .any(|value| value == token)
            {
                if let Err(error) = pfctl(&["-X", &token], None) {
                    self.journal.token = Some(token);
                    self.save()?;
                    return Err(error);
                }
            }
        }
        self.journal.policy = None;
        self.save()?;
        self.inactive_confirmed = true;
        Ok(())
    }
    pub fn status(&self) -> FirewallStatus {
        FirewallStatus {
            mode: self
                .journal
                .policy
                .as_ref()
                .map(|p| p.mode)
                .unwrap_or_default(),
            configured: self
                .journal
                .policy
                .as_ref()
                .is_some_and(|p| p.mode != KillSwitchMode::Off),
            active: self.verified,
            error: self.error.clone(),
        }
    }
}

#[cfg(test)]
#[path = "firewall_vm_tests.rs"]
mod vm_tests;

#[cfg(test)]
#[path = "firewall_tests.rs"]
mod tests;
