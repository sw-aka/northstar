//! Unprivileged libdrop host. No account token or root account file access.
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use drop_transfer::{auth, file, Event, File, Service, Transfer};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::IpAddr,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Component, Path, PathBuf},
    sync::{Arc, RwLock},
    time::{Duration, Instant, SystemTime},
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream as AsyncStream},
    sync::mpsc,
};
use uuid::Uuid;
use zeroize::Zeroize;

/// The release version, set by `NORTHSTAR_VERSION` at build time. Local builds
/// without it report the same development version as the app and CLI.
pub(crate) const VERSION: &str = match option_env!("NORTHSTAR_VERSION") {
    Some(version) => version,
    None => "0.0.0-dev",
};

const MAX_FRAME: usize = 65536;
const MAX_TRANSFERS: usize = 32;
const IDLE_SHUTDOWN_GRACE: Duration = Duration::from_secs(30);
const MAX_RECEIVING_SETTINGS: u64 = 16 * 1024;
const DESTINATION_ACCESS_ERROR: &str =
    "Northstar cannot write to this folder. Choose another folder or check its macOS access permissions.";

/// Authentication updates and read-only status polling must not keep an unused
/// helper resident. Give new commands and completed transfers a short grace
/// period; receiving and unfinished transfers keep the helper available.
struct IdleShutdown {
    idle_since: Option<Instant>,
}
impl IdleShutdown {
    fn new(now: Instant) -> Self {
        Self {
            idle_since: Some(now),
        }
    }
    fn command_received(&mut self, now: Instant) {
        self.idle_since = Some(now);
    }
    fn should_stop(&mut self, now: Instant, receiving: bool, active_transfer: bool) -> bool {
        if receiving || active_transfer {
            self.idle_since = None;
            return false;
        }
        let idle_since = self.idle_since.get_or_insert(now);
        now.saturating_duration_since(*idle_since) >= IDLE_SHUTDOWN_GRACE
    }
}

#[derive(Deserialize)]
struct FileAuth {
    private_key: String,
    addresses: Vec<IpAddr>,
    peers: Vec<AuthPeer>,
}
impl Drop for FileAuth {
    fn drop(&mut self) {
        self.private_key.zeroize();
    }
}
#[derive(Deserialize, Clone)]
struct AuthPeer {
    public_key: String,
    addresses: Vec<IpAddr>,
    allow_send_files: bool,
    peer_allows_send_files: bool,
    #[serde(default)]
    always_accept_files: bool,
}
struct AuthState {
    value: FileAuth,
    refreshed: Instant,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Status {},
    Receiving {
        enabled: bool,
    },
    AutoAccept {
        destination: Option<PathBuf>,
    },
    Send {
        peer: IpAddr,
        paths: Vec<PathBuf>,
    },
    Accept {
        transfer_id: Uuid,
        destination: PathBuf,
    },
    Reject {
        transfer_id: Uuid,
    },
    Cancel {
        transfer_id: Uuid,
    },
    Refresh {},
    Stop {},
}
#[derive(Clone, Serialize)]
struct FileView {
    identifier: String,
    name: String,
    size: u64,
    transferred: u64,
    state: String,
}
#[derive(Clone, Serialize)]
struct TransferView {
    identifier: Uuid,
    peer: IpAddr,
    direction: &'static str,
    state: String,
    files: Vec<FileView>,
    #[serde(skip)]
    destination: Option<PathBuf>,
}
#[derive(Serialize)]
struct Response {
    ok: bool,
    receiving: bool,
    auto_accept_folder: Option<PathBuf>,
    auto_accept_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    auto_accept_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    transfers: Vec<TransferView>,
}

fn uid() -> u32 {
    unsafe { libc::geteuid() }
}
fn peer_uid(stream: &UnixStream) -> Result<u32> {
    let (mut owner, mut group) = (0, 0);
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut owner, &mut group) } != 0 {
        bail!("Cannot authenticate local service");
    }
    Ok(owner)
}
fn async_peer_uid(stream: &AsyncStream) -> Result<u32> {
    let (mut owner, mut group) = (0, 0);
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut owner, &mut group) } != 0 {
        bail!("Cannot authenticate transfer client");
    }
    Ok(owner)
}

fn key(value: &str) -> Option<[u8; 32]> {
    STANDARD.decode(value).ok()?.try_into().ok()
}
fn mesh_ip(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v) if (u32::from(v) & 0xffc00000) == 0x64400000)
}
async fn read_auth_frame<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<FileAuth> {
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|_| anyhow::anyhow!("File transfer authentication pipe closed"))?;
        if available.is_empty() {
            bail!("File transfer authentication pipe closed");
        }
        let newline = available.iter().position(|b| *b == b'\n');
        let count = newline.map(|n| n + 1).unwrap_or(available.len());
        if bytes.len() + count > MAX_FRAME {
            bail!("Invalid file transfer authentication frame");
        }
        bytes.extend_from_slice(&available[..count]);
        reader.consume(count);
        if newline.is_some() {
            break;
        }
    }
    let value: FileAuth = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Invalid file transfer authentication frame"))?;
    if key(&value.private_key).is_none()
        || !value.addresses.iter().any(|ip| mesh_ip(*ip))
        || value.peers.len() > 1000
    {
        bail!("Invalid file transfer authentication frame");
    }
    Ok(value)
}

fn auth_pipe() -> Result<tokio::net::unix::pipe::Receiver> {
    let duplicate = unsafe { libc::dup(libc::STDIN_FILENO) };
    if duplicate < 0 {
        bail!("A private authentication pipe is required");
    }
    let fd = unsafe { OwnedFd::from_raw_fd(duplicate) };
    let receiver = tokio::net::unix::pipe::Receiver::from_owned_fd(fd)
        .map_err(|_| anyhow::anyhow!("A private authentication pipe is required"))?;
    unsafe {
        libc::close(libc::STDIN_FILENO);
    }
    Ok(receiver)
}

/// Existing absolute paths only. Reject symlinks at every component rather than
/// canonicalizing a link and unintentionally consenting to its target.
fn safe_path(path: &Path, directory: bool) -> Result<()> {
    if !path.is_absolute() {
        bail!("Choose an absolute file or folder path");
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Normal(_) => current.push(component.as_os_str()),
            _ => bail!("Paths must not contain parent-directory components"),
        }
        let metadata =
            fs::symlink_metadata(&current).context("The selected file or folder is unavailable")?;
        if metadata.file_type().is_symlink() {
            bail!("Symbolic links cannot be used for file transfers");
        }
        if directory
            && metadata.is_dir()
            && (metadata.permissions().mode() & 0o022 != 0
                || (metadata.uid() != 0 && metadata.uid() != uid()))
        {
            bail!("Choose a folder whose parent folders cannot be changed by other accounts");
        }
    }
    let metadata = fs::metadata(path).context("The selected file or folder is unavailable")?;
    if directory && (!metadata.is_dir() || metadata.uid() != uid()) {
        bail!("Choose a folder owned by your account");
    }
    if !directory && !metadata.is_file() && !metadata.is_dir() {
        bail!("Only regular files and folders can be sent");
    }
    Ok(())
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ReceivingPreferences {
    auto_accept_folder: Option<PathBuf>,
}
struct AutoAccept {
    directory: PathBuf,
    preferences: ReceivingPreferences,
    error: Option<String>,
}
impl AutoAccept {
    fn load(directory: &Path) -> Result<Self> {
        Self::validate_directory(directory)?;
        let path = directory.join("receiving.json");
        let preferences = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ReceivingPreferences::default()
            }
            Err(_) => bail!("Cannot inspect automatic receiving settings"),
            Ok(metadata) => {
                if !metadata.is_file()
                    || metadata.uid() != uid()
                    || metadata.mode() & 0o777 != 0o600
                    || metadata.nlink() != 1
                    || metadata.len() > MAX_RECEIVING_SETTINGS
                {
                    bail!("Automatic receiving settings must be a private regular file");
                }
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&path)
                    .map_err(|_| anyhow::anyhow!("Cannot read automatic receiving settings"))?;
                let mut bytes = Vec::new();
                file.take(MAX_RECEIVING_SETTINGS + 1)
                    .read_to_end(&mut bytes)?;
                if bytes.len() as u64 > MAX_RECEIVING_SETTINGS {
                    bail!("Automatic receiving settings exceeded their size limit");
                }
                let preferences: ReceivingPreferences = serde_json::from_slice(&bytes)
                    .map_err(|_| anyhow::anyhow!("Invalid automatic receiving settings"))?;
                if let Some(folder) = &preferences.auto_accept_folder {
                    Self::validate_name(folder)?;
                }
                preferences
            }
        };
        Ok(Self {
            directory: directory.into(),
            preferences,
            error: None,
        })
    }
    fn validate_directory(directory: &Path) -> Result<()> {
        safe_path(directory, true)?;
        if fs::metadata(directory)?.mode() & 0o777 != 0o700 {
            bail!("Automatic receiving settings require a private folder");
        }
        Ok(())
    }
    fn validate_name(folder: &Path) -> Result<()> {
        let value = folder
            .to_str()
            .context("Choose a folder with a valid name")?;
        if !folder.is_absolute()
            || value.len() > 4096
            || value.chars().any(char::is_control)
            || folder
                .components()
                .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
        {
            bail!("Choose an existing absolute destination folder");
        }
        Ok(())
    }
    fn probe_destination(folder: &Path) -> Result<()> {
        // This runs only for an explicit folder choice, never status polling.
        // Create exactly one empty private file and remove it before accepting
        // consent. create_new means an existing path is never changed.
        let probe = folder.join(format!(".northstar-write-check-{}", Uuid::new_v4()));
        let failure = || anyhow::Error::msg(DESTINATION_ACCESS_ERROR);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&probe)
            .map_err(|_| failure())?;
        drop(file);
        if fs::remove_file(&probe).is_err() {
            // Retry cleanup of only the file we successfully created. A failed
            // open never reaches here and must not remove an existing path.
            let _ = fs::remove_file(&probe);
            return Err(failure());
        }
        Ok(())
    }
    fn set(&mut self, folder: Option<PathBuf>, receiving: bool) -> Result<()> {
        if let Some(folder) = &folder {
            if !receiving {
                bail!("Turn on receiving before enabling automatic saving");
            }
            Self::validate_name(folder)?;
            safe_path(folder, true)?;
        }
        Self::validate_directory(&self.directory)?;
        if let Some(folder) = &folder {
            Self::probe_destination(folder)?;
        }
        let next = ReceivingPreferences {
            auto_accept_folder: folder,
        };
        let temporary = self
            .directory
            .join(format!(".receiving-{}.new", Uuid::new_v4()));
        let result = (|| -> Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&temporary)?;
            file.write_all(&serde_json::to_vec(&next)?)?;
            file.sync_all()?;
            fs::rename(&temporary, self.directory.join("receiving.json"))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
            bail!("Cannot save automatic receiving settings");
        }
        self.preferences = next;
        self.error = None;
        Ok(())
    }
    fn active(&self, receiving: bool) -> bool {
        receiving
            && self
                .preferences
                .auto_accept_folder
                .as_ref()
                .is_some_and(|folder| safe_path(folder, true).is_ok())
    }
    fn warning(&self) -> Option<String> {
        self.error.clone().or_else(|| {
            self.preferences.auto_accept_folder.as_ref()
                .filter(|folder| safe_path(folder, true).is_err())
                .map(|_| "The automatic saving folder is unavailable. Choose another folder or save incoming transfers manually.".into())
        })
    }
}

fn can_auto_accept(
    auth: &Arc<RwLock<AuthState>>,
    peer: IpAddr,
    receiving: bool,
    folder: Option<&Path>,
) -> bool {
    receiving
        && folder.is_some()
        && auth
            .read()
            .ok()
            .filter(|state| state.refreshed.elapsed() < Duration::from_secs(35))
            .is_some_and(|state| {
                state.value.peers.iter().any(|p| {
                    p.addresses.contains(&peer) && p.allow_send_files && p.always_accept_files
                })
            })
}

fn validate_source_tree(path: &Path, depth: usize, count: &mut usize) -> Result<()> {
    *count += 1;
    if *count > 4096 {
        bail!("The selected folders contain too many items for one transfer");
    }
    if depth > 5 {
        bail!("A transfer can contain up to five folder levels");
    }
    let metadata = fs::symlink_metadata(path).context("Cannot read the selected files")?;
    if metadata.file_type().is_symlink() {
        bail!("Remove symbolic links from the selected folder before sending");
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path).context("Cannot read the selected folder")? {
            validate_source_tree(
                &entry.context("Cannot read the selected folder")?.path(),
                depth + 1,
                count,
            )?;
        }
    } else if !metadata.is_file() {
        bail!("Only regular files and folders can be sent");
    }
    Ok(())
}

fn validate_download_tree(path: &Path, depth: usize, entries: &mut usize) -> Result<()> {
    *entries += 1;
    if depth > 6 || *entries > 4096 {
        bail!("The download folder contains unexpected items");
    }
    let metadata = fs::symlink_metadata(path).context("The download folder is unavailable")?;
    if metadata.file_type().is_symlink() || metadata.uid() != uid() {
        bail!("The download folder contains an unsafe item");
    }
    if metadata.is_dir() {
        if metadata.permissions().mode() & 0o777 != 0o700 {
            bail!("The download folder must remain private to your account");
        }
        for entry in fs::read_dir(path).context("Cannot inspect the download folder")? {
            validate_download_tree(
                &entry.context("Cannot inspect the download folder")?.path(),
                depth + 1,
                entries,
            )?;
        }
    } else if !metadata.is_file() {
        bail!("The download folder contains an unexpected item");
    }
    Ok(())
}

fn allowed(auth: &Arc<RwLock<AuthState>>, peer: IpAddr, incoming: bool) -> bool {
    auth.read()
        .ok()
        .filter(|a| a.refreshed.elapsed() < Duration::from_secs(35))
        .and_then(|a| {
            a.value
                .peers
                .iter()
                .find(|p| p.addresses.contains(&peer))
                .map(|p| {
                    if incoming {
                        p.allow_send_files
                    } else {
                        p.peer_allows_send_files
                    }
                })
        })
        .unwrap_or(false)
}
fn safe_remote_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
        && name.split('/').count() <= 6
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part.len() <= 255)
}

fn view<T: Transfer>(transfer: &T, direction: &'static str, state: &str) -> TransferView {
    let mut files: Vec<_> = transfer
        .files()
        .values()
        .map(|f| FileView {
            identifier: f.id().to_string(),
            name: f.subpath().to_string(),
            size: f.size(),
            transferred: 0,
            state: state.into(),
        })
        .collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    TransferView {
        identifier: transfer.id(),
        peer: transfer.peer(),
        direction,
        state: state.into(),
        files,
        destination: None,
    }
}
fn quarantine(path: &Path) -> Result<()> {
    safe_path(path, false)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| anyhow::anyhow!("Cannot protect the downloaded file"))?;
    if !file.metadata()?.is_file() {
        bail!("The downloaded item is not a regular file");
    }
    let timestamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let value = format!("0083;{timestamp:x};Northstar;{}", Uuid::new_v4());
    let name = b"com.apple.quarantine\0";
    let result = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            name.as_ptr().cast(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if result != 0 {
        bail!("Cannot apply macOS download protection");
    }
    Ok(())
}

fn terminal(state: &str) -> bool {
    matches!(
        state,
        "finished" | "canceled" | "rejected" | "failed" | "protection_failed"
    )
}
fn update_file(
    transfers: &mut Vec<TransferView>,
    id: Uuid,
    file_id: &str,
    state: &str,
    progress: Option<u64>,
) {
    if let Some(transfer) = transfers.iter_mut().find(|t| t.identifier == id) {
        // Buffered progress can arrive after cancellation or a final result.
        // It must not revive work or overwrite an already final file outcome.
        if terminal(&transfer.state) {
            return;
        }
        if let Some(file) = transfer.files.iter_mut().find(|f| f.identifier == file_id) {
            if terminal(&file.state) {
                return;
            }
            file.state = state.into();
            if let Some(bytes) = progress {
                file.transferred = bytes.min(file.size);
            }
            if state == "finished" {
                file.transferred = file.size;
            }
        }
        transfer.state = if transfer.files.iter().all(|f| f.state == "finished") {
            "finished"
        } else if transfer.files.iter().all(|f| terminal(&f.state)) {
            if transfer
                .files
                .iter()
                .any(|f| f.state == "protection_failed")
            {
                "protection_failed"
            } else if transfer.files.iter().all(|f| f.state == "rejected") {
                "rejected"
            } else if transfer.files.iter().all(|f| f.state == "canceled") {
                "canceled"
            } else {
                "failed"
            }
        } else if terminal(state) {
            // One file ending must not make the helper or GUI consider the
            // whole transfer finished while other files are still active.
            &transfer
                .files
                .iter()
                .find(|f| f.state == "transferring")
                .or_else(|| transfer.files.iter().find(|f| !terminal(&f.state)))
                .expect("a nonterminal file remains")
                .state
        } else {
            state
        }
        .into();
    }
}
fn insert_transfer(transfers: &mut Vec<TransferView>, value: TransferView) -> bool {
    if transfers.iter().any(|t| t.identifier == value.identifier) {
        return true;
    }
    while transfers.len() >= MAX_TRANSFERS {
        if let Some(i) = transfers.iter().position(|t| terminal(&t.state)) {
            transfers.remove(i);
        } else {
            return false;
        }
    }
    transfers.push(value);
    true
}

async fn accept_transfer(
    transfer_id: Uuid,
    destination: &Path,
    service: &mut Service,
    transfers: &mut Vec<TransferView>,
    auth: &Arc<RwLock<AuthState>>,
    receiving: bool,
) -> Result<()> {
    if !receiving {
        bail!("Enable receiving before accepting files");
    }
    safe_path(destination, true)?;
    let transfer = transfers
        .iter_mut()
        .find(|t| t.identifier == transfer_id)
        .context("Transfer is no longer available")?;
    if transfer.direction != "download" || !allowed(auth, transfer.peer, true) {
        bail!("This device does not have permission to send you files");
    }
    if terminal(&transfer.state) {
        bail!("This transfer has already ended");
    }
    // Only reuse a private folder this process created for this exact
    // transfer. A preexisting UUID folder is never implicit consent.
    let target = match &transfer.destination {
        Some(target) => {
            if target.parent() != Some(destination) {
                bail!("This transfer already has a download folder");
            }
            validate_download_tree(target, 0, &mut 0)?;
            target.clone()
        }
        None => {
            let target = destination.join(format!("Northstar-{transfer_id}"));
            fs::create_dir(&target).map_err(|_| {
                anyhow::anyhow!(
                    "Cannot create a private folder for this transfer. Choose another destination"
                )
            })?;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
            transfer.destination = Some(target.clone());
            target
        }
    };
    let target = target
        .to_str()
        .context("The download folder must have a valid name")?;
    let files: Vec<_> = transfer
        .files
        .iter()
        .filter(|f| !terminal(&f.state))
        .map(|f| f.identifier.clone())
        .collect();
    for file in files {
        service
            .download(transfer_id, &file.into(), target)
            .await
            .map_err(|_| anyhow::anyhow!("Cannot accept this file transfer"))?;
    }
    Ok(())
}

async fn handle_event(
    event: Event,
    service: &mut Service,
    transfers: &mut Vec<TransferView>,
    auth: &Arc<RwLock<AuthState>>,
    receiving: bool,
    auto_accept: &mut AutoAccept,
) {
    match event {
        Event::RequestReceived(t) => {
            let new_offer = !transfers
                .iter()
                .any(|transfer| transfer.identifier == t.id());
            if !receiving
                || !allowed(auth, t.peer(), true)
                || t.files()
                    .values()
                    .any(|f| !safe_remote_name(&f.subpath().to_string()))
                || t.files().len() > 128
                || !insert_transfer(transfers, view(t.as_ref(), "download", "waiting"))
            {
                let _ = service.cancel_all(t.id()).await;
            } else if new_offer
                && can_auto_accept(
                    auth,
                    t.peer(),
                    receiving,
                    auto_accept.preferences.auto_accept_folder.as_deref(),
                )
            {
                let folder = auto_accept
                    .preferences
                    .auto_accept_folder
                    .clone()
                    .expect("a folder is configured");
                if accept_transfer(t.id(), &folder, service, transfers, auth, receiving)
                    .await
                    .is_err()
                {
                    auto_accept.error = Some(
                        "This offer could not be saved automatically. Choose Save to select a folder.".into(),
                    );
                } else {
                    auto_accept.error = None;
                }
            }
        }
        Event::RequestQueued(t) => {
            insert_transfer(transfers, view(t.as_ref(), "upload", "queued"));
        }
        Event::FileUploadStarted(t, f, n) | Event::FileUploadProgress(t, f, n) => {
            update_file(transfers, t.id(), f.as_ref(), "transferring", Some(n))
        }
        Event::FileDownloadStarted(t, f, _, n) | Event::FileDownloadProgress(t, f, n) => {
            update_file(transfers, t.id(), f.as_ref(), "transferring", Some(n))
        }
        Event::FileUploadSuccess(t, f) => {
            update_file(transfers, t.id(), f.as_ref(), "finished", None)
        }
        Event::FileDownloadSuccess(t, f) => {
            let state = if quarantine(f.final_path.0.as_ref()).is_ok() {
                "finished"
            } else {
                "protection_failed"
            };
            update_file(transfers, t.id(), f.id.as_ref(), state, None);
        }
        Event::FileUploadFailed(t, f, _) => {
            update_file(transfers, t.id(), f.as_ref(), "failed", None)
        }
        Event::FileDownloadFailed(t, f, _) => {
            update_file(transfers, t.id(), f.as_ref(), "failed", None)
        }
        Event::FileUploadPaused {
            transfer_id,
            file_id,
        }
        | Event::FileDownloadPaused {
            transfer_id,
            file_id,
        } => update_file(transfers, transfer_id, file_id.as_ref(), "paused", None),
        Event::FileUploadRejected {
            transfer_id,
            file_id,
            ..
        }
        | Event::FileDownloadRejected {
            transfer_id,
            file_id,
            ..
        } => update_file(transfers, transfer_id, file_id.as_ref(), "rejected", None),
        Event::FileUploadThrottled {
            transfer_id,
            file_id,
            transferred,
        } => update_file(
            transfers,
            transfer_id,
            file_id.as_ref(),
            "queued",
            Some(transferred),
        ),
        Event::IncomingTransferCanceled(t, _) => {
            if let Some(x) = transfers.iter_mut().find(|x| x.identifier == t.id()) {
                if !terminal(&x.state) {
                    x.state = "canceled".into();
                }
            }
        }
        Event::OutgoingTransferCanceled(t, _) => {
            if let Some(x) = transfers.iter_mut().find(|x| x.identifier == t.id()) {
                if !terminal(&x.state) {
                    x.state = "canceled".into();
                }
            }
        }
        Event::OutgoingTransferFailed(t, _, _) => {
            if let Some(x) = transfers.iter_mut().find(|x| x.identifier == t.id()) {
                if !terminal(&x.state) {
                    x.state = "failed".into();
                }
            }
        }
        Event::OutgoingTransferDeferred { transfer, .. } => {
            if let Some(x) = transfers.iter_mut().find(|x| x.identifier == transfer.id()) {
                if !terminal(&x.state) {
                    x.state = "waiting_for_device".into();
                }
            }
        }
        Event::FileDownloadPending {
            transfer_id,
            file_id,
            ..
        } => update_file(transfers, transfer_id, file_id.as_ref(), "queued", None),
        _ => {}
    }
}

async fn request(
    request: Request,
    service: &mut Service,
    transfers: &mut Vec<TransferView>,
    auth: &Arc<RwLock<AuthState>>,
    config: &Arc<drop_config::DropConfig>,
    receiving: &mut bool,
    auto_accept: &mut AutoAccept,
) -> Result<bool> {
    match request {
        Request::Status {} => {}
        Request::Receiving { enabled } => {
            *receiving = enabled;
            if !enabled {
                let incoming: Vec<_> = transfers
                    .iter()
                    .filter(|t| t.direction == "download" && !terminal(&t.state))
                    .map(|t| t.identifier)
                    .collect();
                for id in incoming {
                    let _ = service.cancel_all(id).await;
                }
            }
        }
        Request::AutoAccept { destination } => auto_accept.set(destination, *receiving)?,
        Request::Stop {} => return Ok(true),
        Request::Refresh {} => service.network_refresh(),
        Request::Send { peer, paths } => {
            if !allowed(auth, peer, false) {
                bail!("This device has not granted permission to receive your files");
            }
            if paths.is_empty()
                || paths.len() > 128
                || transfers.iter().filter(|t| !terminal(&t.state)).count() >= MAX_TRANSFERS
            {
                bail!("Choose between one and 128 files, or finish an active transfer first");
            }
            let mut count = 0;
            let mut gather = file::GatherCtx::new(config);
            for path in paths {
                safe_path(&path, false)?;
                validate_source_tree(&path, 0, &mut count)?;
                gather
                    .gather_from_path(path)
                    .map_err(|_| anyhow::anyhow!("Cannot prepare the selected files"))?;
            }
            let transfer = drop_transfer::OutgoingTransfer::new(peer, gather.take(), config)
                .map_err(|_| anyhow::anyhow!("Cannot prepare this file transfer"))?;
            insert_transfer(transfers, view(&transfer, "upload", "queued"));
            service.send_request(transfer).await;
        }
        Request::Accept {
            transfer_id,
            destination,
        } => {
            accept_transfer(
                transfer_id,
                &destination,
                service,
                transfers,
                auth,
                *receiving,
            )
            .await?;
        }
        Request::Reject { transfer_id } | Request::Cancel { transfer_id } => {
            if !transfers.iter().any(|t| t.identifier == transfer_id) {
                bail!("Transfer is no longer available");
            }
            service
                .cancel_all(transfer_id)
                .await
                .map_err(|_| anyhow::anyhow!("Cannot cancel this transfer"))?;
        }
    }
    Ok(false)
}

async fn read_request(stream: &mut AsyncStream) -> Result<Request> {
    let limited = tokio::io::AsyncReadExt::take(stream, (MAX_FRAME + 1) as u64);
    let mut bytes = Vec::new();
    let mut limited = BufReader::new(limited);
    tokio::time::timeout(
        Duration::from_secs(3),
        limited.read_until(b'\n', &mut bytes),
    )
    .await
    .context("Transfer request timed out")?
    .context("Cannot read transfer request")?;
    if bytes.len() > MAX_FRAME || !bytes.ends_with(b"\n") {
        bail!("Transfer request is too large or incomplete");
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid file transfer request"))
}

async fn serve(data: &Path) -> Result<()> {
    if uid() == 0 {
        bail!("File transfers must run as your signed-in account, never root");
    }
    unsafe {
        libc::umask(0o077);
    }
    fs::create_dir_all(data).context("Cannot create file transfer settings folder")?;
    safe_path(data, true)?;
    fs::set_permissions(data, fs::Permissions::from_mode(0o700))?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(data.join("transfer.lock"))?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("File transfer service is already running");
    }
    let mut auto_accept = AutoAccept::load(data)?;
    let socket = data.join("transfer.sock");
    if let Ok(meta) = fs::symlink_metadata(&socket) {
        if meta.uid() != uid() || !std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()) {
            bail!("The transfer socket path is occupied");
        }
        fs::remove_file(&socket)?;
    }
    let mut auth_reader = BufReader::new(auth_pipe()?);
    let value = tokio::time::timeout(Duration::from_secs(5), read_auth_frame(&mut auth_reader))
        .await
        .context("File transfer authentication timed out")??;
    let (auth_tx, mut auth_rx) = mpsc::channel(1);
    let auth_task = tokio::spawn(async move {
        loop {
            match read_auth_frame(&mut auth_reader).await {
                Ok(value) => {
                    if auth_tx.send(Some(value)).await.is_err() {
                        break;
                    }
                }
                Err(_) => {
                    let _ = auth_tx.send(None).await;
                    break;
                }
            }
        }
    });
    let address = *value
        .addresses
        .iter()
        .find(|ip| mesh_ip(**ip))
        .context("Meshnet has no usable file transfer address")?;
    let auth_state = Arc::new(RwLock::new(AuthState {
        value,
        refreshed: Instant::now(),
    }));
    let private_state = auth_state.clone();
    let public_state = auth_state.clone();
    let keys = Arc::new(auth::Context::new(
        move || {
            let state = private_state.read().ok()?;
            if state.refreshed.elapsed() > Duration::from_secs(35) {
                return None;
            }
            Some(drop_auth::SecretKey::from(key(&state.value.private_key)?))
        },
        move |peer| {
            let state = public_state.read().ok()?;
            if state.refreshed.elapsed() > Duration::from_secs(35) {
                return None;
            }
            let peer = state.value.peers.iter().find(|p| {
                p.addresses.contains(&peer) && (p.allow_send_files || p.peer_allows_send_files)
            })?;
            Some(drop_auth::PublicKey::from(key(&peer.public_key)?))
        },
    ));
    let logger = slog::Logger::root(slog::Discard, slog::o!());
    // No analytics implementation is enabled. Discard all dependency logs: they
    // contain private filenames, peer addresses and crypto context.
    let storage = Arc::new(
        drop_storage::Storage::new(logger.clone(), ":memory:")
            .map_err(|_| anyhow::anyhow!("Cannot initialize file transfer storage"))?,
    );
    let config = Arc::new(drop_config::DropConfig {
        transfer_file_limit: 128,
        auto_retry_interval: None,
        ..Default::default()
    });
    let (tx, mut events) = mpsc::unbounded_channel::<(Event, SystemTime)>();
    let mut service = Service::start(
        address,
        storage.clone(),
        tx,
        logger,
        config.clone(),
        drop_analytics::moose_mock(),
        keys,
        Instant::now(),
        None,
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "Cannot start transfers. The Meshnet address or transfer port may be unavailable"
        )
    })?;
    let listener = UnixListener::bind(&socket).context("Cannot create local transfer socket")?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let mut transfers: Vec<TransferView> = Vec::new();
    let mut receiving = false;
    let mut idle = IdleShutdown::new(Instant::now());
    let mut idle_check = tokio::time::interval(Duration::from_secs(1));
    idle_check.tick().await;
    let mut dispatch = drop_transfer::StorageDispatch::new(&storage);
    let mut refresh = tokio::time::interval(Duration::from_secs(15));
    refresh.tick().await;
    let shutdown = tokio::signal::ctrl_c();
    tokio::pin!(shutdown);
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut stopping_client = None;
    loop {
        tokio::select! {
            _=&mut shutdown=>break,
            _=term.recv()=>break,
            _=idle_check.tick()=>{},
            _=refresh.tick()=>{
                if auth_state.read().map(|a|a.refreshed.elapsed()>Duration::from_secs(35)).unwrap_or(true){break;}
                let retired:Vec<_>=storage.transfers_since(0).await.into_iter().filter(|t|!transfers.iter().any(|v|v.identifier==t.id)).map(|t|t.id.to_string()).collect();
                storage.purge_transfers(&retired).await;
                storage.cleanup_garbage_transfers().await;
            },
            update=auth_rx.recv()=>{
                match update {
                    Some(Some(value)) if value.addresses.contains(&address)=>{
                        let same_key=auth_state.read().map(|state|state.value.private_key==value.private_key).unwrap_or(false);
                        if !same_key{break;}
                        if let Ok(mut state)=auth_state.write(){state.value=value;state.refreshed=Instant::now();}
                        let revoked:Vec<_>=transfers.iter().filter(|t|!terminal(&t.state)&&!allowed(&auth_state,t.peer,t.direction=="download")).map(|t|t.identifier).collect();
                        for id in revoked{let _=service.cancel_all(id).await;}
                        service.network_refresh();
                    },
                    _=>break
                }
            },
            Some((event,_))=events.recv()=>{dispatch.handle_event(&event).await;handle_event(event,&mut service,&mut transfers,&auth_state,receiving,&mut auto_accept).await;},
            accepted=listener.accept()=>{
                let (mut stream,_)=accepted.context("Cannot accept file transfer request")?;
                let authorized=async_peer_uid(&stream).map(|owner|owner==uid()||owner==0).unwrap_or(false);
                if !authorized{continue;}
                let result=match read_request(&mut stream).await {
                    Ok(req)=>{
                        let keep_alive=!matches!(&req,Request::Status {});
                        let result=request(req,&mut service,&mut transfers,&auth_state,&config,&mut receiving,&mut auto_accept).await;
                        if keep_alive && result.is_ok() {idle.command_received(Instant::now());}
                        result
                    },
                    Err(error)=>Err(error)
                };
                let stop=result.as_ref().copied().unwrap_or(false);
                if stop {stopping_client=Some(stream);break;}
                let response=Response{ok:result.is_ok(),receiving,auto_accept_folder:auto_accept.preferences.auto_accept_folder.clone(),auto_accept_active:auto_accept.active(receiving),auto_accept_error:auto_accept.warning(),error:result.err().map(|e|e.to_string()),transfers:transfers.clone()};
                if let Ok(mut bytes)=serde_json::to_vec(&response){bytes.push(b'\n');let _=tokio::time::timeout(Duration::from_secs(3),stream.write_all(&bytes)).await;}
            },
        }
        if idle.should_stop(
            Instant::now(),
            receiving,
            transfers.iter().any(|t| !terminal(&t.state)),
        ) {
            break;
        }
    }
    // Revoke authentication before draining transfers during shutdown.
    if let Ok(mut state) = auth_state.write() {
        state.value.private_key.zeroize();
        state.value.peers.clear();
    }
    drop(listener);
    auth_task.abort();
    service.stop().await;
    fs::remove_file(&socket).ok();
    if let Some(mut stream) = stopping_client {
        let mut bytes = serde_json::to_vec(&Response {
            ok: true,
            receiving: false,
            auto_accept_folder: auto_accept.preferences.auto_accept_folder.clone(),
            auto_accept_active: false,
            auto_accept_error: auto_accept.warning(),
            error: None,
            transfers,
        })?;
        bytes.push(b'\n');
        let _ = tokio::time::timeout(Duration::from_secs(3), stream.write_all(&bytes)).await;
    }
    drop(lock);
    Ok(())
}

fn default_data() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("HOME").context("Home folder is unavailable")?)
            .join("Library/Application Support/Northstar"),
    )
}
fn client(data: &Path) -> Result<()> {
    let mut input = String::new();
    std::io::stdin()
        .lock()
        .take((MAX_FRAME + 1) as u64)
        .read_to_string(&mut input)?;
    if input.len() > MAX_FRAME {
        bail!("Transfer request is too large");
    }
    let _: Request = serde_json::from_str(&input).context("Invalid file transfer request")?;
    let mut stream = UnixStream::connect(data.join("transfer.sock"))
        .context("File transfer service is not running")?;
    let owner = peer_uid(&stream)?;
    if owner != uid() {
        bail!("Cannot authenticate file transfer service");
    }
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(input.trim().as_bytes())?;
    stream.write_all(b"\n")?;
    let mut response = String::new();
    std::io::BufReader::new(stream)
        .take(8 * 1024 * 1024)
        .read_to_string(&mut response)?;
    let _: serde_json::Value =
        serde_json::from_str(&response).context("Invalid file transfer service response")?;
    print!("{response}");
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("northstar-transfer: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "--help".into());
    if command == "--version" {
        println!("northstar-transfer {VERSION}");
        return Ok(());
    }
    if command == "--help" {
        println!("northstar-transfer serve --auth-stdin [--data-dir PATH]\nnorthstar-transfer request [--data-dir PATH]\n\nThe request command reads one JSON operation from standard input.");
        return Ok(());
    }
    let mut data = default_data()?;
    let mut auth_stdin = false;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--auth-stdin" => auth_stdin = true,
            "--data-dir" => data = args.next().context("Missing helper option value")?.into(),
            _ => bail!("Unknown file transfer helper option"),
        }
    }
    match command.as_str() {
        "serve" if auth_stdin => serve(&data).await,
        "serve" => bail!(
            "The networking service must start file transfers with a private authentication pipe"
        ),
        "request" => tokio::task::block_in_place(|| client(&data)),
        _ => bail!("Use serve or request"),
    }
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "main_transfer_integration.rs"]
mod transfer_integration;
