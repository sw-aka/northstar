<div align="center">

# Northstar

**A native macOS client for NordVPN and Meshnet.**

A menu bar app, a `northstar` command line and a background service, built on Nord's open-source networking library.

**macOS 15+** · **Apple Silicon** · **SwiftUI** · **Experimental**

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/overview-light.png">
  <img alt="Northstar on the macOS desktop. The Overview page shows a VPN card connected to London, a Meshnet card with three connected devices, and recent countries." src="docs/screenshots/overview-light.png">
</picture>

> [!IMPORTANT]
> Northstar is an independent project. It is not made, endorsed or supported by Nord Security, and it needs your own NordVPN subscription. It is experimental software that changes your Mac's routes, DNS and firewall rules: read [what is and is not verified](#status) before relying on it.

## VPN and Meshnet, in one place

Northstar is a standalone client: it does not need, control or replace the official NordVPN app, and it keeps its own Nord login and Meshnet device identity.

- **One overview.** VPN and Meshnet sit side by side, with your recent countries below. Connect, pause for a set time, or switch location without leaving the page.
- **Stays out of the way.** Closing the window keeps Northstar in the menu bar. It can start at login with the window closed and reconnect on its own after sleep or a network change.
- **Three ways to connect.** NordLynx through Nord's open-source [libtelio](https://github.com/NordSecurity/libtelio), plus bundled OpenVPN over UDP or TCP. Post-quantum NordLynx, Double VPN and Onion over VPN are available too.
- **A kill switch that says what it does.** macOS PF rules block direct internet during VPN use, or stay blocked until you turn them off. A protection error is shown as an error, never as "protected".
- **A real command line.** Most actions in the app are also `northstar` commands, with JSON output and meaningful exit codes for scripts. Start at login and notifications are set in the app.

The screenshots on this page show the real interface with invented sample data.

## Choose where you appear

Search countries and cities, then drill into individual servers. Recent countries stay one click away in the window, the menu bar and the CLI. Startup and Quick Connect each remember their own location.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/locations-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/locations-light.png">
  <img alt="The Locations page with recent countries, a searchable list of all countries and a Connect action on each row." src="docs/screenshots/locations-light.png">
</picture>

## Reach your own devices

Meshnet links your devices directly, with or without a VPN connection. Manage nicknames and per-device permissions, route your traffic through a device that allows it, or share this Mac's connection with devices you pick.

> **Not tested on real devices yet:** direct connections, routing through another device, sharing this Mac's connection, and file transfers with the official NordVPN app. See [Status](#status).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/devices-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/devices-light.png">
  <img alt="The Devices page with the Meshnet switch, this Mac's Meshnet name and address, and a list of linked devices with their connection state." src="docs/screenshots/devices-light.png">
</picture>

<details>
<summary><strong>See file transfers and settings</strong></summary>

Send files and folders to a Meshnet device. Receiving is opt-in, incoming files ask where to save by default, and downloads are never opened automatically.

![The Files page with a device picker for sending, the transfer list and the receiving options.](docs/screenshots/files-light.png)

Settings cover launch at login, startup connections, notifications, protocol, server type, the kill switch, DNS and trusted networks.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/settings-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/settings-light.png">
  <img alt="The Settings page with launch, startup and notification options." src="docs/screenshots/settings-light.png">
</picture>

</details>

## From the Terminal

The command is `northstar`. Updating the background service from an earlier build removes that build's `nordvpn` command, and its `/usr/local/bin/nordvpn` link only when the link points at Northstar's own copy.

```sh
northstar connect GB
northstar connect United_Kingdom --city London
northstar servers GB --city London
northstar connect GB --server SERVER_HOSTNAME_FROM_THE_LIST
northstar disconnect             # Ordinary Meshnet remains on
northstar status --json
northstar countries
northstar recents
northstar pause 15
northstar resume
northstar quickconnect GB        # Separate from the startup country
northstar quick
northstar protocol openvpn_udp
northstar groups                 # Availability for the configured protocol
northstar group double_vpn
northstar group standard
northstar protocol nordlynx
northstar quantum on
northstar quantum status         # Requested and active are separate
```

Countries, cities and exact servers are checked against Nord's returned metadata. `UK` is accepted as `GB`. Standard and Double VPN support the three configured transports; Onion over VPN requires explicitly selecting OpenVPN. A specialty request without an eligible server fails; it never falls back to Standard.

If a server does not answer within about 20 seconds (30 with OpenVPN, 60 with post-quantum), Northstar tries the next one in the country or city you chose, in the order Nord recommends them, best first. It starts again from the best once all have failed. A server you picked yourself is retried instead.

`connect` waits for an observed tunnel connection. `--timeout 60` changes its default 45-second wait; a timeout does not cancel the service's recovery intent, so inspect `status` before retrying. JSON success goes to stdout and errors to stderr. Exit codes are `0` success, `1` operation failure, `2` usage error and `3` service unavailable. CLI commands never open a window or change focus.

## Status

Northstar is experimental and is **not a claim of complete NordVPN feature parity**.

- **Tested in a virtual machine only.** Runtime checks ran in a macOS 27 virtual machine. No macOS 15 runtime, physical MacBook lid sleep or broad real-network testing has been done.
- **Not notarized.** Releases are signed with the project's own self-signed certificate, and builds you make yourself are ad-hoc signed. There is no Developer ID signature or notarization, so Gatekeeper blocks a copy you download yourself until you allow it.
- **Not tested on real devices.** These are included, but have never been tried with a second real device:
  - direct Meshnet connections (Northstar goes back to Nord's relay when one does not work)
  - routing your internet through another device
  - sharing this Mac's internet connection
  - file transfers with the official NordVPN app
- **Not implemented:** NordWhisper, obfuscated servers, Dedicated IP, Dedicated Server, split tunneling and a per-app kill switch. Threat Protection and Nord's other security products are out of scope.
- **IPv4 exit only.** IPv6 is routed into the protected path to prevent bypass; that does not provide IPv6 internet service.
- **Meshnet can stay relayed.** While the VPN is connected with the kill switch off, Meshnet traffic is relayed by design. Devices behind symmetric or carrier-grade NAT are also relayed.
- **OpenVPN sign-in can be refused for a while.** In testing, Nord sometimes refused OpenVPN sign-in for several minutes while NordLynx kept working. Northstar keeps retrying; switch to NordLynx if it does not recover.

## Install a release

Each release on GitHub has `Northstar-VERSION.zip`, its `.sha256` checksum and a `.build.json` manifest that records the source commit, the checksum of every bundled program and the signing certificate. Every release is numbered higher than the one before.

In the folder with the downloaded files:

```sh
shasum -a 256 -c Northstar-VERSION.zip.sha256
ditto -x -k Northstar-VERSION.zip .
codesign --verify --deep --strict Northstar.app
codesign -d --extract-certificates=northstar-certificate Northstar.app
shasum -a 1 northstar-certificate0    # Must match scripts/signing-certificate.sha1
xattr -dr com.apple.quarantine Northstar.app
```

Take the expected hash from `scripts/signing-certificate.sha1` in the repository, not from the release itself: anyone who could replace the archive could replace its manifest too. The last command tells Gatekeeper to open this copy, which it otherwise refuses because the release is not notarized. Run it only after the checks above pass. Then install it as described below, starting from "Copy `dist/Northstar.app`" with the extracted `Northstar.app`.

## Build and install

Requirements: an Apple Silicon Mac, macOS 15 or later, Xcode with the macOS 26 SDK or later (Swift 6), and stable Rust through [rustup](https://rustup.rs). The packaging script downloads pinned dependencies into the project folder and bundles OpenVPN and the file-transfer helper. It installs nothing system-wide.

```sh
make app
```

This is a development build: it reports version `0.0.0-dev` and is ad-hoc signed. To give it a version and a signature, set `NORTHSTAR_VERSION` (for example `1.0.0`) and `NORTHSTAR_SIGN_IDENTITY` (a code-signing identity's SHA-1 hash or name from `security find-identity -p codesigning`) before `make app`.

Copy `dist/Northstar.app` to `/Applications/Northstar.app`, open it, and choose **Account > Install background service**, approving the macOS administrator prompt. The equivalent Terminal command is:

```sh
sudo sh /Applications/Northstar.app/Contents/Resources/install-service.sh "$(id -u)"
```

The installer adds the root networking service, the `northstar` command, OpenVPN, the transfer helper and Northstar's PF hooks. It preserves unrelated PF rules and refuses custom PF configurations it cannot extend safely. A macOS update can remove these hooks; the service restores them when it next needs them, under the same conditions.

### Updates

Northstar looks for a new public release on GitHub once a day. When there is one, the sidebar and the menu bar menu show it; nothing is downloaded until you choose **Install Update**, and installing needs an administrator password. **Settings > General > Updates** turns the daily check off, and **Northstar > Check for Updates…** checks at any time.

Before installing, Northstar checks that the download is signed with the certificate in `scripts/signing-certificate.sha1` and is newer than the installed version. It then replaces the app and the background service and reopens. The VPN and Meshnet disconnect for a moment and come back; without the kill switch, your traffic does not use the VPN during that time. If installing fails, the previous version is put back. This needs Northstar in the Applications folder. A copy you build yourself does not look for updates. Versions up to 2.0.0 do not have it and are upgraded by hand.

To upgrade by hand, quit the old Northstar, replace the complete app bundle, then choose **Settings > General > Update Background Service** (or run the installer command again). Updating only the app leaves the old service and CLI in place. Account state, Meshnet identity and preferences are preserved.

The official NordVPN app can stay installed and signed in. Avoid connecting both at once: Northstar rejects conflicting routes.

<details>
<summary><strong>Install on another Mac over SSH</strong></summary>

Build on one Mac and install the bundle on another. Replace `USER@HOST` with the destination. On the build Mac:

```sh
make app
ditto -c -k --sequesterRsrc --keepParent dist/Northstar.app .build/Northstar.zip
scp .build/Northstar.zip USER@HOST:~/
ssh -t USER@HOST
```

Quit an existing Northstar on the destination first. In that SSH session:

```sh
(
  set -eu
  northstar_install_dir=$(mktemp -d "$HOME/Downloads/Northstar-install.XXXXXX")
  ditto -x -k "$HOME/Northstar.zip" "$northstar_install_dir"
  codesign --verify --deep --strict "$northstar_install_dir/Northstar.app"
  if [ -d /Applications/Northstar.app ]; then
    sudo mv /Applications/Northstar.app "/Applications/Northstar-previous-$(date +%Y%m%d-%H%M%S).app"
  fi
  sudo ditto "$northstar_install_dir/Northstar.app" /Applications/Northstar.app
  sudo sh /Applications/Northstar.app/Contents/Resources/install-service.sh "$(id -u)"
  rm -rf "$northstar_install_dir"
  open -a /Applications/Northstar.app --args --background
)
```

The last command needs a logged-in desktop session on the destination.

</details>

## Sign in

**Account** has an access-token field. Generate an access token in your Nord account and enter it there, or use the Terminal:

```sh
northstar login                  # Hidden input, never a token argument
```

Automation can use `northstar login --token-stdin`. If the Meshnet device Northstar used on this Mac is not in the account, add `--new-meshnet-device` to add a new one. Keep credentials out of shell arguments, history and shared logs. Private account state is stored under `/var/db/northstar/` with root-only permissions. Enabling Meshnet registers Northstar as a separate device; it does not import or replace the official app's identity.

The kill switch can block the browser you need to create a token. **Account** then offers to turn it off; Northstar never does that by itself.

## Startup and recovery

Settings has **Start at login**, independent VPN and Meshnet startup switches, an **Auto-connect location** and a separate **Quick connect location**. Startup can target the last country, a recommendation or a fixed country.

```sh
northstar autoconnect vpn on
northstar autoconnect meshnet on
northstar autoconnect country GB
northstar autoconnect status
```

The root service starts at boot independently of the app. While a connection is requested, it retries after internet loss, path changes and wake. A manual disconnect stays off for that session, and a timed pause resumes at its saved deadline.

Trusted networks skip automatic VPN connections while leaving manual Connect available. Recognition uses a router fingerprint, not proof of network identity, so a spoofed router can be recognized.

**Quit Northstar** (or ⌘Q) stops the app, VPN, Meshnet, file transfers and the networking service. It asks first while the VPN or Meshnet is on, whatever the kill switch setting. To stay connected, close the window instead. Quit is different from logout: your login and Meshnet identity stay saved. After Quit or `northstar service stop`, read-only commands report that the service is unavailable without waking networking.

## Kill switch and DNS

| Setting | Behavior |
|---|---|
| Off | No kill-switch blocking. Tunnel routes alone are not a persistent firewall. |
| During VPN use (`auto`) | Blocks direct internet while VPN or a Meshnet exit is requested, including during recovery. Disconnect, Pause and Quit release it. |
| Keep blocked (`strict`) | Keeps direct internet blocked after Disconnect, Pause and Quit until you turn it off. Quit in the app can unblock it until Northstar opens again or the Mac restarts. |

Exceptions cover loopback, Northstar's tunnel traffic, narrow connection and API bootstrap endpoints, and required local network maintenance. **Allow local network access** additionally allows private and link-local traffic. Custom DNS accepts up to three IP addresses; `.nord` names keep their separate Meshnet resolver.

Protection begins when the service arms it, not at a guaranteed early-boot boundary, and an administrator or another firewall manager can change PF policy.

## Meshnet and files

Not tested on real devices yet: `meshnet route`, `meshnet host`, direct connections, and file transfers with the official NordVPN app.

```sh
northstar meshnet on
northstar meshnet devices
northstar meshnet route PEER_ID  # The peer must grant traffic routing
northstar meshnet route off
northstar meshnet host on
northstar meshnet host off
northstar meshnet direct off     # Keep every device on the relay (default: on)
northstar files status
northstar files receive on
northstar files send PEER_IP /path/to/file
northstar files accept TRANSFER_ID /existing/save/folder
```

Removing your own device unregisters it account-wide; Northstar does not link or unlink devices of other accounts. Permission changes are real account actions, and the app explains each before you confirm.

Selecting a Meshnet exit disconnects the ordinary VPN. Hosting shares this Mac's IPv4 connection only with individually permitted devices, and needs the VPN, Meshnet exit routing and **Keep blocked** to be off.

## Remove

Turn off **Start at login**, quit Northstar, then run the bundled uninstaller. Account state is kept unless you add `--purge`. Log out first only if you intend to unregister this Meshnet device. This does not remove the official NordVPN app.

```sh
sudo sh /Applications/Northstar.app/Contents/Resources/uninstall-service.sh "$(id -u)"
```

## License

Northstar is free software licensed under the **GNU Affero General Public License, version 3 only** (`AGPL-3.0-only`). See [LICENSE](LICENSE). Anyone who distributes Northstar or a changed version must offer its source under the same license, and so must anyone who lets people use a changed version over a network. It is distributed without any warranty.

Bundled NordSecurity code and the `northstar-transport` crate stay under `GPL-3.0-only`, which section 13 of both licenses allows to be combined with Northstar, and other dependencies keep their own licenses.

Northstar is not an official Nord Security product. NordVPN, NordLynx and Meshnet are trademarks of their respective owners. Dependency licenses and attribution are recorded in [NOTICE](NOTICE).
