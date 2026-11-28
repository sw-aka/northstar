//! Launch file transfers without exporting the Meshnet key through the public
//! control socket. The root parent supplies authentication over an anonymous
//! pipe, then the helper drops all work when that pipe closes.
use anyhow::{bail, Context, Result};
use std::{
    fs,
    io::Write,
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, process::CommandExt},
    },
    process::{Child, Command, Stdio},
};

pub const HELPER: &str = "/Library/PrivilegedHelperTools/dev.northstar.transfer";
pub struct TransferHost {
    child: Option<Child>,
    owner: u32,
}
impl TransferHost {
    pub fn new(owner: u32) -> Self {
        Self { child: None, owner }
    }
    pub fn running(&mut self) -> bool {
        if self
            .child
            .as_mut()
            .is_some_and(|c| c.try_wait().is_ok_and(|status| status.is_none()))
        {
            true
        } else {
            self.child = None;
            false
        }
    }
    pub fn start(&mut self, auth: &[u8]) -> Result<()> {
        if self.running() {
            return self.update(auth);
        }
        for path in std::path::Path::new(HELPER).ancestors() {
            let m = fs::symlink_metadata(path)
                .context("Install or update Northstar's file transfer helper from Account")?;
            if m.file_type().is_symlink() || m.uid() != 0 || m.mode() & 0o022 != 0 {
                bail!("The installed transfer helper path is not protected");
            }
        }
        if !Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", HELPER])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success()
        {
            bail!("The installed file transfer helper has an invalid signature");
        }
        let (home, gid) = unsafe {
            let account = libc::getpwuid(self.owner);
            if account.is_null() {
                bail!("The client account is unavailable");
            }
            (
                std::ffi::CStr::from_ptr((*account).pw_dir)
                    .to_string_lossy()
                    .into_owned(),
                (*account).pw_gid,
            )
        };
        let mut command = Command::new(HELPER);
        command
            .args(["serve", "--auth-stdin"])
            .uid(self.owner)
            .gid(gid)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.child = Some(
            command
                .spawn()
                .context("Cannot start the file transfer helper")?,
        );
        let child = self.child.as_ref().context("The transfer helper stopped")?;
        if !hardened(child.id()) {
            let _ = self.stop();
            bail!("The file transfer helper must use hardened runtime signing");
        }
        let fd = self
            .child
            .as_ref()
            .and_then(|c| c.stdin.as_ref())
            .context("Cannot open private transfer channel")?
            .as_raw_fd();
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            let _ = self.stop();
            bail!("Cannot configure the private transfer channel");
        }
        if let Err(error) = self.update(auth) {
            let _ = self.stop();
            return Err(error);
        }
        Ok(())
    }
    pub fn update(&mut self, auth: &[u8]) -> Result<()> {
        if auth.len() > 65535 {
            bail!("The Meshnet file context is too large");
        }
        let input = self
            .child
            .as_mut()
            .and_then(|c| c.stdin.as_mut())
            .context("File transfers are stopped")?;
        let mut frame = auth.to_vec();
        frame.push(b'\n');
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut offset = 0;
        while offset < frame.len() {
            match input.write(&frame[offset..]) {
                Ok(0) => bail!("The transfer helper stopped"),
                Ok(count) => offset += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(_) => bail!("The transfer helper is not responding"),
            }
        }
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => return Ok(()),
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(20))
                    }
                    _ => {
                        let _ = child.kill();
                        child.wait().context("Cannot stop file transfers")?;
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }
}
impl Drop for TransferHost {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
fn hardened(pid: u32) -> bool {
    extern "C" {
        fn csops(
            pid: libc::pid_t,
            operation: u32,
            data: *mut libc::c_void,
            size: usize,
        ) -> libc::c_int;
    }
    let mut flags = 0u32;
    if unsafe {
        csops(
            pid as i32,
            0,
            (&mut flags as *mut u32).cast(),
            std::mem::size_of_val(&flags),
        )
    } != 0
    {
        return false;
    }
    let required = 0x1 | 0x100 | 0x200 | 0x2000 | 0x10000;
    flags & required == required && flags & (0x4 | 0x20 | 0x10000000) == 0
}
