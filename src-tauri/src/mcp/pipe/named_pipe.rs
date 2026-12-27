//! Per-installation Windows IPC. Reject remote opens and grant only the
//! current Windows user access, independently of the per-client capability.
use super::{Store, WORKERS};
use std::sync::Arc;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{from_mut, null_mut},
};
use tokio::{
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::Semaphore,
    task::{JoinHandle, JoinSet},
};
use windows::core::PCWSTR;
use windows_sys::Win32::{
    Foundation::{LocalFree, WAIT_TIMEOUT},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::{
        Pipes::GetNamedPipeClientProcessId,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
};

// A one-shot pipe connection may already be gone when the settings page
// refreshes. A wait-only handle tracks the original process even if a PID is reused.
pub(crate) struct Client {
    pub(super) pid: u32,
    handle: OwnedHandle,
}
impl Client {
    pub fn running(&self) -> bool {
        // SAFETY: A zero timeout just observes the process handle we own.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
    pub(super) fn from_pipe(pipe: &NamedPipeServer) -> Option<Self> {
        let mut pid = 0;
        // SAFETY: The borrowed pipe remains open. The returned non-null process
        // handle is owned exactly once and only grants synchronization.
        unsafe {
            if GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                return None;
            }
            Some(Self {
                pid,
                handle: OwnedHandle::from_raw_handle(handle),
            })
        }
    }
}
fn descriptor() -> io::Result<Vec<u16>> {
    let mut token = null_mut();
    // SAFETY: We query the current process's token, own the returned handle,
    // and provide pointer-aligned storage for TOKEN_USER and its trailing SID.
    // The converted SID string is copied before LocalFree.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut raw = [0usize; 64];
        let mut size = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            raw.as_mut_ptr().cast(),
            size_of_val(&raw) as u32,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let user = &*raw.as_ptr().cast::<TOKEN_USER>();
        let mut sid = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let name = PCWSTR(sid).to_string();
        LocalFree(sid.cast());
        let sid = name.map_err(io::Error::other)?;
        Ok(format!("D:P(A;;GA;;;{sid})\0").encode_utf16().collect())
    }
}
fn server(name: &str, sddl: &[u16], first: bool) -> io::Result<NamedPipeServer> {
    let mut descriptor = null_mut();
    // SAFETY: The NUL-terminated SDDL is local and immutable. CreateNamedPipeW
    // copies the descriptor before returning. Neither pointer crosses an await.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, from_mut(&mut attrs).cast());
        LocalFree(descriptor);
        result
    }
}

pub(crate) fn start(endpoint: &str, store: Arc<Store>) -> io::Result<JoinHandle<()>> {
    let name = format!(r"\\.\pipe\utalk.mcp.v1.{endpoint}");
    let acl = descriptor()?;
    let mut listener = server(&name, &acl, true)?;
    Ok(tokio::spawn(async move {
        let mut workers = JoinSet::new();
        let attachments = Arc::new(Semaphore::new(WORKERS / 2));
        loop {
            while workers.try_join_next().is_some() {}
            if workers.len() >= WORKERS {
                workers.join_next().await;
            }
            if listener.connect().await.is_err() {
                break;
            }
            // Reserve a new instance before releasing the previous one.
            let Ok(next) = server(&name, &acl, false) else {
                break;
            };
            let client = std::mem::replace(&mut listener, next);
            let who = Client::from_pipe(&client);
            let owner = store.clone();
            let slots = attachments.clone();
            workers.spawn(async move {
                let _ = super::exchange(client, who, &owner, &slots).await;
            });
        }
        let mut live = store.live.lock().unwrap();
        store.failed(&mut live, "MCP 管道已断开，请重新启用".into());
    }))
}
