//! Optional convenience recognition of a previously selected local network.
//!
//! A router MAC is observable and spoofable: this does not authenticate a network.
//! Never use a gateway IP alone, and never return raw router identifiers in status.
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    net::Ipv4Addr,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TrustedNetwork {
    pub id: String,
    pub label: String,
}

pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("router-v1:").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

pub fn validate_label(label: &str) -> Result<String> {
    let label = label.trim();
    if label.is_empty() || label.chars().count() > 60 || label.chars().any(char::is_control) {
        bail!("Choose a network name between 1 and 60 characters, without control characters");
    }
    Ok(label.to_owned())
}

pub fn validate(network: &TrustedNetwork) -> Result<()> {
    if !valid_id(&network.id) {
        bail!("Invalid network identifier");
    }
    validate_label(&network.label)?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct Gateway {
    address: Ipv4Addr,
    interface: String,
}

fn physical_interface(interface: &str) -> bool {
    interface.strip_prefix("en").is_some_and(|index| {
        !index.is_empty() && index.len() <= 5 && index.bytes().all(|c| c.is_ascii_digit())
    })
}

fn unique_field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut matches = text.lines().filter_map(|line| {
        let (key, value) = line.trim().split_once(':')?;
        (key == name).then_some(value.trim())
    });
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

fn parse_gateway(text: &str) -> Option<Gateway> {
    if unique_field(text, "destination")? != "default" {
        return None;
    }
    let address: Ipv4Addr = unique_field(text, "gateway")?.parse().ok()?;
    if address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || address.is_broadcast()
        || address.is_link_local()
    {
        return None;
    }
    let interface = unique_field(text, "interface")?;
    if !physical_interface(interface) {
        return None;
    }
    Some(Gateway {
        address,
        interface: interface.to_owned(),
    })
}

fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let groups: Vec<_> = text.split(':').collect();
    if groups.len() != 6 {
        return None;
    }
    let mut bytes = [0; 6];
    for (byte, group) in bytes.iter_mut().zip(groups) {
        if group.is_empty() || group.len() > 2 || !group.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(group, 16).ok()?;
    }
    if bytes == [0; 6] || bytes[0] & 1 != 0 {
        return None;
    }
    Some(bytes)
}

fn parse_neighbor(text: &str, gateway: &Gateway) -> Option<[u8; 6]> {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let words: Vec<_> = line.split_whitespace().collect();
    if words.len() < 6 || words[2] != "at" || words[4] != "on" || words[5] != gateway.interface {
        return None;
    }
    let address: Ipv4Addr = words[1]
        .strip_prefix('(')?
        .strip_suffix(')')?
        .parse()
        .ok()?;
    if address != gateway.address {
        return None;
    }
    parse_mac(words[3])
}

fn identity(gateway: &Gateway, mac: &[u8; 6]) -> TrustedNetwork {
    let mut digest = Sha256::new();
    digest.update(b"northstar-network-recognition-v1\0");
    digest.update(gateway.interface.as_bytes());
    digest.update([0]);
    digest.update(gateway.address.octets());
    digest.update(mac);
    TrustedNetwork {
        id: format!("router-v1:{:x}", digest.finalize()),
        label: "Current network".to_owned(),
    }
}

// Commands are fixed system binaries with bounded output and a shared deadline.
// No DNS lookup, network probe, SSID/location permission or shell is involved.
fn bounded_output(program: &str, args: &[&str], deadline: Instant) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        stdout.take(16_385).read_to_end(&mut output).ok()?;
        (output.len() <= 16_384).then_some(output)
    });
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let output = reader.join().ok()??;
    if !success {
        return None;
    }
    String::from_utf8(output).ok()
}

/// Unknown, missing ARP entries, tunnel defaults and changing networks are untrusted.
/// Callers must only add the returned current identity, not arbitrary client IDs.
pub fn current() -> Option<TrustedNetwork> {
    let deadline = Instant::now() + Duration::from_millis(750);
    let route = bounded_output("/sbin/route", &["-n", "get", "default"], deadline)?;
    let gateway = parse_gateway(&route)?;
    let address = gateway.address.to_string();
    let neighbor = bounded_output("/usr/sbin/arp", &["-n", &address], deadline)?;
    let mac = parse_neighbor(&neighbor, &gateway)?;
    // A network change between reads must not inherit the old network's exception.
    let route = bounded_output("/sbin/route", &["-n", "get", "default"], deadline)?;
    if parse_gateway(&route)? != gateway {
        return None;
    }
    Some(identity(&gateway, &mac))
}

#[cfg(test)]
#[path = "network_trust_tests.rs"]
mod tests;
