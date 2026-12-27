//! One authenticated request per connection. Opening the database here would bypass
//! the desktop lock, permission checks and revocation.
use crate::tools::{WAIT, is_hex, valid_event_cursor, writes};
use rmcp::model::JsonObject;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct Bridge {
    pipe: String,
    token: Arc<Zeroizing<String>>,
}

#[derive(Serialize)]
struct Request<'a> {
    token: &'a str,
    tool: &'a str,
    args: &'a JsonObject,
}

#[derive(Deserialize)]
struct Reply {
    ok: bool,
    data: Option<Value>,
    error: Option<String>,
}

// Project wakeups onto the four notification fields, even if a newer desktop
// adds more payload. The caller must use authorized queries to read messages.
#[derive(Deserialize, Serialize)]
struct Wakeup {
    cursor: String,
    events: Vec<String>,
    reset: bool,
    timed_out: bool,
}

const MAX_REPLY: usize = 1024 * 1024;
const SESSION: &str = "_session";
const ATTACHMENT: &str = "send_attachment";
const RETRY: &str = "retry_send";
const UNKNOWN: &str = "操作结果未知，请先用 list_sends 或 get_send_status 核对，切勿自动重发";
const INVALID: &str = "uTalk 返回的数据无效";
const OFFLINE: &str = "无法连接桌面端，请确认 uTalk 已启动并开启 MCP 服务";

fn call_timeout(tool: &str) -> Duration {
    Duration::from_secs(match tool {
        SESSION => 2,
        // The desktop allows 45 s for file verification plus 3 s for pipe I/O.
        ATTACHMENT | RETRY => 55,
        // Up to 20 s of polling, plus connection and desktop IPC overhead.
        WAIT => 30,
        _ => 10,
    })
}

impl Bridge {
    pub fn new(endpoint: String, token: Zeroizing<String>) -> Result<Self, &'static str> {
        if !is_hex(&endpoint, 32) || !is_hex(&token, 64) {
            return Err("uTalk 端点或令牌格式无效，请重新复制客户端配置");
        }
        Ok(Self {
            pipe: address(&endpoint),
            token: Arc::new(token),
        })
    }

    // One best-effort presence notification per process, independent of the
    // MCP handshake. Tool calls also register this process on the desktop.
    pub fn announce(&self) {
        let bridge = self.clone();
        tokio::spawn(async move {
            let _ = bridge.call(SESSION, &JsonObject::new()).await;
        });
    }

    pub async fn call(&self, tool: &str, args: &JsonObject) -> Result<Value, String> {
        tokio::time::timeout(call_timeout(tool), async {
            let connection = connect(&self.pipe, tool != SESSION);
            // Leave the full desktop deadline available after connecting. Once
            // submitted a request is never replayed, even on a broken pipe.
            let stream = if matches!(tool, ATTACHMENT | RETRY | WAIT) {
                tokio::time::timeout(Duration::from_secs(5), connection)
                    .await
                    .map_err(|_| "uTalk 连接繁忙，请求尚未提交")??
            } else {
                connection.await?
            };
            let request = Request {
                token: &self.token,
                tool,
                args,
            };
            exchange(stream, &request).await
        })
        .await
        .map_err(|_| match tool {
            WAIT => "uTalk 事件连接超时，请核对最新消息后继续等待",
            _ if writes(tool) => UNKNOWN,
            _ => "uTalk 查询超时，请稍后重试",
        })?
    }
}

async fn exchange(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    request: &Request<'_>,
) -> Result<Value, String> {
    // The longest message can expand to 12,000 bytes with JSON escaping.
    // Reserve the full request limit to avoid moving the token into a new buffer.
    let mut bytes = Zeroizing::new(Vec::with_capacity(16 * 1024));
    serde_json::to_writer(&mut *bytes, request).map_err(|_| "请求参数无法序列化")?;
    bytes.push(b'\n');
    // Once submission begins, losing the response doesn't prove that the
    // operation failed. Never replay it on a new connection.
    let write = writes(request.tool);
    let lost = if write { UNKNOWN } else { OFFLINE };
    let malformed = if write { UNKNOWN } else { INVALID };
    stream.write_all(&bytes).await.map_err(|_| lost)?;
    stream.flush().await.map_err(|_| lost)?;
    drop(bytes);
    let mut buf = Vec::new();
    BufReader::new(stream)
        .take(MAX_REPLY as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await
        .map_err(|_| lost)?;
    if buf.len() > MAX_REPLY || buf.last() != Some(&b'\n') {
        return Err(malformed.into());
    }
    let reply: Reply = serde_json::from_slice(&buf).map_err(|_| malformed)?;
    match (reply.ok, reply.data, reply.error) {
        (true, Some(data), None) if request.tool == WAIT => {
            let wakeup: Wakeup = serde_json::from_value(data).map_err(|_| INVALID)?;
            if !valid_event_cursor(&wakeup.cursor) {
                return Err(INVALID.into());
            }
            serde_json::to_value(wakeup).map_err(|_| INVALID.into())
        }
        (true, Some(data @ Value::Object(_)), None) => Ok(data),
        (false, None, Some(reason)) => Err(reason),
        _ => Err(malformed.into()),
    }
}

#[cfg(windows)]
async fn connect(
    name: &str,
    wait_busy: bool,
) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, &'static str> {
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::{
        Foundation::ERROR_PIPE_BUSY, Storage::FileSystem::SECURITY_ANONYMOUS,
    };

    let mut options = ClientOptions::new();
    options.security_qos_flags(SECURITY_ANONYMOUS);
    loop {
        match options.open(name) {
            Ok(pipe) => {
                if !same_installation(&pipe) {
                    return Err("无法验证桌面端，请确保 utalk-mcp.exe 与 uTalk.exe 位于同一目录");
                }
                return Ok(pipe);
            }
            Err(e) if wait_busy && e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            Err(_) => return Err(OFFLINE),
        }
    }
}

#[cfg(windows)]
fn same_installation(pipe: &tokio::net::windows::named_pipe::NamedPipeClient) -> bool {
    use std::{
        ffi::OsString,
        os::windows::{
            ffi::OsStringExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
    };
    use windows_sys::Win32::System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    };

    // Check the process on this exact, still-open pipe before releasing the credential.
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut pid = 0;
    // SAFETY: the borrowed pipe stays alive. The output variables and writable buffer
    // are valid for the duration of each call. OwnedHandle closes the sole process handle.
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let process = OwnedHandle::from_raw_handle(process);
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        if QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
            == 0
        {
            return false;
        }
        OsString::from_wide(&path[..length as usize])
            .eq_ignore_ascii_case(exe.with_file_name("uTalk.exe"))
    }
}

#[cfg(windows)]
fn address(endpoint: &str) -> String {
    format!(r"\\.\pipe\utalk.mcp.v1.{endpoint}")
}

/// The desktop listens in the per-user temporary directory, which macOS
/// creates with mode 0700. Must match `src-tauri/src/mcp/pipe/unix.rs`.
#[cfg(target_os = "macos")]
fn address(endpoint: &str) -> String {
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
        String::from_utf8_lossy(&buf[..n - 1]).into_owned()
    } else {
        std::env::temp_dir().to_string_lossy().into_owned()
    };
    format!("{}/utalk.mcp.v1.{endpoint}.sock", dir.trim_end_matches('/'))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn address(endpoint: &str) -> String {
    endpoint.to_owned()
}

#[cfg(target_os = "macos")]
async fn connect(path: &str, _wait_busy: bool) -> Result<tokio::net::UnixStream, &'static str> {
    // A Unix listener queues connections, so there is no busy state to poll.
    let stream = tokio::net::UnixStream::connect(path)
        .await
        .map_err(|_| OFFLINE)?;
    if !same_installation(&stream) {
        return Err("无法验证桌面端，请确保 utalk-mcp 与 uTalk 位于同一目录");
    }
    Ok(stream)
}

/// Check the process holding this exact, still-open socket before sending the
/// credential: same user, and the uTalk executable next to this bridge.
#[cfg(target_os = "macos")]
fn same_installation(stream: &tokio::net::UnixStream) -> bool {
    let Ok(cred) = stream.peer_cred() else {
        return false;
    };
    // SAFETY: geteuid has no preconditions.
    if cred.uid() != unsafe { libc::geteuid() } {
        return false;
    }
    let Some(pid) = cred.pid() else {
        return false;
    };
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is writable for its advertised length.
    let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if n <= 0 {
        return false;
    }
    let server =
        std::path::PathBuf::from(String::from_utf8_lossy(&path[..n as usize]).into_owned());
    let Ok(exe) = std::env::current_exe().and_then(std::fs::canonicalize) else {
        return false;
    };
    let expected = exe.with_file_name("uTalk");
    let server = std::fs::canonicalize(&server).unwrap_or(server);
    // APFS is case-insensitive by default; the development binary is `utalk`.
    server
        .to_string_lossy()
        .eq_ignore_ascii_case(&expected.to_string_lossy())
}

#[cfg(not(any(windows, target_os = "macos")))]
async fn connect(_name: &str, _wait_busy: bool) -> Result<tokio::io::DuplexStream, &'static str> {
    Err("此版本仅支持 Windows 和 macOS 桌面端")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn long_calls_are_bounded_without_extending_regular_queries() {
        assert_eq!(call_timeout(SESSION), Duration::from_secs(2));
        for tool in crate::tools::ALL {
            let seconds = match tool.name {
                "send_attachment" | "retry_send" => 55,
                "wait_for_events" => 30,
                _ => 10,
            };
            assert_eq!(call_timeout(tool.name), Duration::from_secs(seconds));
        }
    }

    async fn answer_for(tool: &str, args: JsonObject, bytes: &[u8]) -> Result<Value, String> {
        let (client, mut server) = tokio::io::duplex(128);
        let request = Request {
            token: "private",
            tool,
            args: &args,
        };
        let (result, ()) = tokio::join!(exchange(client, &request), async {
            let mut line = String::new();
            BufReader::new(&mut server)
                .read_line(&mut line)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"token":"private","tool":tool,"args":args})
            );
            server.write_all(bytes).await.unwrap();
            server.shutdown().await.unwrap();
        });
        result
    }

    async fn answer(bytes: &[u8]) -> Result<Value, String> {
        let args = JsonObject::from_iter([("query".into(), json!("项目\n进度"))]);
        answer_for("search_messages", args, bytes).await
    }

    #[tokio::test]
    async fn event_wakeups_do_not_forward_messages_or_extra_fields() {
        let expected =
            json!({"cursor":"opaque:2","events":["message"],"reset":false,"timed_out":false});
        let mut data = expected.clone();
        data["text"] = json!("private");
        data["items"] = json!([{"text":"private"}]);
        let reply = |v: &Value| format!("{}\n", json!({"ok":true,"data":v}));
        assert_eq!(
            answer_for(WAIT, JsonObject::new(), reply(&data).as_bytes())
                .await
                .unwrap(),
            expected
        );
        data["events"] = json!([{"text":"private"}]);
        assert_eq!(
            answer_for(WAIT, JsonObject::new(), reply(&data).as_bytes())
                .await
                .unwrap_err(),
            INVALID
        );
    }

    #[tokio::test]
    async fn queued_text_is_returned_as_pending_without_a_second_send() {
        let send_id = "1".repeat(32);
        let conversation_id = "2".repeat(32);
        let args = JsonObject::from_iter([
            ("conversation_id".into(), json!(conversation_id)),
            ("text".into(), json!("离线测试")),
            ("request_id".into(), json!("once")),
        ]);
        let queued = json!({"send_id":send_id,"conversation_id":conversation_id,"status":"queued",
            "created_at":1_800_000_000_000_i64,"expires_at":1_800_086_400_000_i64});
        let reply = |data: &Value| format!("{}\n", json!({"ok":true,"data":data}));
        assert_eq!(
            answer_for("send_message", args, reply(&queued).as_bytes())
                .await
                .unwrap(),
            queued
        );
        for state in [
            "queued",
            "cancelled",
            "expired",
            "sending",
            "sent",
            "delivered",
        ] {
            let status = json!({"send_id":send_id,"status":state});
            let lookup = JsonObject::from_iter([("send_id".into(), json!(send_id))]);
            assert_eq!(
                answer_for("get_send_status", lookup, reply(&status).as_bytes())
                    .await
                    .unwrap(),
                status
            );
        }
    }

    #[tokio::test]
    async fn lost_write_replies_are_ambiguous_and_explicit_errors_are_preserved() {
        for name in [
            "send_message",
            "send_group_message",
            "send_reply",
            "send_attachment",
            "retry_send",
            "create_action",
        ] {
            for partial in [b"".as_slice(), b"{", b"{}\n"] {
                assert_eq!(
                    answer_for(name, JsonObject::new(), partial)
                        .await
                        .unwrap_err(),
                    UNKNOWN
                );
            }
            assert_eq!(
                answer_for(
                    name,
                    JsonObject::new(),
                    b"{\"ok\":false,\"error\":\"denied\"}\n"
                )
                .await
                .unwrap_err(),
                "denied"
            );
        }
    }

    #[tokio::test]
    async fn one_line_framing_and_bounded_replies() {
        let data = json!({"items":[{"text":"记录\n换行"}],"next_before":null});
        let bytes = format!("{}\n", json!({"ok":true,"data":data}));
        assert_eq!(answer(bytes.as_bytes()).await.unwrap(), data);
        assert_eq!(
            answer(b"{\"ok\":false,\"error\":\"locked\"}\n")
                .await
                .unwrap_err(),
            "locked"
        );
        for malformed in [
            b"{\"ok\":true}".as_slice(),
            b"not JSON\n",
            b"{\"ok\":true,\"data\":[]}\n",
        ] {
            assert_eq!(answer(malformed).await.unwrap_err(), INVALID);
        }
        let mut large = vec![b' '; MAX_REPLY + 1];
        large[MAX_REPLY] = b'\n';
        assert_eq!(answer(&large).await.unwrap_err(), INVALID);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn refuses_different_pipe_owner_before_sending_credentials() {
        use tokio::net::windows::named_pipe::ServerOptions;
        let client = Bridge::new(
            format!("{:032x}", std::process::id()),
            Zeroizing::new("1".repeat(64)),
        )
        .unwrap();
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&client.pipe)
            .unwrap();
        let args = JsonObject::new();
        let (result, read) = tokio::join!(client.call("list_contacts", &args), async {
            server.connect().await.unwrap();
            server.read(&mut [0; 1]).await
        });
        assert!(result.unwrap_err().contains("无法验证桌面端"));
        assert!(!matches!(read, Ok(n) if n>0));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn refuses_different_socket_owner_before_sending_credentials() {
        use tokio::io::AsyncReadExt;
        let client = Bridge::new(
            format!("{:032x}", std::process::id() as u128 * 7919),
            Zeroizing::new("1".repeat(64)),
        )
        .unwrap();
        let _ = std::fs::remove_file(&client.pipe);
        let server = tokio::net::UnixListener::bind(&client.pipe).unwrap();
        let args = JsonObject::new();
        let (result, read) = tokio::join!(client.call("list_contacts", &args), async {
            let (mut stream, _) = server.accept().await.unwrap();
            stream.read(&mut [0; 1]).await
        });
        let _ = std::fs::remove_file(&client.pipe);
        assert!(result.unwrap_err().contains("无法验证桌面端"));
        assert!(!matches!(read, Ok(n) if n>0));
    }
}
