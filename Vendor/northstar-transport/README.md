# Physical Meshnet transport authorization

This Northstar crate contains no networking, root commands, or protocol/crypto
implementation. It coordinates bounded requests for exact IPv4 UDP endpoints.
The Engine owns `ScopeController`; packet and discovery code gets `ScopeReader`.
Only the Engine can publish a physical lease after verifying its route and PF rule.

Each Device start receives an immutable scope instance. The default is closed;
standalone VPN uses the explicit `ScopeReader::vpn()` role. Mesh peer membership,
service endpoints, device epoch, native path generation, monotonic expiry, and
purpose all participate in physical admission. Exact library-owned loopback
proxy/DNS sockets use a separate restricted registrar, never a general loopback
or physical allowance. UPnP and direct IPv6 outer transport are outside this first
implementation; encrypted IPv6 inside Meshnet remains separate.

There are at most 128 pending/ready/denied tuples, eight per peer, a five-second
pending lifetime, a two-second denial cooldown, and a maximum sixty-second
physical lease. Repeated packets coalesce instead of adding work. The Engine must
refresh leases it still needs and release stale PF/route consumers independently.

`with_ready` holds a short policy read guard across a synchronous nonblocking
socket syscall. It checks the live native atomic path provider and expiry after
acquiring the guard. Do not await, call Device/configure/stop, or mutate the scope
inside that closure. Controller methods drop their write guard before returning;
only then may the Engine stop workers or mutate PF/routes. `revoke_all` closes
physical leases and preserves exact relay fallback; `close` also closes local
relay/service sends. Kernel datagrams already queued before revocation cannot be
recalled. Close, stop/drain tasks, then release physical policy resources.

This crate alone does not prove the external discovery datapath.
