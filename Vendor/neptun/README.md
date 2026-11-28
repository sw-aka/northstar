# NepTUN source and transport policy adaptation

Public upstream: NordSecurity/neptun tag `v3.0.6`, commit
`ce185155e1639403cc40e01260d0830065a49555`, package version `2.2.3`.
[LICENSE](LICENSE) preserves the BSD-3-Clause notices; [UPSTREAM.json](UPSTREAM.json)
records every original crate file SHA-256 and the repository-root license hash.
The daemon patches this exact dependency locally. No cryptography, WireGuard
protocol, key derivation or handshake negotiation is changed.

Both inbound device paths validate the authenticated peer's AllowedIPs before
calling the stateful firewall. The existing post-callback check remains before
TUN delivery, so a rejected source cannot first affect connection tracking.

The direct-discovery adaptation adds an immutable `DeviceConfig.transport_scope`
and passes it into every Peer. All physical UDP send paths consult it: timers,
cookies, handshake replies, flushes, connected sockets and encapsulated data.
Authenticated endpoint roaming is also gated. The Engine alone authorizes exact
physical tuples after verifying routes and PF. Cookie responses cannot create
requests; expected unavailable/denied sends do not log a warning per packet.
This is an explicit local Rust configuration API extension, not a protocol change.

Darwin routes a packet from this host to its own address on a point-to-point
utun into that utun instead of looping it back, so a local connection to the
Mac's own Meshnet address was dropped for lack of a peer. Both interface read
paths now write a packet whose source equals its destination straight back to
the interface. No peer can legitimately receive such a packet, and it never
leaves the host.

The source differences are limited to these policy hooks, scope threading and
the self-addressed reflection. The upstream build script still reports the
enclosing checkout's Git revision; UPSTREAM.json identifies the actual original
source.
