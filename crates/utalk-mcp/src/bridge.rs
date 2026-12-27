//! One authenticated request per connection. Opening the database here would bypass
//! the desktop lock, permission checks and revocation.
use crate::tools::is_hex;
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

const MAX_REPLY: usize = 1024 * 1024;
const SESSION: &str = "_session";
const ATTACHMENT: &str = "draft_attachment";
const INVALID: &str = "uTalk 返回的数据无效";
const OFFLINE: &str = "无法连接桌面端，请确认 uTalk 已启动并开启 MCP 服务";

fn call_timeout(tool: &str) -> Duration {
    Duration::from_secs(match tool {
        SESSION => 2,
        // The desktop allows 45 s for file verification plus 3 s for pipe I/O.
        ATTACHMENT => 55,
        _ => 10,
    })
}

impl Bridge {
    pub fn new(endpoint: String, token: Zeroizing<String>) -> Result<Self, &'static str> {
        if !is_hex(&endpoint, 32) || !is_hex(&token, 64) {
            return Err("uTalk 端点或令牌格式无效，请重新复制客户端配置");
        }
        Ok(Self {
            pipe: format!(r"\\.\pipe\utalk.mcp.v1.{endpoint}"),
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
            let stream = if tool == ATTACHMENT {
                tokio::time::timeout(Duration::from_secs(5), connection)
                    .await
                    .map_err(|_| "uTalk 连接繁忙，附件草稿尚未提交")??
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
        .map_err(|_| "uTalk 请求超时，操作结果未知。如涉及草稿，请先核对草稿状态。")?
    }
}

async fn exchange(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    request: &Request<'_>,
) -> Result<Value, String> {
    // The largest draft can expand to 12,000 bytes with JSON escaping.
    // Reserve the full request limit to avoid moving the token into a new buffer.
    let mut bytes = Zeroizing::new(Vec::with_capacity(16 * 1024));
    serde_json::to_writer(&mut *bytes, request).map_err(|_| "请求参数无法序列化")?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await.map_err(|_| OFFLINE)?;
    stream.flush().await.map_err(|_| OFFLINE)?;
    drop(bytes);
    let mut buf = Vec::new();
    BufReader::new(stream)
        .take(MAX_REPLY as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await
        .map_err(|_| OFFLINE)?;
    if buf.len() > MAX_REPLY || buf.last() != Some(&b'\n') {
        return Err(INVALID.into());
    }
    let reply: Reply = serde_json::from_slice(&buf).map_err(|_| INVALID)?;
    match (reply.ok, reply.data, reply.error) {
        (true, Some(data @ Value::Object(_)), None) => Ok(data),
        (false, None, Some(reason)) => Err(reason),
        _ => Err(INVALID.into()),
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

#[cfg(not(windows))]
async fn connect(_name: &str, _wait_busy: bool) -> Result<tokio::io::DuplexStream, &'static str> {
    Err("此版本仅支持 Windows 桌面端")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_attachment_creation_gets_time_to_hash() {
        assert_eq!(call_timeout(SESSION), Duration::from_secs(2));
        for tool in crate::tools::ALL {
            let seconds = if tool.name == "draft_attachment" {
                55
            } else {
                10
            };
            assert_eq!(call_timeout(tool.name), Duration::from_secs(seconds));
        }
    }

    async fn answer(bytes: &[u8]) -> Result<Value, String> {
        let (client, mut server) = tokio::io::duplex(128);
        let args = JsonObject::from_iter([("query".into(), json!("项目\n进度"))]);
        let request = Request {
            token: "private",
            tool: "search_messages",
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
                json!({"token":"private","tool":"search_messages","args":args})
            );
            server.write_all(bytes).await.unwrap();
            server.shutdown().await.unwrap();
        });
        result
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
}
