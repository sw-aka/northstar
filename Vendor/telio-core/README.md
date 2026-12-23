# telio-core transport authorization adaptation

Original public source: NordSecurity/libtelio at `d65e452e6fc37ab2f5cc18ef72a40f50f9506785`.
`UPSTREAM.json` records every original file SHA-256; `LICENSE` is preserved.

The narrow local adaptation passes an immutable per-device transport scope to
Meshnet discovery and WireGuard. Physical sends require an Engine-installed,
verified route and exact PF allowance before a short-lived scope lease opens.
The standalone VPN role is explicitly ungated. No protocol or cryptography changes.

Local changes are limited to manifest adaptation (inherited dependencies expanded
from the same pinned workspace), immutable transport scope threading, exact
library-owned relay/DNS registration, synchronous physical send checks, bounded
authenticated discovery retries, epoch provenance and a read-only count of the
bytes received from each peer. Production Mesh Device configuration defaults to a
closed scope and supplies a strict instance.
