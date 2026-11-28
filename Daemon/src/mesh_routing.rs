//! Default-route lease for using a Meshnet peer as an exit node.
//!
//! This lease owns no interface or Meshnet addresses. It is deliberately separate
//! from Network's CGNAT routes and `.nord` resolver. Engine must keep kill-switch
//! intent active until this lease is cleared, and stop/revoke the libtelio exit
//! separately. Ordinary VPN and Meshnet exit routing are mutually exclusive.

use crate::store::Store;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    net::IpAddr,
    os::unix::fs::MetadataExt,
    process::{Command, Stdio},
};

const JOURNAL: &str = "network-mesh-exit.json";
const DNS_KEY: &str = "State:/Network/Service/dev.northstar.mesh-exit/DNS";
const SPLITS: [&str; 4] = ["0.0.0.0/1", "128.0.0.0/1", "::/1", "8000::/1"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    destination: String,
    interface: String,
    gateway: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lease {
    #[serde(default)]
    routes: Vec<Route>,
    #[serde(default)]
    interface: String,
    // Shared rows may describe borrowed routes; never reinterpret them as
    // legacy exclusive ownership during recovery.
    #[serde(default)]
    physical_shared: bool,
}

pub struct ExitRouting {
    lease: Lease,
}
impl Lease {
    fn legacy_owned_routes(&self)->impl Iterator<Item=&Route>{
        self.routes.iter().filter(|route|!self.physical_shared && route.gateway.is_some())
    }
}

#[derive(Clone)]
struct Gateway {
    address: String,
    interface: String,
}

fn field<'a>(output: &'a str, name: &str) -> Option<&'a str> {
    output
        .lines()
        .filter_map(|line| line.trim().split_once(':'))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.trim())
}

fn run(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .context("Cannot run macOS Meshnet routing tool")?;
    if !output.status.success() {
        // Never return transport destinations or tool output to GUI/logs.
        bail!("A macOS Meshnet routing operation failed");
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn dns(script: &str) -> Result<()> {
    let mut process = Command::new("/usr/sbin/scutil")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    process
        .stdin
        .take()
        .context("Cannot open DNS configuration input")?
        .write_all(script.as_bytes())?;
    if !process.wait()?.success() {
        bail!("Cannot configure Meshnet exit DNS");
    }
    Ok(())
}

fn valid_interface(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 16
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

fn valid_tunnel(name: &str) -> bool {
    name.strip_prefix("utun")
        .is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn gateway_address(value: &str) -> Option<IpAddr> {
    let (address, zone) = value
        .split_once('%')
        .map_or((value, None), |(a, z)| (a, Some(z)));
    if zone.is_some_and(|z| !valid_interface(z)) {
        return None;
    }
    address.parse().ok()
}

impl Route {
    fn family(&self) -> &'static str {
        if self.destination.contains(':') {
            "-inet6"
        } else {
            "-inet"
        }
    }

    fn valid(&self) -> bool {
        if !valid_interface(&self.interface) {
            return false;
        }
        match &self.gateway {
            Some(gateway) => self.destination.parse::<IpAddr>().is_ok_and(|ip| {
                gateway_address(gateway).is_some_and(|gw| ip.is_ipv4() == gw.is_ipv4())
                    && !self.interface.starts_with("utun")
            }),
            None => SPLITS.contains(&self.destination.as_str()) && valid_tunnel(&self.interface),
        }
    }

    fn command(&self, operation: &str) -> Vec<String> {
        let mut args = vec!["-n".into(), operation.into(), self.family().into()];
        args.push(
            if self.gateway.is_some() {
                "-host"
            } else {
                "-net"
            }
            .into(),
        );
        args.push(self.destination.clone());
        if let Some(gateway) = &self.gateway {
            args.push(gateway.clone());
        } else {
            args.extend(["-interface".into(), self.interface.clone()]);
        }
        args
    }

    fn physical(&self) -> Option<crate::network::Gateway> {
        self.gateway
            .as_ref()
            .map(|gateway| crate::network::Gateway {
                address: gateway.clone(),
                interface: self.interface.clone(),
            })
    }

    fn owned_in_kernel(&self) -> Result<bool> {
        if let Some(physical) = self.physical() {
            crate::network::owned_static_endpoint(self.destination.parse()?, &physical)
        } else {
            Ok(self.matches(&self.lookup()?))
        }
    }

    fn lookup(&self) -> Result<String> {
        run(
            "/sbin/route",
            &["-n", "get", self.family(), &self.destination],
        )
    }

    /// A longest-prefix route lookup is insufficient ownership evidence. Require
    /// the exact network/mask, interface, and gateway before deleting a lease.
    fn matches(&self, output: &str) -> bool {
        if field(output, "interface") != Some(self.interface.as_str()) {
            return false;
        }
        if let Some(gateway) = &self.gateway {
            return self.destination.parse::<IpAddr>().is_ok_and(|endpoint| {
                crate::network::stable_endpoint_route(
                    output,
                    endpoint,
                    &crate::network::Gateway {
                        address: gateway.clone(),
                        interface: self.interface.clone(),
                    },
                )
            });
        }
        let (network, _) = self
            .destination
            .split_once('/')
            .expect("validated split route");
        let expected_mask = if self.destination.contains(':') {
            "8000::"
        } else {
            "128.0.0.0"
        };
        let destination = field(output, "destination");
        let zero = network == "0.0.0.0" || network == "::";
        (destination == Some(network) || (zero && destination == Some("default")))
            && field(output, "mask") == Some(expected_mask)
    }

    fn already_physical(&self, output: &str) -> bool {
        // Only directly connected prefixes/neighbor entries are durable without
        // our host route. A remote gateway's WASCLONED cache is not a LAN path.
        if self.gateway.is_none() || field(output, "interface") != Some(self.interface.as_str()) {
            return false;
        }
        // Native route(8) omits AF_LINK gateways entirely unless GATEWAY
        // is set. Flags, interface and a connected prefix/LLINFO host provide
        // the proof; MAC/index spelling is neither necessary nor reliable.
        let Some(flags) = field(output, "flags")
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
                && field(output, "destination") == Some(self.destination.as_str());
        }
        let Some(destination) = field(output, "destination") else {
            return false;
        };
        let Some(mask) = field(output, "mask") else {
            return false;
        };
        let Ok(endpoint) = self.destination.parse::<IpAddr>() else {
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
}

fn physical_gateway(ipv6: bool) -> Result<Gateway> {
    let output = run(
        "/sbin/route",
        &[
            "-n",
            "get",
            if ipv6 { "-inet6" } else { "-inet" },
            "default",
        ],
    )?;
    let interface = field(&output, "interface").context("No physical default interface")?;
    let address = field(&output, "gateway").context("No physical default gateway")?;
    if !valid_interface(interface)
        || interface.starts_with("utun")
        || !gateway_address(address).is_some_and(|a| a.is_ipv6() == ipv6)
    {
        bail!("Another VPN owns the default route, or no physical gateway is available");
    }
    Ok(Gateway {
        address: address.into(),
        interface: interface.into(),
    })
}

impl ExitRouting {
    pub fn recover(store: &Store) -> Result<Self> {
        let path = store.directory.join(JOURNAL);
        let mut lease = if path.exists() {
            let metadata = fs::symlink_metadata(&path)?;
            if !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0
                || metadata.len() > 256 * 1024
            {
                bail!("Unsafe Meshnet route recovery journal");
            }
            serde_json::from_slice::<Lease>(&fs::read(path)?)
                .context("Invalid Meshnet route recovery journal")?
        } else {
            Lease::default()
        };
        if lease.routes.len() > 1028 || lease.routes.iter().any(|route| !route.valid()) {
            bail!("Invalid Meshnet route recovery journal");
        }
        // A crashed process closed its utun. A reused utun name can belong to a
        // different VPN: never delete interface routes on journal recovery.
        lease.routes.retain(|route| route.gateway.is_some());
        lease.interface.clear();
        crate::physical_routes::recover(store)?;
        for route in lease.legacy_owned_routes() {
            if let Some(gateway)=route.physical() {
                crate::physical_routes::adopt_legacy(store,"mesh-exit",route.destination.parse()?,&gateway)?;
            }
        }
        lease.physical_shared=true;
        let mut routing = Self { lease };
        routing.clear(store)?;
        Ok(routing)
    }

    pub fn interface(&self) -> Option<&str> {
        if self.lease.interface.is_empty() {
            None
        } else {
            Some(&self.lease.interface)
        }
    }

    fn save(&self, store: &Store) -> Result<()> {
        store.write(JOURNAL, &serde_json::to_vec(&self.lease)?)
    }

    fn add(&mut self, route: Route, store: &Store) -> Result<()> {
        if let Some(gateway)=route.physical() {
            crate::physical_routes::acquire(store,"mesh-exit",route.destination.parse()?,&gateway)?;
            if !self.lease.routes.contains(&route) {self.lease.routes.push(route);}
            return self.save(store);
        }
        if self.lease.routes.contains(&route) {
            if route.owned_in_kernel()? {
                return Ok(());
            }
            // A failed earlier update or a network change can remove a route
            // that is still journalled. Do not mistake intent for kernel state.
            self.lease.routes.retain(|r| r != &route);
            self.save(store)?;
        }
        if let Ok(existing) = route.lookup() {
            if route.already_physical(&existing) {
                return Ok(());
            }
            if let Some(gateway) = &route.gateway {
                let endpoint = route.destination.parse::<IpAddr>()?;
                if crate::network::endpoint_route(
                    &existing,
                    endpoint,
                    &crate::network::Gateway {
                        address: gateway.clone(),
                        interface: route.interface.clone(),
                    },
                )? == crate::network::EndpointRoute::Borrow
                {
                    return Ok(());
                }
            } else if route.matches(&existing) {
                return Ok(());
            } else if field(&existing, "destination") == Some(route.destination.as_str()) {
                bail!("An existing route conflicts with Meshnet exit routing");
            }
        }
        let args = route.command("add");
        let refs: Vec<_> = args.iter().map(String::as_str).collect();
        run("/sbin/route", &refs)?;
        // Only tunnel interface routes reach this path. Physical host-route
        // ownership and pending-intent recovery live in the shared registry.
        self.lease.routes.push(route.clone());
        self.save(store)?;
        Ok(())
    }

    /// Configure only after libtelio has accepted the exit peer. The caller must
    /// include all bootstrap, DERP/STUN and observed direct transport endpoints.
    /// PF remains responsible for restricting who can use these physical routes.
    pub fn configure(
        &mut self,
        interface: &str,
        transport_ips: &[IpAddr],
        custom_dns: &[IpAddr],
        store: &Store,
    ) -> Result<()> {
        if !valid_tunnel(interface) {
            bail!("Invalid Meshnet exit interface");
        }
        crate::store::NetworkPreferences::validate_dns(custom_dns)?;
        validate_transports(transport_ips)?;
        if self.interface().is_some() {
            bail!("Meshnet exit routes are already configured");
        }
        if !self.lease.routes.is_empty() {
            bail!("Meshnet route recovery must finish before connecting");
        }
        // Do not borrow another product's split default even if its routing
        // table leaves the ordinary physical default intact.
        for destination in ["1.1.1.1", "200.1.1.1", "2001:4860:4860::8888"] {
            if let Ok(output) = run("/sbin/route", &["-n", "get", destination]) {
                if field(&output, "interface")
                    .is_some_and(|i| i.starts_with("utun") && i != interface)
                {
                    bail!("Disconnect the other VPN before using a Meshnet exit device");
                }
            }
        }
        self.lease.interface = interface.into();
        self.save(store)?;
        let result = (|| {
            self.update_transports_inner(transport_ips, store, true)?;
            for destination in SPLITS {
                self.add(
                    Route {
                        destination: destination.into(),
                        interface: interface.into(),
                        gateway: None,
                    },
                    store,
                )?;
            }
            self.update_transports(transport_ips, store)?;
            let servers = if custom_dns.is_empty() {
                "103.86.96.100 103.86.99.100".into()
            } else {
                custom_dns
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            dns(&format!("d.init\nd.add ServerAddresses * {servers}\nd.add SupplementalMatchDomains * \"\"\nd.add SupplementalMatchOrders * 0\nd.add SearchOrder # 1\nset {DNS_KEY}\nquit\n"))?;
            run("/usr/bin/dscacheutil", &["-flushcache"])?;
            Ok(())
        })();
        if let Err(error) = result {
            if self.clear(store).is_err() {
                bail!("Meshnet exit setup failed and some routes still need cleanup; keep network protection enabled");
            }
            return Err(error);
        }
        Ok(())
    }

    /// Add new bypasses before removing old ones. DNS and split defaults remain
    /// in place, avoiding a direct-internet window during endpoint updates.
    pub fn update_transports(&mut self, transport_ips: &[IpAddr], store: &Store) -> Result<()> {
        self.update_transports_inner(transport_ips, store, false)
    }

    fn update_transports_inner(
        &mut self,
        transport_ips: &[IpAddr],
        store: &Store,
        before_splits: bool,
    ) -> Result<()> {
        if self.interface().is_none() {
            bail!("Meshnet exit routing is not configured");
        }
        validate_transports(transport_ips)?;
        let want: BTreeSet<_> = transport_ips.iter().copied().collect();
        let mut gateways = (None, None);
        let mut wanted_routes = vec![];
        for ip in &want {
            let gateway = if ip.is_ipv4() {
                &mut gateways.0
            } else {
                &mut gateways.1
            };
            if gateway.is_none() {
                *gateway = Some(physical_gateway(ip.is_ipv6())?);
            }
            let gateway = gateway.as_ref().expect("gateway just loaded");
            wanted_routes.push(Route {
                destination: ip.to_string(),
                interface: gateway.interface.clone(),
                gateway: Some(gateway.address.clone()),
            });
        }
        // Validate the whole plan before adding anything. Existing owned routes
        // to a changed physical gateway must be replaced while PF blocks bypass.
        let stale: Vec<_> = self
            .lease
            .routes
            .iter()
            .filter(|r| r.gateway.is_some() && !wanted_routes.contains(r))
            .cloned()
            .collect();
        for route in &stale {
            if wanted_routes
                .iter()
                .any(|r| r.destination == route.destination)
            {
                self.remove(route, store)?;
            }
        }
        for route in &wanted_routes {
            self.add(route.clone(), store)?;
        }
        for route in &wanted_routes {
            let output = route.lookup()?;
            let owned_clone_before_splits = if before_splits && self.lease.routes.contains(route) {
                if let Some(physical) = route.physical() {
                    let endpoint = route.destination.parse()?;
                    crate::network::endpoint_ready_before_splits(
                        &output,
                        endpoint,
                        &physical,
                        crate::network::owned_static_endpoint(endpoint, &physical)?,
                    )
                } else {
                    false
                }
            } else {
                false
            };
            if !route.matches(&output)
                && !route.already_physical(&output)
                && !owned_clone_before_splits
            {
                bail!("A Meshnet transport no longer has a verified physical path");
            }
        }
        for route in stale {
            if self.lease.routes.contains(&route) {
                self.remove(&route, store)?;
            }
        }
        Ok(())
    }

    fn remove(&mut self, route: &Route, store: &Store) -> Result<()> {
        if route.gateway.is_some() {
            crate::physical_routes::release(store,"mesh-exit",Some(route.destination.parse()?))?;
            self.lease.routes.retain(|r|r!=route);
            return self.save(store);
        }
        if route.owned_in_kernel()? {
            let args = route.command("delete");
            let refs: Vec<_> = args.iter().map(String::as_str).collect();
            if run("/sbin/route", &refs).is_err() && route.owned_in_kernel()? {
                bail!("Cannot remove a Northstar Meshnet exit route; recovery will retry");
            }
        }
        self.lease.routes.retain(|r| r != route);
        self.save(store)
    }

    pub fn clear(&mut self, store: &Store) -> Result<()> {
        // Keep the journal until each owned deletion is confirmed. Never flush
        // global routes/DNS or addresses belonging to Network/the NordVPN app.
        dns(&format!("remove {DNS_KEY}\nquit\n"))?;
        let mut failure = false;
        for route in self.lease.routes.clone().into_iter().rev() {
            if self.remove(&route, store).is_err() {
                failure = true;
            }
        }
        // Also releases an acquisition whose local lease save was interrupted.
        if crate::physical_routes::release(store,"mesh-exit",None).is_err() {failure=true;}
        if self.lease.routes.is_empty() {
            self.lease.interface.clear();
        }
        self.save(store)?;
        if failure {
            bail!("Some Northstar Meshnet exit routes still need cleanup");
        }
        Ok(())
    }
}

fn validate_transports(ips: &[IpAddr]) -> Result<()> {
    if ips.is_empty() || ips.len() > 1024 {
        bail!("Meshnet exit needs a bounded transport endpoint list");
    }
    if ips.iter().any(|ip| {
        ip.is_unspecified()
            || ip.is_loopback()
            || ip.is_multicast()
            || matches!(ip, IpAddr::V4(a) if a.is_broadcast() || a.octets()[0] == 0
            || (a.octets()[0] == 100 && (64..=127).contains(&a.octets()[1])))
            || matches!(ip, IpAddr::V6(a) if a.segments()[0..3] == [0xfd74, 0x656c, 0x696f])
    }) {
        bail!("Meshnet transport endpoints must be physical unicast addresses");
    }
    Ok(())
}

#[cfg(test)]
#[path = "mesh_routing_tests.rs"]
mod tests;
