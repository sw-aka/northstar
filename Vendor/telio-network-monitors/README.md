# Network address snapshots for the Meshnet firewall

This is the `telio-network-monitors` crate from Northstar's pinned libtelio
revision `d65e452e6fc37ab2f5cc18ef72a40f50f9506785`, under GPL-3.0-only.
[UPSTREAM.json](UPSTREAM.json) records every original source hash; see
[LICENSE](LICENSE). The Apple driver adds explicit startup readiness; Linux and
Windows notification drivers retain their upstream implementations.

The observer contract adds two backward-compatible default methods:

- `invalidate()` marks a previous snapshot untrusted after address enumeration
  or notification delivery fails. The Meshnet firewall denies packet callbacks
  and clears connection state until it receives a fresh nonempty snapshot.
- `notify_with_metadata(addresses, broadcasts)` publishes local addresses and
  directed-broadcast destinations atomically. Existing observers receive their
  ordinary `notify(addresses)` callback by default.

Security snapshots use one complete raw interface enumeration, including local
CGNAT, IPv6 and loopback addresses. The separately exported discovery helper's
original Meshnet/IPv6 filtering remains unchanged; that filtered list cannot
establish which destinations belong to this Mac. Broadcasts use actual interface
addresses/netmasks and configured broadcast addresses, with point-to-point and
/31-/32 interfaces excluded. Malformed noncontiguous masks invalidate the
snapshot rather than guessing a boundary. Interface metadata stays private.

A failed enumeration starts a private one-second retry for that monitor only.
It never broadcasts a retry to other Device instances. Recovery notifies the
observer even when addresses equal the last successful cache. Successful
monitors do not poll. Pause defers both event processing and retry enumeration;
resuming reconciles queued work. Direct cached-address debug formatting is
removed.

On macOS both native notification sources must register before the first
snapshot is trusted: a nonnull Network.framework path monitor and an
SCDynamicStore watcher with IPv4/IPv6 keys and an attached run-loop source.
Registration acknowledgement is bounded to three seconds. A shared once-only
result prevents duplicate watchers; initialization failure is cached and requires
a service process restart. A late timed-out thread cannot enter its run loop.
Unexpected SCDynamicStore loop termination invalidates snapshots and requires a
restart. Subscription precedes native registration and the initial snapshot so
startup events remain queued. This adds no steady-state polling fallback.
