//! A restricted OpenVPN transport. Downloaded profiles are data, never configs.
//! The parent engine owns all routes, DNS and PF policy. OpenVPN only creates
//! its negotiated utun interface and encrypted transport socket.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const BINARY: &str = "/Library/PrivilegedHelperTools/dev.northstar.openvpn";
const MAX_PROFILE: usize = 128 * 1024;
const MAX_MANAGEMENT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Udp,
    Tcp,
}
impl Protocol {
    pub fn identifier(self) -> &'static str {
        match self {
            Self::Udp => "openvpn_udp",
            Self::Tcp => "openvpn_tcp",
        }
    }
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Udp => "udp",
            Self::Tcp => "tcp",
        }
    }
    fn config(self) -> &'static str {
        match self {
            Self::Udp => "udp4",
            Self::Tcp => "tcp4-client",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub address: IpAddr,
    pub hostname: String,
    pub protocol: Protocol,
}
/// Never derive Debug or Serialize for account credentials.
pub struct Credentials {
    pub username: String,
    pub password: String,
}
#[derive(Clone)]
pub struct Material {
    ca: String,
    tls_auth: String,
    pub port: u16,
}
/// A server that has not connected by then has failed; the next one is tried.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum OpenVpnState {
    Connecting,
    Connected {
        interface: String,
        local_ipv4: Ipv4Addr,
        remote_ipv4: Ipv4Addr,
    },
    Reconnecting,
    Failed,
}

fn hostname_valid(host: &str) -> bool {
    let Some(label) = host.strip_suffix(".nordvpn.com") else {
        return false;
    };
    !label.is_empty()
        && label.len() <= 63
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}
impl Endpoint {
    pub fn validate(&self) -> Result<()> {
        if !hostname_valid(&self.hostname)
            || !self.address.is_ipv4()
            || self.address.is_unspecified()
            || self.address.is_loopback()
            || self.address.is_multicast()
        {
            bail!("Nord returned an invalid OpenVPN endpoint");
        }
        Ok(())
    }
    pub fn profile_url(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "https://downloads.nordcdn.com/configs/files/ovpn_{}/servers/{}.{}.ovpn",
            self.protocol.suffix(),
            self.hostname,
            self.protocol.suffix()
        ))
    }
}
impl Material {
    /// Extract only public CA/TLS material and the matching endpoint's port.
    /// Scripts, plugins, local paths, routes and all other remote directives are
    /// deliberately discarded. Nothing from this text is ever passed to exec.
    pub fn from_profile(profile: &str, endpoint: &Endpoint) -> Result<Self> {
        endpoint.validate()?;
        if profile.len() > MAX_PROFILE || profile.contains('\0') {
            bail!("Invalid Nord OpenVPN profile");
        }
        let mut ca = String::new();
        let mut tls_auth = String::new();
        let mut block: Option<&str> = None;
        let mut ca_seen = false;
        let mut key_seen = false;
        let mut certificate_name = false;
        let mut protocol = false;
        let mut port = None;
        for raw in profile.lines() {
            let line = raw.trim();
            if let Some(name) = block {
                if line == format!("</{name}>") {
                    block = None;
                    continue;
                }
                if line.starts_with('<') {
                    bail!("Invalid Nord OpenVPN profile block");
                }
                let output = if name == "ca" { &mut ca } else { &mut tls_auth };
                output.push_str(line);
                output.push('\n');
                continue;
            }
            match line {
                "<ca>" if !ca_seen => {
                    ca_seen = true;
                    block = Some("ca");
                }
                "<tls-auth>" if !key_seen => {
                    key_seen = true;
                    block = Some("tls-auth");
                }
                "<ca>" | "<tls-auth>" => bail!("Duplicate Nord OpenVPN trust material"),
                _ => {
                    let fields: Vec<_> = line.split_whitespace().collect();
                    match fields.as_slice() {
                        ["proto", value] => {
                            let valid = match endpoint.protocol {
                                Protocol::Udp => *value == "udp" || *value == "udp4",
                                Protocol::Tcp => {
                                    *value == "tcp"
                                        || *value == "tcp-client"
                                        || *value == "tcp4-client"
                                }
                            };
                            if !valid {
                                bail!("Nord OpenVPN profile protocol does not match");
                            }
                            protocol = true;
                        }
                        ["verify-x509-name", value] | ["verify-x509-name", value, "name"] => {
                            let value = value.strip_prefix("CN=").unwrap_or(value);
                            if value != endpoint.hostname {
                                bail!("Nord OpenVPN certificate name does not match");
                            }
                            certificate_name = true;
                        }
                        ["remote", address, remote_port] => {
                            if address.parse::<IpAddr>().ok() != Some(endpoint.address) {
                                bail!("Nord OpenVPN profile endpoint does not match");
                            }
                            let parsed: u16 =
                                remote_port.parse().context("Invalid Nord OpenVPN port")?;
                            if parsed == 0 {
                                bail!("Invalid Nord OpenVPN port");
                            }
                            port.get_or_insert(parsed);
                        }
                        ["key-direction", "1"] => {}
                        ["key-direction", ..] => bail!("Unsupported Nord OpenVPN key direction"),
                        _ => {}
                    }
                }
            }
        }
        if block.is_some()
            || !certificate_name
            || !protocol
            || !ca.starts_with("-----BEGIN CERTIFICATE-----\n")
            || !ca.ends_with("-----END CERTIFICATE-----\n")
            || !tls_auth.contains("-----BEGIN OpenVPN Static key V1-----\n")
            || !tls_auth.ends_with("-----END OpenVPN Static key V1-----\n")
        {
            bail!("Nord OpenVPN profile is missing validated trust material");
        }
        // PEM/static-key text cannot terminate an inline config block or inject
        // options: all lines are restricted to their respective encodings.
        for line in ca.lines() {
            if !line.starts_with("-----")
                && !line
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))
            {
                bail!("Invalid Nord CA encoding");
            }
        }
        for line in tls_auth.lines() {
            if !line.starts_with('#')
                && !line.starts_with("-----")
                && !line.bytes().all(|c| c.is_ascii_hexdigit())
            {
                bail!("Invalid Nord TLS key encoding");
            }
        }
        Ok(Self {
            ca,
            tls_auth,
            port: port.context("Nord OpenVPN profile has no endpoint")?,
        })
    }
}
fn secure_file(path: &Path, contents: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .context("Cannot create private OpenVPN runtime file")?;
    f.write_all(contents)?;
    f.sync_all()?;
    Ok(())
}
fn trusted_binary() -> Result<()> {
    for directory in ["/", "/Library", "/Library/PrivilegedHelperTools"] {
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            bail!("OpenVPN installation path is not protected");
        }
    }
    let metadata = fs::symlink_metadata(BINARY)
        .context("OpenVPN transport is not installed. Update the background service")?;
    if !metadata.is_file()
        || metadata.uid() != 0
        || metadata.mode() & 0o022 != 0
        || metadata.mode() & 0o111 == 0
    {
        bail!("OpenVPN executable is not protected");
    }
    Ok(())
}
fn interface_valid(interface: &str) -> bool {
    interface
        .strip_prefix("utun")
        .is_some_and(|v| !v.is_empty() && v.len() <= 6 && v.bytes().all(|c| c.is_ascii_digit()))
}

/// Remove only fixed private runtime artifacts after a crashed transport has
/// exited. Never unlink a management socket belonging to a live child.
pub fn recover_runtime(store: &crate::store::Store) -> Result<()> {
    let directory = store.directory.join("openvpn-runtime");
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => bail!("Cannot inspect private OpenVPN runtime"),
    };
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
        bail!("OpenVPN runtime directory is not protected");
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let output = Command::new("/bin/ps")
            .args(["-axo", "uid=,pid="])
            .output()
            .context("Cannot inspect OpenVPN recovery state")?;
        if !output.status.success() {
            bail!("Cannot inspect OpenVPN recovery state");
        }
        if !String::from_utf8_lossy(&output.stdout).lines().any(|line| {
            let mut fields = line.split_whitespace();
            if fields.next() != Some("0") {
                return false;
            }
            let Some(pid) = fields.next().and_then(|pid| pid.parse::<i32>().ok()) else {
                return false;
            };
            let mut path = [0u8; 4096];
            let count =
                unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
            count > 0 && path.split(|b| *b == 0).next() == Some(BINARY.as_bytes())
        }) {
            break;
        }
        if Instant::now() >= deadline {
            bail!("A previous Northstar OpenVPN transport is still shutting down; retry shortly");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for name in ["auth", "client.conf", "management.sock"] {
        match fs::remove_file(directory.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => bail!("Cannot remove private OpenVPN runtime file"),
        }
    }
    match fs::remove_dir(&directory) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => bail!("Unexpected files remain in private OpenVPN runtime"),
    }
}

// Nord's profiles use legacy `comp-lzo no` framing. This is an uncompressed
// one-byte packet wrapper, not LZO compression. OpenVPN 2.7 maps it to its
// non-swapping COMP_ALG_STUB; `allow-compression no` permits only stub framing.
// Keep both server-pushed compression forms filtered so the peer cannot enable
// compression or switch framing after this fixed configuration is validated.
fn client_config(
    endpoint: &Endpoint,
    material: &Material,
    auth: &Path,
    socket: &Path,
) -> Result<String> {
    endpoint.validate()?;
    Ok(format!("client\ndev tun\ndev-node utun\nproto {}\nremote {} {}\nnobind\nremote-cert-tls server\nverify-x509-name {} name\ntls-version-min 1.2\nauth-user-pass {}\nauth-nocache\nauth-retry nointeract\nmanagement {} unix\nmanagement-client\nmanagement-hold\nmanagement-up-down\nroute-noexec\nroute-nopull\npull-filter ignore redirect-gateway\npull-filter ignore route\npull-filter ignore dhcp-option\npull-filter ignore dns\npull-filter ignore ifconfig-ipv6\npull-filter ignore comp-lzo\npull-filter ignore compress\nscript-security 1\ncomp-lzo no\nallow-compression no\ndata-ciphers AES-256-GCM:AES-128-GCM:CHACHA20-POLY1305\ndata-ciphers-fallback AES-256-CBC\nauth SHA512\nkey-direction 1\nconnect-retry 2 5\nconnect-retry-max 1\nserver-poll-timeout 15\nconnect-timeout 10\nping 15\nping-restart 30\nreneg-sec 0\nverb 3\n<ca>\n{}</ca>\n<tls-auth>\n{}</tls-auth>\n", endpoint.protocol.config(), endpoint.address, material.port, endpoint.hostname, quoted_path(auth)?, quoted_path(socket)?, material.ca, material.tls_auth))
}

// Only these constant messages may leave the private management stream. Neither
// raw logs nor server options are retained; even errors can contain account data.
const DIAGNOSTIC_MESSAGES: [&str; 20] = [
    "server push has no compression option",
    "server push requests legacy uncompressed framing",
    "server push requests stub-v2 framing",
    "server push requests LZO compression",
    "server push requests LZ4 compression",
    "server push requests other compression framing",
    "data channel initialized without compression framing",
    "data channel initialized with stub framing",
    "data channel initialized with stub-v2 framing",
    "data channel initialized with LZO compression",
    "data channel initialized with LZ4 compression",
    "data channel initialized with other compression framing",
    "AEAD decryption failed",
    "packet authentication or decryption failed",
    "packet HMAC authentication failed",
    "compression stub decoding failed",
    "LZO decoding failed",
    "received an unknown IP version",
    "TLS error reported",
    "authentication rejected",
];

#[derive(Default)]
struct Diagnostics {
    seen: u32,
}
impl Diagnostics {
    fn observe(&mut self, line: &str) -> Vec<&'static str> {
        let Some(message) = Self::message(line) else {
            return vec![];
        };
        let mut events = 0u32;
        if let Some(push) = message
            .strip_prefix("PUSH: Received control message: 'PUSH_REPLY,")
            .and_then(|s| s.strip_suffix('\''))
        {
            let mut compression = None;
            for option in push.split(',').map(str::trim) {
                let event = match option {
                    "comp-lzo no" => Some(1),
                    "compress stub-v2" => Some(2),
                    "comp-lzo" | "comp-lzo yes" | "comp-lzo adaptive" | "compress lzo" => Some(3),
                    "compress lz4" | "compress lz4-v2" => Some(4),
                    value if value.starts_with("compress") || value.starts_with("comp-lzo") => {
                        Some(5)
                    }
                    _ => None,
                };
                if let Some(event) = event {
                    events |= 1 << event;
                    compression = Some(event);
                }
            }
            // A continued push is incomplete, so absence of an option is not
            // established until a complete push without continuation markers.
            if compression.is_none() && !push.contains("push-continuation") {
                events |= 1;
            }
        } else if message.starts_with("Data Channel: cipher '") {
            let event = if !message.contains(", compression:") {
                6
            } else if message.ends_with(", compression: 'stub'") {
                7
            } else if message.ends_with(", compression: 'stubv2'") {
                8
            } else if message.ends_with(", compression: 'lzo'") {
                9
            } else if message.ends_with(", compression: 'lz4'")
                || message.ends_with(", compression: 'lz4v2'")
            {
                10
            } else {
                11
            };
            events |= 1 << event;
        } else if message.starts_with("AEAD Decrypt error") {
            events |= 1 << 12;
        } else if message.starts_with("Authenticate/Decrypt packet error:") {
            events |= 1
                << if message.contains("packet HMAC authentication failed") {
                    14
                } else {
                    13
                };
        } else if message.starts_with("Bad compression stub decompression header byte:")
            || message.starts_with("Bad compression stub (swap) decompression header byte:")
            || message.starts_with("Bad compression stubv2 decompression header byte:")
        {
            events |= 1 << 15;
        } else if message.starts_with("Bad LZO decompression header byte:")
            || message.starts_with("LZO decompression error:")
        {
            events |= 1 << 16;
        } else if message.starts_with("IP packet with unknown IP version=") {
            events |= 1 << 17;
        } else if message.starts_with("TLS Error:") {
            events |= 1 << 18;
        } else if message.starts_with("AUTH: Received control message: AUTH_FAILED") {
            events |= 1 << 19;
        }
        let fresh = events & !self.seen;
        self.seen |= events;
        DIAGNOSTIC_MESSAGES
            .iter()
            .enumerate()
            .filter_map(|(i, text)| (fresh & (1 << i) != 0).then_some(*text))
            .collect()
    }
    fn message(line: &str) -> Option<&str> {
        // Cached history lacks >LOG:, while real-time entries include it.
        let mut fields = line.strip_prefix(">LOG:").unwrap_or(line).splitn(3, ',');
        let time = fields.next()?;
        let flags = fields.next()?;
        if time.is_empty()
            || time.len() > 20
            || !time.bytes().all(|c| c.is_ascii_digit())
            || flags.len() > 8
            || !flags
                .bytes()
                .all(|c| matches!(c, b'I' | b'F' | b'N' | b'W' | b'D'))
        {
            return None;
        }
        fields.next()
    }
}

// Drain complete management frames immediately. The bound applies to each
// unfinished frame, rather than to a burst of individually small cached logs.
fn consume_management(
    pending: &mut Vec<u8>,
    bytes: &[u8],
    mut observe: impl FnMut(&str),
) -> Result<()> {
    for part in bytes.split_inclusive(|byte| *byte == b'\n') {
        if pending.len() + part.len() > MAX_MANAGEMENT {
            bail!("OpenVPN management response exceeded its limit");
        }
        pending.extend_from_slice(part);
        if part.ends_with(b"\n") {
            let line = std::str::from_utf8(pending)
                .context("Invalid OpenVPN management encoding")?
                .trim();
            observe(line);
            pending.clear();
        }
    }
    Ok(())
}

pub struct OpenVpn {
    child: Child,
    listener: UnixListener,
    management: Option<UnixStream>,
    pending: Vec<u8>,
    directory: PathBuf,
    state: OpenVpnState,
    interface: Option<String>,
    assigned: Option<(Ipv4Addr, Ipv4Addr)>,
    endpoint: Endpoint,
    started: Instant,
    stopped: bool,
    diagnostics: Diagnostics,
}
impl OpenVpn {
    pub fn start(
        endpoint: Endpoint,
        credentials: Credentials,
        material: Material,
        store: &crate::store::Store,
    ) -> Result<Self> {
        endpoint.validate()?;
        trusted_binary()?;
        if unsafe { libc::geteuid() } != 0 {
            bail!("OpenVPN transport requires the administrator service");
        }
        for value in [&credentials.username, &credentials.password] {
            if value.is_empty()
                || value.len() > 512
                || value.bytes().any(|b| b == b'\n' || b == b'\r' || b == 0)
            {
                bail!("Nord returned invalid OpenVPN credentials");
            }
        }
        let directory = store.directory.join("openvpn-runtime");
        recover_runtime(store)?;
        fs::create_dir(&directory)?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        let result = (|| {
            let auth = directory.join("auth");
            secure_file(
                &auth,
                format!("{}\n{}\n", credentials.username, credentials.password).as_bytes(),
            )?;
            let socket = directory.join("management.sock");
            let listener = UnixListener::bind(&socket)?;
            fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            let config = client_config(&endpoint, &material, &auth, &socket)?;
            let path = directory.join("client.conf");
            secure_file(&path, config.as_bytes())?;
            let child = Command::new(BINARY)
                .arg("--config")
                .arg(path)
                .env_clear()
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env("OPENSSL_CONF", "/dev/null")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("Cannot start OpenVPN transport")?;
            Ok(Self {
                child,
                listener,
                management: None,
                pending: vec![],
                directory: directory.clone(),
                state: OpenVpnState::Connecting,
                interface: None,
                assigned: None,
                endpoint,
                started: Instant::now(),
                stopped: false,
                diagnostics: Diagnostics::default(),
            })
        })();
        if result.is_err() {
            for name in ["auth", "client.conf", "management.sock"] {
                let _ = fs::remove_file(directory.join(name));
            }
            let _ = fs::remove_dir(&directory);
        }
        result
    }
    pub fn poll(&mut self) -> Result<OpenVpnState> {
        if self.stopped || self.child.try_wait()?.is_some() {
            self.state = OpenVpnState::Failed;
            return Ok(self.state.clone());
        }
        if self.management.is_none() {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let mut uid = 0;
                    let mut gid = 0;
                    if unsafe {
                        libc::getpeereid(
                            std::os::fd::AsRawFd::as_raw_fd(&stream),
                            &mut uid,
                            &mut gid,
                        )
                    } != 0
                        || uid != 0
                    {
                        bail!("OpenVPN management peer is not trusted");
                    }
                    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
                    stream.write_all(b"log on all\nstate on\nbytecount 0\nhold release\n")?;
                    stream.set_nonblocking(true)?;
                    self.management = Some(stream);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => bail!("Cannot accept OpenVPN management connection"),
            }
        }
        let mut total = 0;
        let mut disconnected = false;
        if self.management.is_some() {
            let mut chunk = [0_u8; 4096];
            loop {
                let read = self
                    .management
                    .as_mut()
                    .context("OpenVPN management connection is unavailable")?
                    .read(&mut chunk);
                match read {
                    Ok(0) => {
                        disconnected = true;
                        self.state = OpenVpnState::Failed;
                        break;
                    }
                    Ok(count) => {
                        let mut pending = std::mem::take(&mut self.pending);
                        let consumed = consume_management(&mut pending, &chunk[..count], |line| {
                            self.observe(line)
                        });
                        self.pending = pending;
                        consumed?;
                        total += count;
                        if total >= MAX_MANAGEMENT {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        disconnected = true;
                        self.state = OpenVpnState::Failed;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.assigned = None;
            self.state = OpenVpnState::Failed;
        }
        if !matches!(
            self.state,
            OpenVpnState::Connected { .. } | OpenVpnState::Failed
        ) && self.started.elapsed() > CONNECT_LIMIT
        {
            self.state = OpenVpnState::Failed;
        }
        Ok(self.state.clone())
    }
    fn observe(&mut self, line: &str) {
        for message in self.diagnostics.observe(line) {
            eprintln!(
                "Northstar OpenVPN diagnostic: pid={}: {message}",
                self.child.id()
            );
        }
        observe_line(
            line,
            &mut self.state,
            &mut self.interface,
            &mut self.assigned,
            self.endpoint.address,
        );
    }
    pub fn stop(&mut self) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        // Closing management also terminates a management-client OpenVPN. An
        // explicit signal makes shutdown independent of socket write progress.
        self.management.take();
        if self.child.try_wait()?.is_none() {
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGTERM);
            }
            let until = Instant::now() + Duration::from_secs(3);
            while self.child.try_wait()?.is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            if self.child.try_wait()?.is_none() {
                self.child.kill()?;
                self.child.wait()?;
            }
        }
        self.stopped = true;
        self.state = OpenVpnState::Failed;
        for name in ["auth", "client.conf", "management.sock"] {
            match fs::remove_file(self.directory.join(name)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => bail!("Cannot remove private OpenVPN runtime file"),
            }
        }
        let _ = fs::remove_dir(&self.directory);
        Ok(())
    }
}
impl Drop for OpenVpn {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
fn quoted_path(path: &Path) -> Result<String> {
    let value = path.to_str().context("Invalid OpenVPN runtime path")?;
    if value
        .bytes()
        .any(|b| matches!(b, 0 | b'\n' | b'\r' | b'"' | b'\\'))
    {
        bail!("Invalid OpenVPN runtime path");
    }
    Ok(format!("\"{value}\""))
}

fn observe_line(
    line: &str,
    state: &mut OpenVpnState,
    interface: &mut Option<String>,
    assigned: &mut Option<(Ipv4Addr, Ipv4Addr)>,
    endpoint: IpAddr,
) {
    if matches!(state, OpenVpnState::Failed) {
        return;
    }
    if let Some(value) = line.strip_prefix(">UPDOWN:ENV,dev=") {
        if interface_valid(value) {
            *interface = Some(value.into());
        }
    }
    if line == ">UPDOWN:DOWN" {
        *state = OpenVpnState::Reconnecting;
        *assigned = None;
        *interface = None;
    }
    if line.starts_with(">PASSWORD:Verification Failed") || line.starts_with(">FATAL:") {
        *state = OpenVpnState::Failed;
        *assigned = None;
    }
    if let Some(payload) = line.strip_prefix(">STATE:") {
        let fields: Vec<_> = payload.split(',').collect();
        match fields.get(1).copied() {
            Some("CONNECTED") if fields.get(2) == Some(&"SUCCESS") => {
                *assigned = fields
                    .get(3)
                    .and_then(|s| s.parse().ok())
                    .zip(fields.get(4).and_then(|s| s.parse().ok()));
            }
            Some("RECONNECTING") => {
                *assigned = None;
                *state = OpenVpnState::Reconnecting;
            }
            Some("EXITING") => {
                *assigned = None;
                *state = OpenVpnState::Failed;
            }
            _ => {}
        }
    }
    if let (Some(interface), Some((local, remote))) = (interface.as_ref(), *assigned) {
        if IpAddr::V4(remote) == endpoint && !local.is_unspecified() && !local.is_loopback() {
            *state = OpenVpnState::Connected {
                interface: interface.clone(),
                local_ipv4: local,
                remote_ipv4: remote,
            };
        }
    }
}

#[cfg(test)]
#[path = "openvpn_tests.rs"]
mod tests;
