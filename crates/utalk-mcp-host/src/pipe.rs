//! Per-installation local IPC: a Windows named pipe or a macOS Unix socket,
//! restricted to the current user, independently of the per-client capability.
//! One authenticated request per connection.
use super::{BAD_QUERY, DENIED, Store, query};
use serde_json::{Value, json};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{Semaphore, SemaphorePermit},
    time::Instant,
};
use zeroize::Zeroizing;

#[cfg(windows)]
mod named_pipe;
#[cfg(target_os = "macos")]
mod unix_socket;
#[cfg(windows)]
pub(super) use named_pipe::{Client, start};
#[cfg(target_os = "macos")]
pub(super) use unix_socket::{Client, start};

fn register(client: Option<Client>, store: &Store, req: &query::Request) -> Result<(), String> {
    let (grant, version) = store.authenticate(&req.token)?;
    let mut l = store.live.lock().unwrap();
    if l.version != version || !l.registry.enabled {
        return Err(DENIED.into());
    }
    if let Some(current) = client {
        let clients = l.clients.entry(grant.id).or_default();
        clients.retain(|old| old.pid != current.pid && old.running());
        if clients.len() < 16 {
            clients.push(current);
        }
    }
    Ok(())
}

const WORKERS: usize = 8;

/// Delay before retrying after a listener error that does not invalidate the
/// endpoint, such as running out of descriptors. Doubles up to 2 s.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
struct Backoff(Duration);
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
impl Backoff {
    const FIRST: Duration = Duration::from_millis(100);
    const MAX: Duration = Duration::from_secs(2);

    fn new() -> Self {
        Self(Self::FIRST)
    }

    fn reset(&mut self) {
        self.0 = Self::FIRST;
    }

    fn next(&mut self) -> Duration {
        let delay = self.0;
        self.0 = (self.0 * 2).min(Self::MAX);
        delay
    }

    async fn wait(&mut self) {
        tokio::time::sleep(self.next()).await;
    }
}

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

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    mut pipe: S,
    client: Option<Client>,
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
            register(client, store, &req)?;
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

async fn respond(
    pipe: &mut (impl AsyncWrite + Unpin),
    result: Result<Value, String>,
) -> io::Result<()> {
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
fn backoff_doubles_and_is_capped() {
    let mut b = Backoff::new();
    for expected in [100, 200, 400, 800, 1600, 2000, 2000] {
        assert_eq!(b.next(), Duration::from_millis(expected));
    }
    b.reset();
    assert_eq!(b.next(), Backoff::FIRST);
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
