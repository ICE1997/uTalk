//! Per-installation macOS IPC. The socket lives in the per-user temporary
//! directory (mode 0700) with mode 0600, and every peer must run as the
//! current user, independently of the per-client capability.
use super::{Store, WORKERS};
use std::{
    io,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    net::{UnixListener, UnixStream},
    sync::Semaphore,
    task::{JoinHandle, JoinSet},
};

/// Tracks the process that sent a request. Unlike a Windows process handle a
/// PID can be reused, so this only drives the "connected" indicator.
pub(crate) struct Client {
    pub(super) pid: u32,
}
impl Client {
    pub fn running(&self) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(self.pid as libc::pid_t, 0) == 0 }
    }
    fn from_stream(stream: &UnixStream) -> Option<Self> {
        let cred = stream.peer_cred().ok()?;
        Some(Self {
            pid: u32::try_from(cred.pid()?).ok()?,
        })
    }
}

/// Must match `crates/utalk-mcp/src/bridge.rs`.
pub(crate) fn address(endpoint: &str) -> io::Result<PathBuf> {
    let mut buf = vec![0u8; 1024];
    // SAFETY: the buffer is writable for its advertised length.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    let dir = if n > 0 && n <= buf.len() {
        PathBuf::from(String::from_utf8_lossy(&buf[..n - 1]).into_owned())
    } else {
        std::env::temp_dir()
    };
    let path = dir.join(format!("utalk.mcp.v1.{endpoint}.sock"));
    // sockaddr_un.sun_path holds 104 bytes including the terminator.
    if path.as_os_str().len() >= 104 {
        return Err(io::Error::other("临时目录路径过长，无法创建 MCP 套接字"));
    }
    Ok(path)
}

// Equivalent to `first_pipe_instance`: never take over a socket another
// running uTalk answers on. Only a stale socket file may be replaced.
fn bind(path: &Path) -> io::Result<UnixListener> {
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return Err(io::ErrorKind::AddrInUse.into());
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(path)?,
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

// Removing the socket when the listener task ends or is aborted lets the MCP
// bridge report "offline" immediately instead of connecting to nothing.
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(crate) fn start(endpoint: &str, store: Arc<Store>) -> io::Result<JoinHandle<()>> {
    let path = address(endpoint)?;
    let listener = bind(&path)?;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    Ok(tokio::spawn(async move {
        let _cleanup = Cleanup(path);
        let mut workers = JoinSet::new();
        let attachments = Arc::new(Semaphore::new(WORKERS / 2));
        loop {
            while workers.try_join_next().is_some() {}
            if workers.len() >= WORKERS {
                workers.join_next().await;
            }
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            if !stream.peer_cred().is_ok_and(|c| c.uid() == me) {
                continue;
            }
            let who = Client::from_stream(&stream);
            let owner = store.clone();
            let slots = attachments.clone();
            workers.spawn(async move {
                let _ = super::exchange(stream, who, &owner, &slots).await;
            });
        }
        let mut live = store.live.lock().unwrap();
        store.failed(&mut live, "MCP 套接字已断开，请重新启用".into());
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_sockets_are_replaced_but_live_ones_and_other_files_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap();
        rt.block_on(async {
            let live = bind(&path).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            assert_eq!(bind(&path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
            drop(live);
            // The file remains after the listener closes and must be reusable.
            bind(&path).unwrap();
        });
        let other = dir.path().join("plain");
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(
            bind(&other).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn address_fits_in_sockaddr_un() {
        let path = address(&"a".repeat(32)).unwrap();
        assert!(path.as_os_str().len() < 104);
        assert!(path.ends_with(format!("utalk.mcp.v1.{}.sock", "a".repeat(32))));
    }
}
