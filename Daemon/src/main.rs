mod api;
mod auth;
mod bootstrap;
mod engine;
mod firewall;
mod lifecycle;
mod mesh;
mod mesh_health;
mod mesh_host;
mod mesh_ping;
mod mesh_routing;
mod mesh_transport;
mod network;
mod network_trust;
mod oauth;
mod openvpn;
mod pq_diagnostics;
mod physical_routes;
mod recovery;
mod statistics;
mod store;
mod transfer;

use anyhow::{bail, Context, Result};
use engine::{Engine, Request, Response};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

/// The release version, set by `NORTHSTAR_VERSION` at build time. Local builds
/// without it report the same development version as the app and CLI.
pub(crate) const VERSION: &str = match option_env!("NORTHSTAR_VERSION") {
    Some(version) => version,
    None => "0.0.0-dev",
};

const MAX_FRAME: usize = 64 * 1024;
fn peer_uid(stream: &UnixStream) -> Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        bail!("Cannot authenticate local peer");
    }
    Ok(uid)
}
fn read_request(stream: &mut UnixStream) -> Result<Request> {
    // Darwin accepts inherit the listener's nonblocking mode. A client may
    // connect before its first write, so restore bounded blocking reads before
    // consuming the frame rather than treating EWOULDBLOCK as malformed input.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut data = Vec::new();
    let mut byte = [0u8];
    loop {
        let size = stream.read(&mut byte)?;
        if size == 0 {
            bail!("Request was not newline terminated");
        }
        if byte[0] == b'\n' {
            break;
        }
        if data.len() >= MAX_FRAME {
            bail!("Request exceeds 64 KiB");
        }
        data.push(byte[0]);
    }
    serde_json::from_slice(&data).context("Invalid local API request")
}
fn main() {
    if let Err(error) = run() {
        eprintln!("northstard: {error}");
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--help"] || args == ["-h"] {
        println!("northstard --owner-uid UID [--socket PATH] [--state-dir PATH]\nRun as root; install using Northstar's service installer.");
        return Ok(());
    }
    if args == ["--version"] {
        println!("northstard {VERSION}");
        return Ok(());
    }
    if unsafe { libc::geteuid() } != 0 {
        bail!("The networking service must run as root");
    }
    // All mutable daemon input paths come from the root-owned launchd configuration.
    let mut socket = PathBuf::from("/var/run/northstar/control.sock");
    let mut state = PathBuf::from("/var/db/northstar");
    let mut owner = None;
    let mut cleanup = false;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--cleanup" {
            cleanup = true;
            i += 1;
            continue;
        }
        let value = args.get(i + 1).context("Missing daemon option value")?;
        match args[i].as_str() {
            "--owner-uid" => owner = Some(value.parse::<u32>().context("Invalid owner UID")?),
            "--socket" => socket = PathBuf::from(value),
            "--state-dir" => state = PathBuf::from(value),
            _ => bail!("Unknown daemon option"),
        }
        i += 2;
    }
    let owner = owner.context("--owner-uid is required")?;
    if owner == 0 {
        bail!("Choose a non-root account to own the client");
    }
    let store = store::Store::new(&state)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state.join("service.lock"))?;
    fs::set_permissions(
        state.join("service.lock"),
        fs::Permissions::from_mode(0o600),
    )?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("Another Northstar service owns this state directory");
    }
    if cleanup {
        openvpn::recover_runtime(&store)?;
        mesh_host::MeshHost::recover(&store)?;
        mesh_routing::ExitRouting::recover(&store)?;
        firewall::Firewall::new(&store)?.release()?;
        network::Network::recover(&store, "vpn")?;
        network::Network::recover(&store, "mesh")?;
        return Ok(());
    }
    let parent = socket
        .parent()
        .context("Socket must have a parent directory")?;
    if !parent.exists() {
        fs::create_dir(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755))?;
    }
    let meta = fs::symlink_metadata(parent)?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        bail!("Socket directory must be root owned and not writable by other users");
    }
    let activated = lifecycle::activated_listener()?;
    let socket_activated = activated.is_some();
    let listener = if let Some(listener) = activated {
        listener
    } else {
        if socket.exists() {
            use std::os::unix::fs::FileTypeExt;
            if !fs::symlink_metadata(&socket)?.file_type().is_socket() {
                bail!("Refusing to replace a non-socket file");
            }
            fs::remove_file(&socket)?;
        }
        UnixListener::bind(&socket)?
    };
    pq_diagnostics::install().context("Cannot initialize private PQ diagnostics")?;
    let mut engine = Engine::new(store, owner)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let cpath = std::ffi::CString::new(socket.as_os_str().as_encoded_bytes())?;
    if unsafe { libc::chown(cpath.as_ptr(), owner, u32::MAX) } != 0 {
        bail!("Cannot assign the control socket to its owner");
    }
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;
    let _marker = lifecycle::RunMarker::new(&socket)?;
    let mut user_stopped = false;
    eprintln!("Northstar networking service ready (owner UID {owner})");
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let response = match peer_uid(&stream) {
                    Ok(uid) if uid == owner || uid == 0 => match read_request(&mut stream) {
                        Ok(request) => {
                            let stopping = matches!(request, Request::Stop { .. });
                            if stopping && !socket_activated {
                                Response::failure("Update the background service from Account before using Quit. Its launchd configuration must support stopping.".into())
                            } else {
                                let response = engine.handle(request);
                                user_stopped = stopping && response.ok;
                                response
                            }
                        }
                        Err(_) => Response::failure("Invalid or incomplete request".into()),
                    },
                    _ => Response::failure(
                        "This account is not authorized to control Northstar".into(),
                    ),
                };
                // This fails when the client has left, which must not end the service.
                let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                if let Ok(mut bytes) = serde_json::to_vec(&response) {
                    bytes.push(b'\n');
                    let _ = stream.write_all(&bytes);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => {
                eprintln!("Local API accept failed: {}", error.kind());
            }
        }
        if user_stopped {
            break;
        }
        engine.tick();
        // Wake immediately for a client; idle recovery needs only two polls a
        // second. Avoid a permanent 10 Hz timer and artificial CLI latency.
        let mut ready = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe {
            libc::poll(&mut ready, 1, 500);
        }
    }
    let result = if user_stopped {
        Ok(())
    } else {
        engine.shutdown()
    };
    // Keep the running marker visible while Device/Tokio workers drain. The
    // marker was created after Engine, so implicit reverse-order destruction
    // would otherwise let clients report stopped before worker teardown ends.
    drop(engine);
    if !socket_activated {
        let _ = fs::remove_file(&socket);
    }
    result?;
    eprintln!("Northstar stopped; its network configuration was removed");
    Ok(())
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
