//! Shared, exact physical host-route ownership. Borrowed routes are never deleted.
//! All Engine route users share this journal; a release cannot remove another
//! owner's active transport. No library callback invokes these blocking operations.
use crate::{
    network::{self, Gateway},
    store::Store,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    net::IpAddr,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    process::Command,
    sync::{Mutex, OnceLock},
};

const JOURNAL: &str = "physical-routes.json";
const LIMIT: usize = 2048;
const PENDING: &str = "physical-route-pending.json";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    address: IpAddr,
    gateway: Gateway,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    address: IpAddr,
    gateway: Gateway,
    owned: bool,
    owners: BTreeSet<String>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    entries: Vec<Entry>,
}
static SERIAL: Mutex<()> = Mutex::new(());
static RECOVERED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

fn owner_valid(owner: &str) -> bool {
    !owner.is_empty()
        && owner.len() <= 64
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
fn valid_gateway(gateway: &Gateway, address: IpAddr) -> bool {
    let ip = gateway
        .address
        .split('%')
        .next()
        .and_then(|ip| ip.parse::<IpAddr>().ok());
    ip.is_some_and(|ip| ip.is_ipv4() == address.is_ipv4())
        && !gateway.interface.starts_with("utun")
        && !gateway.interface.is_empty()
        && gateway.interface.len() <= 16
        && gateway
            .interface
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}
fn command(args: &[&str]) -> Result<String> {
    let out = Command::new("/sbin/route").args(args).output()?;
    if !out.status.success() {
        bail!("Cannot update a physical transport route");
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
trait Routes {
    fn present(&mut self, address: IpAddr, gateway: &Gateway) -> Result<bool>;
    /// Returns true only when a new route was added, false for a borrowed route.
    fn install(&mut self, address: IpAddr, gateway: &Gateway) -> Result<bool>;
    fn remove(&mut self, address: IpAddr, gateway: &Gateway) -> Result<()>;
}
struct Kernel<'a> {
    store: Option<&'a Store>,
}
impl Routes for Kernel<'_> {
    fn present(&mut self, address: IpAddr, gateway: &Gateway) -> Result<bool> {
        network::owned_static_endpoint(address, gateway)
    }
    fn install(&mut self, address: IpAddr, gateway: &Gateway) -> Result<bool> {
        if self.present(address, gateway)? {
            return Ok(false);
        }
        let family = if address.is_ipv4() { "-inet" } else { "-inet6" };
        // The scoped query inspects the physical fallback even while our split
        // defaults are active. A failed/unknown query never grants readiness.
        let text = command(&[
            "-n",
            "get",
            family,
            "-ifscope",
            &gateway.interface,
            &address.to_string(),
        ])?;
        if network::directly_connected(&text, address, &gateway.interface) {
            return Ok(false);
        }
        if network::endpoint_route(&text, address, gateway)? == network::EndpointRoute::Borrow {
            return Ok(false);
        }
        // RTM_ADD refuses a foreign/admin exact route. Never use change/delete
        // to obtain a candidate path, including when the inspected cache races.
        let store = self
            .store
            .context("Physical route intent needs a recovery store")?;
        store.write(
            PENDING,
            &serde_json::to_vec(&Pending {
                address,
                gateway: gateway.clone(),
            })?,
        )?;
        if command(&[
            "-n",
            "add",
            family,
            "-host",
            &address.to_string(),
            &gateway.address,
        ])
        .is_err()
        {
            // This add failed and cannot establish ownership of a racing route.
            fs::remove_file(store.directory.join(PENDING))?;
            bail!("Cannot install a physical transport route");
        }
        Ok(true)
    }
    fn remove(&mut self, address: IpAddr, gateway: &Gateway) -> Result<()> {
        if !self.present(address, gateway)? {
            return Ok(());
        }
        let family = if address.is_ipv4() { "-inet" } else { "-inet6" };
        let result = command(&[
            "-n",
            "delete",
            family,
            "-host",
            &address.to_string(),
            &gateway.address,
        ]);
        if result.is_err() && self.present(address, gateway)? {
            bail!("Physical route cleanup will retry");
        }
        Ok(())
    }
}
impl Registry {
    fn load(store: &Store) -> Result<Self> {
        let path = store.directory.join(JOURNAL);
        if !path.exists() {
            return Ok(Self::default());
        }
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || meta.len() > 1024 * 1024
        {
            bail!("Unsafe physical route recovery journal");
        }
        let registry: Self = serde_json::from_slice(&fs::read(path)?)
            .context("Invalid physical route recovery journal")?;
        if registry.entries.len() > LIMIT
            || registry.entries.iter().map(|e|e.address).collect::<HashSet<_>>().len()!=registry.entries.len()
            || registry.entries.iter().any(|e| {
                !valid_gateway(&e.gateway, e.address)
                    || e.owners.is_empty()
                    || e.owners.len() > 128
                    || e.owners.iter().any(|s| !owner_valid(s))
            })
        {
            bail!("Invalid physical route recovery entries");
        }
        Ok(registry)
    }
    fn save(&self, store: &Store) -> Result<()> {
        store.write(JOURNAL, &serde_json::to_vec(self)?)
    }
    fn acquire(
        &mut self,
        owner: &str,
        address: IpAddr,
        gateway: &Gateway,
        routes: &mut impl Routes,
    ) -> Result<()> {
        if !owner_valid(owner) || !valid_gateway(gateway, address) {
            bail!("Invalid physical route request");
        }
        if let Some(entry) = self.entries.iter_mut().find(|e| e.address == address) {
            if entry.gateway != *gateway {
                bail!("Another transport still owns this route on a different path");
            }
            if entry.owned && !routes.present(address, gateway)? {
                bail!("An owned physical route changed outside Northstar");
            }
            if entry.owners.len() >= 128 && !entry.owners.contains(owner) {
                bail!("Too many physical route owners");
            }
            // Borrowed connected/admin routes are verified by install without
            // converting an unexpected replacement into Northstar ownership.
            if !entry.owned && routes.install(address, gateway)? {
                entry.owned = true;
            }
            entry.owners.insert(owner.into());
            return Ok(());
        }
        if self.entries.len() >= LIMIT {
            bail!("Too many physical transport routes");
        }
        let owned = routes.install(address, gateway)?;
        self.entries.push(Entry {
            address,
            gateway: gateway.clone(),
            owned,
            owners: [owner.into()].into(),
        });
        Ok(())
    }
    fn release(
        &mut self,
        owner: &str,
        address: Option<IpAddr>,
        routes: &mut impl Routes,
    ) -> Result<()> {
        let mut failure = false;
        for entry in &mut self.entries {
            if address.is_some_and(|a| a != entry.address) || !entry.owners.contains(owner) {
                continue;
            }
            if entry.owners.len() > 1 || !entry.owned {
                entry.owners.remove(owner);
                continue;
            }
            match routes.remove(entry.address, &entry.gateway) {
                Ok(()) => {
                    entry.owners.remove(owner);
                }
                Err(_) => failure = true,
            }
        }
        self.entries.retain(|e| !e.owners.is_empty());
        if failure {
            bail!("Some physical transport routes still need cleanup");
        }
        Ok(())
    }
}

fn pending_resolved(pending: &Pending, registry: &Registry, present: bool) -> bool {
    !present
        || registry.entries.iter().any(|entry| {
            entry.address == pending.address
                && entry.gateway == pending.gateway
                && entry.owned
                && !entry.owners.is_empty()
        })
}
fn check_pending(store: &Store, registry: &Registry) -> Result<()> {
    let path = store.directory.join(PENDING);
    if !path.exists() {
        return Ok(());
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.len() > 4096
    {
        bail!("Unsafe pending physical route intent");
    }
    let pending: Pending = serde_json::from_slice(&fs::read(&path)?)?;
    if !valid_gateway(&pending.gateway, pending.address) {
        bail!("Invalid pending physical route intent");
    }
    let present = Kernel { store: None }.present(pending.address, &pending.gateway)?;
    if !pending_resolved(&pending, registry, present) {
        bail!("An unfinished physical route change needs owner inspection; keep network protection on before reconnecting");
    }
    fs::remove_file(path)?;
    Ok(())
}

/// Once per process/store, discard only exact journal-owned stale routes.
pub fn recover(store: &Store) -> Result<()> {
    let _serial = SERIAL.lock().unwrap();
    let mut recovered = RECOVERED.get_or_init(Default::default).lock().unwrap();
    let mut registry = Registry::load(store)?;
    check_pending(store, &registry)?;
    if recovered.contains(&store.directory) {
        return Ok(());
    }
    let owners: BTreeSet<_> = registry
        .entries
        .iter()
        .flat_map(|e| e.owners.iter().cloned())
        .collect();
    let mut failure = false;
    for owner in owners {
        if registry
            .release(&owner, None, &mut Kernel { store: None })
            .is_err()
        {
            failure = true;
        }
    }
    registry.save(store)?;
    if failure {
        bail!("Physical transport recovery needs another retry");
    }
    recovered.insert(store.directory.clone());
    Ok(())
}
pub fn acquire(store: &Store, owner: &str, address: IpAddr, gateway: &Gateway) -> Result<()> {
    recover(store)?;
    let _serial = SERIAL.lock().unwrap();
    let mut registry = Registry::load(store)?;
    let result = registry.acquire(owner, address, gateway, &mut Kernel { store: Some(store) });
    // RTM_ADD follows a durable pending intent; commit ownership before clearing
    // that intent. A crash between these steps remains detectable and ambiguous
    // ownership stops setup instead of deleting a possibly foreign route.
    if let Err(error) = registry.save(store) {
        // The successful RTM_ADD is known in this process. Roll back only its
        // exact tuple; an interrupted/ambiguous rollback retains pending intent.
        if store.directory.join(PENDING).exists()
            && (Kernel { store: None }).remove(address, gateway).is_ok()
        {
            let _ = fs::remove_file(store.directory.join(PENDING));
        }
        return Err(error);
    }
    if store.directory.join(PENDING).exists() {
        fs::remove_file(store.directory.join(PENDING))?;
    }
    result?;
    verify(address, gateway)
}
pub fn release(store: &Store, owner: &str, address: Option<IpAddr>) -> Result<()> {
    recover(store)?;
    let _serial = SERIAL.lock().unwrap();
    let mut registry = Registry::load(store)?;
    let result = registry.release(owner, address, &mut Kernel { store: None });
    registry.save(store)?;
    result
}
pub fn verify(address: IpAddr, gateway: &Gateway) -> Result<()> {
    if (Kernel { store: None }).present(address, gateway)? {
        return Ok(());
    }
    let family = if address.is_ipv4() { "-inet" } else { "-inet6" };
    let text = command(&["-n", "get", family, &address.to_string()])?;
    if network::directly_connected(&text, address, &gateway.interface) {
        return Ok(());
    }
    bail!("Physical transport route is no longer verified")
}
/// Only legacy rows whose exact static gateway/interface still match may be
/// transferred to shared ownership. A replacement is preserved unchanged.
pub fn adopt_legacy(
    store: &Store,
    owner: &str,
    address: IpAddr,
    gateway: &Gateway,
) -> Result<bool> {
    recover(store)?;
    let _serial = SERIAL.lock().unwrap();
    if !(Kernel { store: None }).present(address, gateway)? {
        return Ok(false);
    }
    let mut registry = Registry::load(store)?;
    if let Some(entry) = registry.entries.iter_mut().find(|e| e.address == address) {
        if entry.gateway != *gateway {
            bail!("Legacy physical route conflicts with another owner");
        }
        entry.owners.insert(owner.into());
    } else {
        if registry.entries.len() >= LIMIT || !owner_valid(owner) {
            bail!("Invalid legacy route ownership");
        }
        registry.entries.push(Entry {
            address,
            gateway: gateway.clone(),
            owned: true,
            owners: [owner.into()].into(),
        });
    }
    registry.save(store)?;
    Ok(true)
}

#[cfg(test)]
#[path = "physical_routes_vm_tests.rs"]
mod vm_tests;
#[cfg(test)]
#[path = "physical_routes_tests.rs"]
mod tests;
