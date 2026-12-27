//! Offline, opt-in integration test. Only the real Codex MCP client runs, never a model turn.
//! Build utalk-mcp, then run cargo test -p utalk real_codex -- --ignored --nocapture.
use super::{Bridge, History, Rights, Root, Vault, tests};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

struct Codex {
    child: Child,
    replies: Receiver<Value>,
    id: u64,
    server: String,
    thread: String,
}

impl Codex {
    fn start(dir: &Path, grant: &Value) -> Self {
        let exe = env::var_os("UTALK_TEST_CODEX_PATH")
            .map(PathBuf::from)
            .or_else(|| {
                env::split_paths(&env::var_os("PATH")?)
                    .map(|p| p.join("codex.exe"))
                    .find(|p| p.is_file())
            })
            .expect("set UTALK_TEST_CODEX_PATH to the installed codex.exe");
        let home = dir.join("home");
        let tmp = dir.join("tmp");
        let work = dir.join("work");
        for path in [&home, &tmp, &work] {
            fs::create_dir_all(path).unwrap();
        }
        let config: Value = serde_json::from_str(grant["config"].as_str().unwrap()).unwrap();
        let (server, mcp) = config["mcpServers"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        // Same command, arguments and environment as the desktop's TOML export.
        // The profile, credential stores and workspace are all disposable.
        let toml = format!(
            r#"
check_for_update_on_startup = false
analytics.enabled = false
feedback.enabled = false
web_search = "disabled"
cli_auth_credentials_store = "file"
mcp_oauth_credentials_store = "file"
model = "utalk-offline"
model_provider = "utalk-offline"
[model_providers.utalk-offline]
name = "No model calls"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
[features]
apps = false
plugins = false
remote_plugin = false
daemon_auto_start = false
statsig_gates = false
shell_snapshot = false
mcp_connection_sharing = false
mcp_lazy_stdio_startup = false
hooks = false

[mcp_servers.{server}]
command = {}
args = {}
env = {{ UTALK_MCP_TOKEN = {} }}
"#,
            mcp["command"], mcp["args"], mcp["env"]["UTALK_MCP_TOKEN"]
        );
        fs::write(home.join("config.toml"), toml).unwrap();

        let mut cmd = Command::new(exe);
        cmd.env_clear().current_dir(&work);
        for key in [
            "SystemRoot",
            "WINDIR",
            "COMSPEC",
            "PATHEXT",
            "OS",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "PROGRAMDATA",
        ] {
            cmd.env(key, dir);
        }
        for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            cmd.env(key, "http://127.0.0.1:1");
        }
        let root = PathBuf::from(env::var_os("SystemRoot").unwrap());
        let mut child = cmd
            .env(
                "PATH",
                env::join_paths([root.join("System32"), root]).unwrap(),
            )
            .env("TEMP", &tmp)
            .env("TMP", &tmp)
            .env("CODEX_HOME", &home)
            .env("CODEX_SANDBOX_NETWORK_DISABLED", "1")
            .args(["app-server", "--stdio"])
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (tx, replies) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(value) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let mut c = Self {
            child,
            replies,
            id: 0,
            server: server.clone(),
            thread: String::new(),
        };
        let init = c.rpc(
            "initialize",
            json!({
                "clientInfo":{"name":"utalk_test","title":"uTalk","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":true}
            }),
        );
        assert!(
            init["result"]["userAgent"].is_string(),
            "Codex initialization failed"
        );
        c.send(json!({"method":"initialized"}));
        let start = c.rpc(
            "thread/start",
            json!({
                "cwd":work, "ephemeral":true, "approvalPolicy":"never",
                "sandbox":"read-only", "useSearchMcp":false
            }),
        );
        assert_eq!(start["result"]["model"], "utalk-offline");
        c.thread = start["result"]["thread"]["id"].as_str().unwrap().to_owned();
        let list = c.rpc(
            "mcpServerStatus/list",
            json!({
                "threadId":c.thread,"serverName":c.server,"detail":"toolsAndAuthOnly"
            }),
        );
        let entry = &list["result"]["data"][0];
        assert_eq!(entry["name"], c.server);
        let tools = entry["tools"].as_object().unwrap();
        assert_eq!(tools.len(), 22);
        assert!(!tools.contains_key("send_message"));
        c
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{msg}").unwrap();
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"id":self.id,"method":method,"params":params}));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let response = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|e| panic!("Codex {method}: {e}"));
            if response["id"] == self.id && response.get("method").is_none() {
                return response;
            }
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.rpc(
            "mcpServer/tool/call",
            json!({
                "threadId":self.thread,"server":self.server,"tool":tool,"arguments":args
            }),
        )
    }

    fn tool(&mut self, tool: &str, args: Value) -> Value {
        let response = self.call(tool, args);
        let raw = response.to_string();
        for hidden in ["私密", "测试草稿", "合成回复"] {
            assert!(!raw.contains(hidden), "{tool} returned protected text");
        }
        let result = &response["result"];
        assert!(
            result["isError"] != true && result["structuredContent"].is_object(),
            "Codex MCP tool failed: {tool}"
        );
        result["structuredContent"].clone()
    }
}

impl Drop for Codex {
    fn drop(&mut self) {
        // EOF lets app-server cleanly stop its stdio MCP child.
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires installed codex.exe with app-server MCP support and a built utalk-mcp.exe"]
async fn real_codex_stdio() {
    if tests::run_installed_host("mcp::codex_tests::real_codex_stdio") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("db")).await.unwrap();
    let vault = Vault::open(dir.path()).unwrap();
    let bridge = Bridge::open(dir.path(), db.clone(), &vault);
    let (key, sender, receiver, mut events) = tests::pair(&bridge).await;
    tests::seed(&bridge, 4052, "私密联系人", "本机私密消息").await;
    bridge.toggle(true).await.unwrap();
    let grant = bridge
        .grant(None, "Codex 测试".into(), vec![key.clone()], 7, false)
        .await
        .unwrap();
    let mut codex = Codex::start(&dir.path().join("client"), &grant);
    let contacts = codex.tool("list_contacts", json!({}));
    let target = &contacts["items"][0];
    assert_eq!(target["name"], "本机测试员");
    assert_eq!(contacts["items"].as_array().unwrap().len(), 1);
    let id = &target["conversation_id"];
    for (name, args) in [
        ("list_conversations", json!({})),
        ("get_messages", json!({"conversation_id":id})),
        ("list_unread", json!({})),
        ("list_transfers", json!({})),
    ] {
        let data = codex.tool(name, args);
        assert_eq!(
            data["items"].as_array().unwrap().len(),
            usize::from(name != "list_transfers")
        );
    }
    let hits = codex.tool("search_messages", json!({"query":"本机"}));
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    let reference = &hits["items"][0]["reference"];
    let delta = codex.tool("get_new_messages", json!({"after":"0"}));
    assert_eq!(delta["items"][0]["reference"], *reference);
    assert_eq!(
        codex.tool("get_new_messages", json!({"after":delta["next_after"]}))["items"],
        json!([])
    );
    assert_eq!(
        codex.tool(
            "get_conversation_context",
            json!({"reference":reference,"radius":2})
        )["items"][0]["is_center"],
        true
    );
    assert_eq!(codex.tool("list_mentions", json!({}))["items"], json!([]));
    assert_eq!(
        codex.call(
            "draft_action",
            json!({"reference":reference,"text":"确认本机待办"})
        )["result"]["isError"],
        true
    );
    let blocked = codex.call(
        "send_message",
        json!({"conversation_id":id,"text":"不可发送"}),
    );
    assert!(blocked["error"].is_object() || blocked["result"]["isError"] == true);
    let args = json!({"conversation_id":id,"text":"测试草稿","request_id":"codex-1"});
    assert_eq!(
        codex.call("draft_message", args.clone())["result"]["isError"],
        true
    );
    // Keep the same client connection for the permission upgrade and revocation.
    let client = bridge.status()["clients"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    bridge
        .grant(
            Some(client.clone()),
            "Codex 测试".into(),
            vec![key.clone()],
            7,
            true,
        )
        .await
        .unwrap();
    let message = codex.tool("draft_message", args.clone());
    let retry = codex.tool("draft_message", args);
    assert_eq!(retry["draft_id"], message["draft_id"]);
    let reply = codex.tool(
        "draft_reply",
        json!({"reference":reference,"text":"合成回复"}),
    );
    assert_eq!(reply["reference"], *reference);
    let drafts = codex.tool("list_drafts", json!({}));
    assert_eq!(drafts["items"].as_array().unwrap().len(), 2);
    for draft in [message, reply] {
        assert_eq!(draft["status"], "pending");
        assert_eq!(draft["conversation_id"], *id);
        let args = json!({"draft_id":draft["draft_id"]});
        assert_eq!(
            codex.tool("get_draft_status", args.clone())["status"],
            "pending"
        );
        assert_eq!(
            codex.tool("cancel_draft", args.clone())["status"],
            "cancelled"
        );
        assert_eq!(codex.tool("get_draft_status", args)["status"], "cancelled");
    }
    assert_eq!(db.unread_total().await.unwrap(), 2);
    // A real Codex draft cannot select the final text or approve its own send.
    let proposal = codex.tool(
        "draft_reply",
        json!({"reference":reference,"text":"测试草稿","request_id":"reviewed"}),
    );
    let draft_id = proposal["draft_id"].as_str().unwrap().to_string();
    assert_eq!(bridge.desktop_drafts().unwrap()[0]["quote"], "本机合成消息");
    assert_eq!(
        codex.tool("get_draft_status", json!({"draft_id":draft_id}))["status"],
        "pending"
    );
    bridge
        .approve(&sender, draft_id.clone(), "桌面审核后的文字".into())
        .await
        .unwrap();
    tests::expect_reply(&mut events, "桌面审核后的文字").await;
    let status = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = codex.tool("get_draft_status", json!({"draft_id":draft_id}));
            if status["status"] != "sent" {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(status["status"], "delivered");
    assert!(!status.to_string().contains("桌面审核"));
    assert!(
        bridge
            .approve(&sender, draft_id.clone(), "再次发送".into())
            .await
            .is_err()
    );
    let rights = Rights {
        tools: Some(
            [
                "draft_action",
                "get_draft_status",
                "list_pending_actions",
                "wait_for_events",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
        ..Default::default()
    };
    bridge
        .authorize(
            Some(client.clone()),
            "Codex 测试".into(),
            vec![key],
            7,
            false,
            rights,
        )
        .await
        .unwrap();
    let watch = codex.tool("wait_for_events", json!({"timeout_ms":150}));
    let action = codex.tool(
        "draft_action",
        json!({"reference":reference,"text":"确认本机待办"}),
    );
    assert_eq!(action["status"], "pending");
    bridge
        .accept_action(
            action["draft_id"].as_str().unwrap(),
            "本机已核对".into(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        codex.tool(
            "wait_for_events",
            json!({"after":watch["cursor"],"timeout_ms":200})
        )["events"],
        json!(["actions"])
    );
    assert_eq!(
        codex.tool("list_pending_actions", json!({}))["items"][0]["title"],
        "本机已核对"
    );
    assert_eq!(
        codex.tool("get_draft_status", json!({"draft_id":action["draft_id"]}))["status"],
        "accepted"
    );
    sender.stop().await.unwrap();
    receiver.stop().await.unwrap();
    let seat = tests::room(&bridge).await;
    let files = dir.path().join("samples");
    fs::create_dir(&files).unwrap();
    fs::write(files.join("合成文件.txt"), "测试附件").unwrap();
    let rights = Rights {
        can_group: true,
        can_attach: true,
        can_members: true,
        roots: vec![Root::new(files).unwrap()],
        ..Default::default()
    };
    bridge
        .authorize(
            Some(client.clone()),
            "Codex 测试".into(),
            vec![seat.key()],
            7,
            false,
            rights,
        )
        .await
        .unwrap();
    let room = codex.tool("list_group_members", json!({}))["items"][0]["conversation_id"].clone();
    let members = codex.tool("list_group_members", json!({"conversation_id":room}));
    assert_eq!(members["items"].as_array().unwrap().len(), 2);
    let draft=codex.tool("draft_group_message",json!({"conversation_id":room,"text":"测试草稿","mentions":[members["items"][0]["member_id"]]}));
    assert_eq!(draft["status"], "pending");
    let roots = codex.tool("list_attachment_roots", json!({}));
    assert!(!roots.to_string().contains("Temp"));
    let file=codex.tool("draft_attachment",json!({"conversation_id":room,"root_id":roots["items"][0]["root_id"],"path":"合成文件.txt","kind":"file","text":"测试草稿"}));
    assert_eq!(file["status"], "pending");
    assert!(!file.to_string().contains("合成文件"));
    assert_eq!(
        bridge.desktop_drafts().unwrap()[0]["attachment"]["name"],
        "合成文件.txt"
    );
    bridge.change(&client, false).unwrap();
    assert_eq!(
        codex.call("list_contacts", json!({}))["result"]["isError"],
        true
    );
    drop(codex);
    bridge.shutdown();
    db.close().await;
}
