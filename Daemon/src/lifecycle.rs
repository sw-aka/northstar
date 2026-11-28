use anyhow::{bail, Context, Result};
use std::{
    fs,
    os::{
        fd::FromRawFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    path::{Path, PathBuf},
};

extern "C" {
    fn launch_activate_socket(
        name: *const libc::c_char,
        fds: *mut *mut libc::c_int,
        count: *mut libc::size_t,
    ) -> libc::c_int;
}

pub fn activated_listener() -> Result<Option<UnixListener>> {
    let mut fds = std::ptr::null_mut();
    let mut count = 0;
    let error = unsafe { launch_activate_socket(c"Control".as_ptr(), &mut fds, &mut count) };
    if error == libc::ENOENT || error == libc::ESRCH {
        return Ok(None);
    }
    if error != 0 {
        bail!("Cannot activate the launchd control socket: {error}");
    }
    if fds.is_null() {
        bail!("launchd returned no socket descriptors");
    }
    let listener = unsafe {
        let descriptors = std::slice::from_raw_parts(fds, count);
        let listener = if count == 1 {
            Some(UnixListener::from_raw_fd(descriptors[0]))
        } else {
            for fd in descriptors {
                libc::close(*fd);
            }
            None
        };
        libc::free(fds.cast());
        listener
    };
    Ok(Some(
        listener.context("Expected one launchd control socket")?,
    ))
}

// The root-owned marker lets read-only clients avoid waking a stopped service.
// It contains no account data. Socket peer credentials remain authoritative.
pub struct RunMarker(PathBuf);
impl RunMarker {
    pub fn new(socket: &Path) -> Result<Self> {
        let path = socket.with_extension("pid");
        let temp = socket.with_extension("pid.new");
        fs::write(&temp, format!("{}\n", std::process::id()))?;
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o644))?;
        fs::rename(temp, &path)?;
        Ok(Self(path))
    }
}
impl Drop for RunMarker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
