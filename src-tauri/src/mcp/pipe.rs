//! Per-installation Windows IPC. Reject remote opens and grant only the
//! current Windows user access, independently of the per-client capability.
use super::{BAD_QUERY, DENIED, Store, query};
use serde_json::{Value, json};
use std::sync::Arc;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{from_mut, null_mut},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::{Semaphore, SemaphorePermit},
    task::{JoinHandle, JoinSet},
    time::Instant,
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
use zeroize::Zeroizing;

// A one-shot pipe connection may already be gone when the settings page
// refreshes. A wait-only handle tracks the original process even if a PID is reused.
pub(super) struct Client {
    pid: u32,
    handle: OwnedHandle,
}
impl Client {
    pub fn running(&self) -> bool {
        // SAFETY: A zero timeout just observes the process handle we own.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
    fn from_pipe(pipe: &NamedPipeServer) -> Option<Self> {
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
fn register(pipe: &NamedPipeServer, store: &Store, req: &query::Request) -> Result<(), String> {
    let (grant, version) = store.authenticate(&req.token)?;
    let mut l = store.live.lock().unwrap();
    if l.version != version || !l.registry.enabled {
        return Err(DENIED.into());
    }
    if let Some(current) = Client::from_pipe(pipe) {
        let clients = l.clients.entry(grant.id).or_default();
        clients.retain(|old| old.pid != current.pid && old.running());
        if clients.len() < 16 {
            clients.push(current);
        }
    }
    Ok(())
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

const WORKERS: usize = 8;

// At most half the connections can wait for file hashing or subscriptions. The desktop
// separately limits blocking file reads, including any still finishing on timeout.
fn reserve<'a>(slots: &'a Semaphore, tool: &str) -> Result<Option<SemaphorePermit<'a>>, String> {
    if matches!(tool, query::ATTACHMENT | "retry_send" | query::WAIT) {
        Ok(Some(
            slots
                .try_acquire()
                .map_err(|_| "长时间请求繁忙，请稍后再试")?,
        ))
    } else {
        Ok(None)
    }
}

pub(super) fn start(endpoint: &str, store: Arc<Store>) -> io::Result<JoinHandle<()>> {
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
            let owner = store.clone();
            let slots = attachments.clone();
            workers.spawn(async move {
                let _ = exchange(client, &owner, &slots).await;
            });
        }
        let mut live = store.live.lock().unwrap();
        store.failed(&mut live, "MCP 管道已断开，请重新启用".into());
    }))
}

async fn exchange(
    mut pipe: NamedPipeServer,
    store: &Arc<Store>,
    slots: &Semaphore,
) -> io::Result<()> {
    let start = Instant::now();
    let mut line = Zeroizing::new(Vec::new());
    tokio::time::timeout(
        Duration::from_secs(2),
        BufReader::new(&mut pipe)
            .take(16385)
            .read_until(b'\n', &mut line),
    )
    .await
    .map_err(|_| io::ErrorKind::TimedOut)??;
    if line.len() > 16384 || line.last() != Some(&b'\n') {
        return Ok(());
    }
    let request = serde_json::from_slice::<query::Request>(&line)
        .map_err(|_| BAD_QUERY.to_owned())
        .and_then(|req| {
            register(&pipe, store, &req)?;
            let permit = reserve(slots, &req.tool)?;
            Ok((req, permit))
        });
    drop(line);
    // The original 9 s covers 2 s for reading, 6 s for dispatch and 1 s
    // for replying. Only admitted attachment and subscription requests extend that deadline.
    let budget = request
        .as_ref()
        .map_or(query::QUERY_TIMEOUT, |(r, _)| r.timeout());
    tokio::time::timeout_at(start + budget + Duration::from_secs(3), async {
        let result = match request {
            Err(e) => Err(e),
            Ok((r, _)) if r.tool == "_session" => Ok(json!({})),
            Ok((r, _permit)) => store.dispatch(r).await,
        };
        respond(&mut pipe, result).await
    })
    .await
    .map_err(|_| io::ErrorKind::TimedOut)?
}

async fn respond(pipe: &mut NamedPipeServer, result: Result<Value, String>) -> io::Result<()> {
    let reply = match result {
        Ok(data) => json!({"ok":true,"data":data}),
        Err(error) => json!({"ok":false,"error":error}),
    };
    let mut bytes = Zeroizing::new(serde_json::to_vec(&reply)?);
    if bytes.len() >= 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    bytes.push(b'\n');
    pipe.write_all(&bytes).await?;
    pipe.flush().await
}

#[test]
fn attachment_deadlines_and_slots_leave_regular_requests_available() {
    let slots = Semaphore::new(WORKERS / 2);
    let permits: Vec<_> = (0..WORKERS / 2)
        .map(|_| reserve(&slots, "send_attachment").unwrap().unwrap())
        .collect();
    assert!(reserve(&slots, "send_attachment").is_err());
    assert!(reserve(&slots, "wait_for_events").is_err());
    assert!(reserve(&slots, "retry_send").is_err());
    let mut request = query::Request {
        token: String::new(),
        tool: "send_attachment".into(),
        args: json!({}),
    };
    assert_eq!(request.timeout(), Duration::from_secs(45));
    request.tool = "retry_send".into();
    assert_eq!(request.timeout(), Duration::from_secs(45));
    for tool in [
        "get_messages",
        "send_message",
        "list_attachment_roots",
        "list_sends",
        "_session",
    ] {
        request.tool = tool.into();
        assert_eq!(request.timeout(), Duration::from_secs(6));
        assert!(reserve(&slots, tool).unwrap().is_none());
    }
    drop(permits);
    assert!(reserve(&slots, "send_attachment").unwrap().is_some());
}
