use crate::store::Store;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    net::IpAddr,
    process::{Command, Stdio},
};

#[derive(Clone, Default, Serialize, Deserialize)]
struct Lease {
    routes: Vec<Vec<String>>,
    addresses: Vec<String>,
    interface: String,
    #[serde(default)]
    physical_interface: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gateway {
    pub address: String,
    pub interface: String,
}
pub struct Network {
    lease: Lease,
    kind: &'static str,
    dns_servers: Vec<IpAddr>,
    post_quantum: bool,
}

/// `clear` recognizes these routes by the leading `-ifscope`.
fn probe_route(gateway: &Gateway, address: IpAddr) -> Vec<String> {
    vec![
        "-ifscope".into(),
        gateway.interface.clone(),
        "-host".into(),
        address.to_string(),
        gateway.address.clone(),
    ]
}

/// Delete a recorded probe route if it still exists; false means retry later.
fn remove_probe_route(args: &[String]) -> bool {
    let [_, interface, _, address, gateway] = args else {
        return false;
    };
    let Ok(address) = address.parse::<IpAddr>() else {
        return false;
    };
    let gateway = Gateway {
        address: gateway.clone(),
        interface: interface.clone(),
    };
    let exists = || static_host_route(address, &gateway, true);
    // The routes of a removed interface went with it.
    let interface_gone = std::ffi::CString::new(interface.as_str())
        .is_ok_and(|name| unsafe { libc::if_nametoindex(name.as_ptr()) } == 0);
    if interface_gone {
        return true;
    }
    // Delete nothing that the kernel's table does not prove to be this route.
    match exists() {
        Ok(true) => {}
        Ok(false) => return true,
        Err(_) => return false,
    }
    let mut command = vec!["-n", "delete"];
    command.extend(args.iter().map(String::as_str));
    let _ = run("/sbin/route", &command);
    matches!(exists(), Ok(false))
}

fn run(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .context("Cannot execute macOS networking tool")?;
    if !out.status.success() {
        bail!(
            "macOS networking operation failed: {} {}",
            program,
            args.join(" ")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}
fn field(output: &str, name: &str) -> Option<String> {
    output
        .lines()
        .filter_map(|line| line.trim().split_once(':'))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.trim().to_string())
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EndpointRoute {
    Add,
    Borrow,
}

pub(crate) fn endpoint_route(
    output: &str,
    endpoint: IpAddr,
    physical: &Gateway,
) -> Result<EndpointRoute> {
    if field(output, "interface").as_deref() != Some(&physical.interface) {
        bail!("The VPN endpoint uses a conflicting network interface");
    }
    let flags = field(output, "flags").context("Cannot verify an existing VPN endpoint route")?;
    let flags = flags
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .context("Cannot verify an existing VPN endpoint route")?;
    let flags: Vec<_> = flags.split(',').collect();
    if !flags.contains(&"UP")
        || flags.iter().any(|f| {
            !matches!(
                *f,
                "UP" | "HOST"
                    | "GATEWAY"
                    | "DONE"
                    | "STATIC"
                    | "WASCLONED"
                    | "IFSCOPE"
                    | "IFREF"
                    | "GLOBAL"
                    | "CLONING"
                    | "PRCLONING"
            )
        })
    {
        bail!("An existing VPN endpoint route has unsupported flags");
    }
    if field(output, "gateway").as_deref() != Some(&physical.address) {
        bail!("The VPN endpoint uses a conflicting physical gateway");
    }
    if field(output, "destination").as_deref() != Some(&endpoint.to_string()) {
        if flags.contains(&"STATIC") && !flags.contains(&"HOST") && !flags.contains(&"WASCLONED") {
            return Ok(EndpointRoute::Add);
        }
        bail!("The VPN endpoint has no verified physical fallback route");
    }
    if !flags.contains(&"HOST") {
        bail!("An existing VPN endpoint route is not a verified host route");
    }
    match (flags.contains(&"STATIC"), flags.contains(&"WASCLONED")) {
        (true, false) => Ok(EndpointRoute::Borrow),
        // An exact cache entry from a completed handshake is not a durable
        // bypass: Darwin rt_fixchange removes matching protocol clones when
        // /1 routes are inserted. Ordinary RTM_ADD safely replaces only clones;
        // it refuses a racing administrative route instead of overwriting it.
        (false, true) => Ok(EndpointRoute::Add),
        _ => bail!("An existing VPN endpoint route cannot be safely borrowed"),
    }
}

pub(crate) fn stable_endpoint_route(output: &str, endpoint: IpAddr, physical: &Gateway) -> bool {
    endpoint_route(output, endpoint, physical).is_ok_and(|kind| kind == EndpointRoute::Borrow)
}

pub(crate) fn endpoint_ready_before_splits(
    output: &str,
    endpoint: IpAddr,
    physical: &Gateway,
    owned_static: bool,
) -> bool {
    stable_endpoint_route(output, endpoint, physical)
        || (owned_static
            && field(output, "destination").as_deref() == Some(&endpoint.to_string())
            && field(output, "flags").is_some_and(|flags| flags.contains("WASCLONED"))
            && endpoint_route(output, endpoint, physical)
                .is_ok_and(|kind| kind == EndpointRoute::Add))
}

pub(crate) fn directly_connected(output: &str, endpoint: IpAddr, interface: &str) -> bool {
    // Only directly connected prefixes/neighbor entries are durable without
    // our host route. A remote gateway's WASCLONED cache is not a LAN path.
    if field(output, "interface").as_deref() != Some(interface) {
        return false;
    }
    // Native route(8) omits AF_LINK gateways entirely unless GATEWAY
    // is set. Flags, interface and a connected prefix/LLINFO host provide
    // the proof; MAC/index spelling is neither necessary nor reliable.
    let raw_flags = field(output, "flags");
    let Some(flags) = raw_flags
        .as_deref()
        .and_then(|f| f.strip_prefix('<'))
        .and_then(|f| f.strip_suffix('>'))
    else {
        return false;
    };
    let flags: Vec<_> = flags.split(',').collect();
    if !flags.contains(&"UP")
        || flags.iter().any(|f| {
            !matches!(
                *f,
                "UP" | "HOST"
                    | "DONE"
                    | "STATIC"
                    | "WASCLONED"
                    | "LLINFO"
                    | "IFSCOPE"
                    | "IFREF"
                    | "CLONING"
                    | "PRCLONING"
                    | "ROUTER"
            )
        })
    {
        return false;
    }
    if flags.contains(&"HOST") {
        return flags.contains(&"LLINFO")
            && field(output, "destination").as_deref() == Some(&endpoint.to_string());
    }
    let Some(destination) = field(output, "destination") else {
        return false;
    };
    let Some(mask) = field(output, "mask") else {
        return false;
    };
    match endpoint {
        IpAddr::V4(ip) => {
            // route(8) can abbreviate a network as 192.168.64.
            let mut network = destination.to_string();
            while network.split('.').count() < 4 {
                network.push_str(".0");
            }
            let (Ok(network), Ok(mask)) = (
                network.parse::<std::net::Ipv4Addr>(),
                mask.parse::<std::net::Ipv4Addr>(),
            ) else {
                return false;
            };
            let mask = u32::from(mask);
            let prefix = mask.leading_ones();
            prefix > 1
                && mask == u32::MAX << (32 - prefix)
                && u32::from(ip) & mask == u32::from(network)
        }
        IpAddr::V6(ip) => {
            let (Ok(network), Ok(mask)) = (
                destination.parse::<std::net::Ipv6Addr>(),
                mask.parse::<std::net::Ipv6Addr>(),
            ) else {
                return false;
            };
            let mask = u128::from(mask);
            let prefix = mask.leading_ones();
            prefix > 1
                && mask == u128::MAX << (128 - prefix)
                && u128::from(ip) & mask == u128::from(network)
        }
    }
}

// route get prefers an interface-scoped cache over an unscoped static host
// route with the same prefix. Read the kernel's static table for ownership;
// never infer absence from whichever scoped route an ordinary lookup selects.
pub(crate) fn owned_static_endpoint(endpoint: IpAddr, physical: &Gateway) -> Result<bool> {
    static_host_route(endpoint, physical, false)
}
/// `scoped` looks for a route that only sockets bound to the interface use.
fn static_host_route(endpoint: IpAddr, physical: &Gateway, scoped: bool) -> Result<bool> {
    let name = std::ffi::CString::new(physical.interface.as_str())?;
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        bail!("Cannot verify the physical route interface");
    }
    let mut mib = [
        libc::CTL_NET,
        libc::PF_ROUTE,
        0,
        if endpoint.is_ipv4() {
            libc::AF_INET
        } else {
            libc::AF_INET6
        },
        libc::NET_RT_FLAGS,
        libc::RTF_STATIC,
    ];
    for _ in 0..3 {
        let mut size = 0;
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as _,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || size > 4 * 1024 * 1024
        {
            bail!("Cannot inspect the bounded macOS static route table");
        }
        let mut bytes = vec![0u8; size];
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as _,
                bytes.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } == 0
        {
            bytes.truncate(size);
            return static_endpoint_in_table(&bytes, endpoint, physical, index, scoped);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) {
            break;
        }
    }
    bail!("Cannot inspect the macOS static route table")
}

fn static_endpoint_in_table(
    bytes: &[u8],
    endpoint: IpAddr,
    physical: &Gateway,
    index: u32,
    scoped: bool,
) -> Result<bool> {
    let (gateway, zone) = physical
        .address
        .split_once('%')
        .map_or((physical.address.as_str(), None), |(ip, zone)| {
            (ip, Some(zone))
        });
    let gateway: IpAddr = gateway.parse()?;
    if zone.is_some_and(|zone| {
        !gateway.is_ipv6()
            || (zone != physical.interface && zone.parse::<u32>().ok() != Some(index))
    }) {
        bail!("The physical gateway zone does not match its interface");
    }
    let mut rest = bytes;
    let mut found = false;
    while !rest.is_empty() {
        let header_len = std::mem::size_of::<libc::rt_msghdr>();
        if rest.len() < header_len {
            bail!("Truncated macOS route header");
        }
        let header = unsafe { std::ptr::read_unaligned(rest.as_ptr().cast::<libc::rt_msghdr>()) };
        let length = header.rtm_msglen as usize;
        if length < header_len
            || length > rest.len()
            || header.rtm_version != libc::RTM_VERSION as u8
            || header.rtm_type != libc::RTM_GET as u8
            || header.rtm_errno != 0
            || header.rtm_addrs & !0xff != 0
        {
            bail!("Unsupported macOS static route message");
        }
        let mut addrs = &rest[header_len..length];
        let mut destination = None;
        let mut route_gateway = None;
        for slot in 0..libc::RTAX_MAX {
            if header.rtm_addrs & (1 << slot) == 0 {
                continue;
            }
            if addrs.len() < 2 {
                bail!("Truncated macOS route address");
            }
            let len = addrs[0] as usize;
            // Darwin routing sockets align sockaddr payloads to uint32_t.
            let padded = (len.max(1) + 3) & !3;
            if len > addrs.len() || padded > addrs.len() {
                bail!("Invalid macOS route address size");
            }
            if slot <= 1
                && ((addrs[1] as i32 == libc::AF_INET && len < 16)
                    || (addrs[1] as i32 == libc::AF_INET6 && len < 28))
            {
                bail!("Truncated macOS route IP address");
            }
            let ip = match addrs[1] as i32 {
                libc::AF_INET if len >= 16 => {
                    Some(IpAddr::from(<[u8; 4]>::try_from(&addrs[4..8])?))
                }
                libc::AF_INET6 if len >= 28 => {
                    let mut octets = <[u8; 16]>::try_from(&addrs[8..24])?;
                    let scope = u32::from_ne_bytes(<[u8; 4]>::try_from(&addrs[24..28])?);
                    let link_local = octets[0] == 0xfe && octets[1] & 0xc0 == 0x80;
                    let embedded = u16::from_be_bytes([octets[2], octets[3]]) as u32;
                    let route_index = header.rtm_index as u32;
                    if link_local {
                        if (embedded != 0 && embedded != route_index)
                            || (scope != 0 && scope != route_index)
                        {
                            None
                        } else {
                            // Darwin may carry the link-local zone in the
                            // KAME address word, sin6_scope_id, or both.
                            octets[2..4].fill(0);
                            Some(IpAddr::from(octets))
                        }
                    } else if scope == 0 {
                        Some(IpAddr::from(octets))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if slot == 0 {
                destination = ip;
            }
            if slot == 1 {
                route_gateway = ip;
            }
            addrs = &addrs[padded..];
        }
        if addrs.iter().any(|byte| *byte != 0) {
            bail!("Unsupported macOS route address payload");
        }
        let mut required = libc::RTF_UP | libc::RTF_HOST | libc::RTF_GATEWAY | libc::RTF_STATIC;
        if scoped {
            required |= libc::RTF_IFSCOPE;
        }
        let allowed = required | libc::RTF_DONE | libc::RTF_IFREF | libc::RTF_GLOBAL;
        if destination == Some(endpoint)
            && route_gateway == Some(gateway)
            && header.rtm_index as u32 == index
            && header.rtm_flags & required == required
            && header.rtm_flags & !allowed == 0
        {
            found = true;
        }
        rest = &rest[length..];
    }
    Ok(found)
}

fn scutil(script: &str) -> Result<()> {
    let mut child = Command::new("/usr/sbin/scutil")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .context("Cannot open scutil input")?
        .write_all(script.as_bytes())?;
    if !child.wait()?.success() {
        bail!("Cannot configure macOS DNS");
    }
    Ok(())
}
impl Network {
    pub fn recover(store: &Store, kind: &'static str) -> Result<Self> {
        let path = store.directory.join(format!("network-{kind}.json"));
        let mut lease: Lease = if path.exists() {
            serde_json::from_slice(&fs::read(path)?).context("Invalid network recovery journal")?
        } else {
            Lease::default()
        };
        // Kernel-owned utun routes vanish with a crashed process's fd. A reused
        // interface name may now belong to another client, so never touch it here.
        lease
            .routes
            .retain(|args| !args.iter().any(|arg| arg == "-interface"));
        lease.addresses.clear();
        lease.interface.clear();
        let mut network = Self {
            lease,
            kind,
            dns_servers: vec![],
            post_quantum: false,
        };
        network.clear(store)?;
        Ok(network)
    }
    pub fn gateway() -> Result<Gateway> {
        Self::physical_gateway(false)
    }
    pub fn physical_gateway(ipv6: bool) -> Result<Gateway> {
        let out = run("/sbin/route", &["-n", "get", if ipv6 {"-inet6"} else {"-inet"}, "default"])?;
        let address = field(&out, "gateway").context("No default network gateway")?;
        let gateway_ip = address.split('%').next().unwrap_or("")
            .parse::<IpAddr>()
            .context("Default gateway is not an IP address")?;
        if gateway_ip.is_ipv6() != ipv6 {bail!("Default gateway has the wrong address family");}
        let interface = field(&out, "interface").context("No default network interface")?;
        if interface.starts_with("utun") {
            bail!("Another VPN owns the default route. Disconnect it before connecting Northstar");
        }
        Ok(Gateway { address, interface })
    }
    pub fn check_conflicts(own: &[&str], mesh: bool) -> Result<()> {
        for ip in if mesh {
            vec!["1.1.1.1", "100.64.0.1"]
        } else {
            vec!["1.1.1.1"]
        } {
            if let Ok(out) = run("/sbin/route", &["-n", "get", ip]) {
                if let Some(interface) = field(&out, "interface") {
                    if interface.starts_with("utun") && !own.contains(&interface.as_str()) {
                        bail!("Another VPN or Meshnet client is using a conflicting route. Disconnect it first");
                    }
                }
            }
        }
        Ok(())
    }
    fn save(&self, store: &Store) -> Result<()> {
        store.write(
            &format!("network-{}.json", self.kind),
            &serde_json::to_vec(&self.lease)?,
        )
    }
    fn add_route(&mut self, args: Vec<String>, store: &Store) -> Result<()> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut command = vec!["-n", "add"];
        command.extend(refs);
        run("/sbin/route", &command)?;
        self.lease.routes.push(args);
        self.save(store)
    }
    /// Let sockets bound to the physical interface reach these addresses while
    /// the split defaults are installed: macOS finds no route for them
    /// otherwise. The routes are scoped, so ordinary traffic to the same
    /// addresses stays in the tunnel. Best effort: without them a probe fails.
    pub fn add_probe_routes(
        &mut self,
        gateway: &Gateway,
        addresses: impl Iterator<Item = IpAddr>,
        store: &Store,
    ) -> Result<()> {
        for address in addresses.filter(IpAddr::is_ipv4) {
            let args = probe_route(gateway, address);
            // A route that is already there works, and if it is not in the lease
            // it is not ours to delete. An unreadable table proves nothing, so
            // add nothing then either.
            if static_host_route(address, gateway, true).unwrap_or(true) {
                continue;
            }
            // Recorded before it exists, so that a crash cannot leave it behind.
            if !self.lease.routes.contains(&args) {
                self.lease.routes.push(args.clone());
                if let Err(e) = self.save(store) {
                    self.lease.routes.pop();
                    return Err(e);
                }
            }
            let mut command = vec!["-n", "add"];
            command.extend(args.iter().map(String::as_str));
            let _ = run("/sbin/route", &command);
            // route(8) also succeeds when the kernel refuses the route.
            if !static_host_route(address, gateway, true).unwrap_or(true) {
                self.lease.routes.retain(|route| route != &args);
                self.save(store)?;
            }
        }
        Ok(())
    }
    pub fn configure(
        &mut self,
        interface: &str,
        mesh_ips: &[IpAddr],
        endpoint: Option<IpAddr>,
        store: &Store,
    ) -> Result<Gateway> {
        self.configure_inner(interface, mesh_ips, endpoint, store, false)
    }
    pub fn configure_vpn_routes(
        &mut self,
        interface: &str,
        endpoint: IpAddr,
        store: &Store,
    ) -> Result<Gateway> {
        self.configure_inner(interface, &[], Some(endpoint), store, true)
    }
    fn configure_inner(
        &mut self,
        interface: &str,
        mesh_ips: &[IpAddr],
        endpoint: Option<IpAddr>,
        store: &Store,
        routes_only: bool,
    ) -> Result<Gateway> {
        let gateway = Self::gateway()?;
        self.clear(store)?;
        self.lease.interface = interface.into();
        self.lease.physical_interface = gateway.interface.clone();
        self.save(store)?;
        let result = (|| {
            let addresses = if routes_only {
                vec![]
            } else if mesh_ips.is_empty() {
                vec![
                    "10.5.0.2".parse::<IpAddr>()?,
                    "fd74:656c:696f:ffff::2".parse::<IpAddr>()?,
                ]
            } else {
                mesh_ips.to_vec()
            };
            for ip in &addresses {
                let address = ip.to_string();
                if ip.is_ipv4() {
                    run(
                        "/sbin/ifconfig",
                        &[
                            interface,
                            "inet",
                            &address,
                            &address,
                            "netmask",
                            "255.255.255.255",
                            "alias",
                        ],
                    )?;
                } else {
                    run(
                        "/sbin/ifconfig",
                        &[interface, "inet6", &address, "prefixlen", "128", "alias"],
                    )?;
                }
                self.lease.addresses.push(address);
                self.save(store)?;
            }
            if !routes_only {
                run("/sbin/ifconfig", &[interface, "mtu", "1420", "up"])?;
            }
            let route = |network: &str, v6: bool| -> Vec<String> {
                let mut args = vec![];
                if v6 {
                    args.push("-inet6".into());
                }
                args.extend([
                    "-net".into(),
                    network.into(),
                    "-interface".into(),
                    interface.into(),
                ]);
                args
            };
            if !mesh_ips.is_empty() {
                self.add_route(route("100.64.0.0/10", false), store)?;
                self.add_route(route("fd74:656c:696f::/64", true), store)?;
            }
            if let Some(endpoint) = endpoint {
                // Preserve verified static administrative routes, but never
                // borrow a transient protocol-cloned host cache entry.
                crate::physical_routes::acquire(store,&format!("network-{}",self.kind),endpoint,&gateway)?;
                let endpoint_path = run("/sbin/route", &["-n", "get", &endpoint.to_string()])?;
                // Darwin may prefer a physical scoped clone over our newly
                // added unscoped STATIC route until split insertion invalidates
                // that cache. A successful own add permits this physical-only
                // precheck; the post-split check still requires STATIC.
                if !endpoint_ready_before_splits(
                    &endpoint_path,
                    endpoint,
                    &gateway,
                    owned_static_endpoint(endpoint, &gateway)?,
                ) {
                    bail!("The VPN endpoint has no verified static physical route");
                }
                self.add_route(route("0.0.0.0/1", false), store)?;
                self.add_route(route("128.0.0.0/1", false), store)?;
                // Nord's IPv4 exit must not leave an IPv6 bypass on the physical interface.
                self.add_route(route("::/1", true), store)?;
                self.add_route(route("8000::/1", true), store)?;
                let endpoint_path = run("/sbin/route", &["-n", "get", &endpoint.to_string()])?;
                if !stable_endpoint_route(&endpoint_path, endpoint, &gateway) {
                    bail!("The VPN endpoint route changed after installing tunnel routes");
                }
                if self.post_quantum && !routes_only {
                    self.add_route(
                        vec![
                            "-host".into(),
                            "10.5.0.1".into(),
                            "-interface".into(),
                            interface.into(),
                        ],
                        store,
                    )?;
                }
            }
            let domain = if endpoint.is_some() { "\"\"" } else { "nord" };
            let servers = if endpoint.is_some() {
                if self.dns_servers.is_empty() {
                    "103.86.96.100 103.86.99.100".to_string()
                } else {
                    self.dns_servers
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                }
            } else {
                "100.64.0.2".into()
            };
            let key = self.dns_key();
            scutil(&format!("d.init\nd.add ServerAddresses * {servers}\nd.add SupplementalMatchDomains * {domain}\nd.add SupplementalMatchOrders * 0\nd.add SearchOrder # 1\nset {key}\nquit\n"))?;
            run("/usr/bin/dscacheutil", &["-flushcache"])?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = self.clear(store);
            return Err(error);
        }
        Ok(gateway)
    }
    fn dns_key(&self) -> String {
        format!("State:/Network/Service/dev.northstar.{}/DNS", self.kind)
    }
    pub fn set_dns_servers(&mut self, servers: &[IpAddr]) {
        self.dns_servers = servers.to_vec();
    }
    pub fn set_post_quantum(&mut self, enabled: bool) {
        self.post_quantum = enabled;
    }
    pub fn clear(&mut self, store: &Store) -> Result<()> {
        scutil(&format!("remove {}\nquit\n", self.dns_key()))?;
        let mut failed = vec![];
        for args in self.lease.routes.iter().rev() {
            if args.first().map(String::as_str) == Some("-ifscope") {
                if !remove_probe_route(args) {
                    failed.push(args.clone());
                }
                continue;
            }
            let host_gateway = if args.first().map(String::as_str) == Some("-host")
                && !args.iter().any(|s| s == "-interface")
            {
                let Some(endpoint) = args.get(1).and_then(|s| s.parse::<IpAddr>().ok()) else {
                    failed.push(args.clone());
                    continue;
                };
                let Some(address) = args.get(2) else {
                    failed.push(args.clone());
                    continue;
                };
                let physical = if self.lease.physical_interface.is_empty() {
                    // Legacy journals lack an interface. Only use the current
                    // default as proof if its gateway still matches exactly;
                    // otherwise preserve an uncertain route unchanged.
                    match Self::gateway() {
                        Ok(gateway) if &gateway.address == address => gateway,
                        Ok(_) => continue,
                        Err(_) => {
                            failed.push(args.clone());
                            continue;
                        }
                    }
                } else {
                    Gateway {
                        address: address.clone(),
                        interface: self.lease.physical_interface.clone(),
                    }
                };
                match owned_static_endpoint(endpoint, &physical) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => {
                        failed.push(args.clone());
                        continue;
                    }
                }
                // Migrate only verified legacy ownership. Shared active users
                // must survive this individual network lease's cleanup.
                crate::physical_routes::adopt_legacy(store,&format!("network-{}",self.kind),endpoint,&physical)?;
                continue;
            } else {
                None
            };
            let mut command = vec!["-n", "delete"];
            command.extend(args.iter().map(String::as_str));
            // utun routes may already have disappeared when a crashed process closed its fd.
            if run("/sbin/route", &command).is_err() {
                if let Some((endpoint, physical)) = &host_gateway {
                    match owned_static_endpoint(*endpoint, physical) {
                        Ok(false) => {}
                        _ => failed.push(args.clone()),
                    }
                    continue;
                }
                let destination = args
                    .iter()
                    .find(|s| s.parse::<IpAddr>().is_ok() || s.contains('/'));
                if let Some(destination) = destination {
                    if let Ok(out) = run("/sbin/route", &["-n", "get", destination]) {
                        if field(&out, "interface").as_deref() == Some(&self.lease.interface) {
                            failed.push(args.clone());
                        }
                    }
                }
            }
        }
        if !self.lease.interface.is_empty() {
            for ip in &self.lease.addresses {
                let family = if ip.contains(':') { "inet6" } else { "inet" };
                let _ = run(
                    "/sbin/ifconfig",
                    &[&self.lease.interface, family, ip, "-alias"],
                );
            }
        }
        self.lease.routes = failed;
        // Tunnel/split routes are gone before releasing the last physical
        // endpoint reference. Other route owners keep their own bypass alive.
        let physical_result = crate::physical_routes::release(store,&format!("network-{}",self.kind),None);
        self.lease.addresses.clear();
        if self.lease.routes.is_empty() {
            self.lease.physical_interface.clear();
        }
        self.save(store)?;
        physical_result?;
        if !self.lease.routes.is_empty() {
            bail!("Could not remove all Northstar network routes; recovery will retry");
        }
        Ok(())
    }
    pub fn interface_available(index: u16) -> bool {
        let name = std::ffi::CString::new(format!("utun{index}")).expect("constant interface name");
        unsafe { libc::if_nametoindex(name.as_ptr()) == 0 }
    }
    pub fn interface_up(name: &str) -> bool {
        let mut addresses = std::ptr::null_mut();
        unsafe {
            if libc::getifaddrs(&mut addresses) != 0 {
                return false;
            }
            let mut current = addresses;
            let mut up = false;
            while !current.is_null() {
                let interface = &*current;
                if std::ffi::CStr::from_ptr(interface.ifa_name).to_bytes() == name.as_bytes() {
                    up |= interface.ifa_flags & libc::IFF_UP as u32 != 0;
                }
                current = interface.ifa_next;
            }
            libc::freeifaddrs(addresses);
            up
        }
    }
    pub fn route_uses(address: &str, interface: &str) -> bool {
        run("/sbin/route", &["-n", "get", address])
            .ok()
            .and_then(|out| field(&out, "interface"))
            .as_deref()
            == Some(interface)
    }
}

#[cfg(test)]
#[path = "network_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "network_vm_tests.rs"]
mod vm_tests;
