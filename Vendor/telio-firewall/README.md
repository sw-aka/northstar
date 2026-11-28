# Public Meshnet packet firewall

Northstar enables this statically linked backend for its Meshnet device. The
ordinary VPN device keeps its existing behavior. This crate replaces only the
`telio-firewall` dependency of pinned libtelio; it does not downgrade libtelio,
WireGuard, post-quantum negotiation or server selection.

The current upstream firewall wrapper delegates packet filtering to a separate
`libfirewall` binary. Its public nat-lab instructions obtain that binary from an
internal artifact registry. Building the Rust wrapper alone and leaving
`Features.firewall` unset does not enforce Meshnet incoming/routing/LAN grants.
The packet callback must receive the authenticated peer key before writing the
plaintext packet to the Mac's tunnel interface; PF cannot supply that identity.

## Provenance and license

The chain, connection tracker, packet parser and internal FFI glue come from
[NordSecurity/libtelio](https://github.com/NordSecurity/libtelio/tree/d54bd9fa8d4161197a8cc6a8d94f390299b2b492/crates/telio-firewall),
commit `d54bd9fa8d4161197a8cc6a8d94f390299b2b492`, immediately before upstream
switched to dynamically loading the separate firewall library. They remain
GPL-3.0-only; see [LICENSE](LICENSE). [UPSTREAM.json](UPSTREAM.json) records the
original SHA-256 for each copied source file. Upstream `firewall.rs` is retained
as `src/legacy.rs`; `src/firewall.rs` is Northstar's compatibility facade.
Generated bindings and the unused upstream `libfirewall_wrapper` declaration
are unnecessary because this backend links its public Rust implementation.

To reproduce the base sources, fetch each file named in `UPSTREAM.json` from
`https://raw.githubusercontent.com/NordSecurity/libtelio/<commit>/crates/telio-firewall/src/<file>`
and check its recorded hash. Fetch LICENSE from the same commit's repository
root. Compare those files with this directory before reviewing local changes.

## Compatibility changes

The facade implements the current pin's `StatefulFirewall`,
`FirewallDynamicState` and mutable-packet API. It preserves the public backend's
TCP/UDP/ICMP connection tracker and authenticated-key policy. It adds the current
pin's outbound tunnel-source guard and exact IP/protocol/port blacklist scope.
The reset-connection option remains consumed by libtelio's normal device logic.

A policy lock serializes complete dynamic-state and interface-snapshot updates
with packet callbacks. Incoming packets are denied until the first successful
local-interface snapshot. Both Meshnet and physical addresses on this Mac count
as local services; a LAN or routing grant does not replace an incoming grant.
Changes to those local addresses clear prior connection state. Reordering an
unchanged address set does not interrupt connections. Empty or invalidated
snapshots deny traffic until fresh nonempty metadata arrives. The companion
[vendor monitor](../telio-network-monitors/README.md) retains every local address,
including physical CGNAT and IPv6 addresses, with per-monitor recovery retries.
Reserved, loopback, multicast, limited-broadcast and actual directed-broadcast
destinations are denied inbound; grants cannot turn them into local services.

Removing an incoming, LAN, routing or file-port grant evicts that authenticated
key's TCP, UDP and ICMP state, including half-open entries. Widening grants does
not reset established connections. This deliberately closes the older backend's
permission-revocation gap; it is not a claim of identical behavior to the newer
private firewall's original-source filters or paid security features.

The backend denies packets without a compiled policy and after a failed policy
conversion. Synchronous reset callbacks use a correctly borrowed mutable sink
and write the whole packet. Shared packet processing accesses the internal
interior-mutable firewall through shared references. Direct packet debug prints
are removed; native logging is limited to warnings and errors. An ICMP error can
quote a query or reply, but cannot recursively quote another error. Parsing has
a fixed maximum quote depth and skips a quoted checksum before computing it.

TP-Lite collection returns an explicit unsupported-feature error. Upstream's
DNS whitelist setter cannot return an error, so requesting nonempty unsupported
rewriting latches packet denial until the device is restarted. Empty calls do
not claim that a paid security policy has been applied. Northstar does not
expose those features.
