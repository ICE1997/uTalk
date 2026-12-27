//! Offline, opt-in integration test. Only the real Codex MCP client runs, never a model turn.
//! Build utalk-mcp, then run cargo test -p utalk real_codex -- --ignored --nocapture.
use super::{Bridge, History, Rights, Vault, tests};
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
use utalk_core::{
    Config, Event, Handle, Stage,
    rooms::{self, Book, Seat, Update},
};
use utalk_storage::journal::{Journal, Notice};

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
        for name in [
            "send_message",
            "send_reply",
            "send_group_message",
            "send_attachment",
            "get_send_status",
            "list_sends",
            "retry_send",
            "create_action",
        ] {
            assert!(tools.contains_key(name), "missing Codex tool {name}");
        }
        assert!(tools.keys().all(|name| !name.contains("draft")));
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
        for hidden in ["私密", "合成直发", "合成回复", "合成群消息", "合成文件.txt"]
        {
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
    assert!(sender.addr().ip().is_loopback() && receiver.addr().ip().is_loopback());
    bridge.bind_handle(sender.clone());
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
            "create_action",
            json!({"reference":reference,"text":"确认本机待办"})
        )["result"]["isError"],
        true
    );
    let args = json!({"conversation_id":id,"text":"合成直发","request_id":"codex-1"});
    assert_eq!(
        codex.call("send_message", args.clone())["result"]["isError"],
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
    let message = codex.tool("send_message", args.clone());
    let retry = codex.tool("send_message", args);
    assert!(message["send_id"].is_string());
    assert_eq!(retry["send_id"], message["send_id"]);
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = events.recv().await {
            if let Event::Incoming { text, .. } = event {
                assert_eq!(text, "合成直发");
                return;
            }
        }
        panic!("loopback peer stopped");
    })
    .await
    .unwrap();
    let reply = codex.tool(
        "send_reply",
        json!({"reference":reference,"text":"合成回复"}),
    );
    assert_eq!(reply["reference"], *reference);
    // This also fails if the duplicate request generated another message.
    tests::expect_reply(&mut events, "合成回复").await;
    let sends = codex.tool("list_sends", json!({}));
    assert_eq!(sends["items"].as_array().unwrap().len(), 2);
    for send in [message, reply] {
        assert_eq!(send["conversation_id"], *id);
        assert!(matches!(
            send["status"].as_str(),
            Some("sent" | "sending" | "delivered")
        ));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let status = codex.tool("get_send_status", json!({"send_id":send["send_id"]}));
            if status["status"] == "delivered" {
                break;
            }
            assert!(Instant::now() < deadline, "missing loopback receipt");
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
    assert_eq!(db.unread_total().await.unwrap(), 2);
    let rights = Rights {
        tools: Some(
            [
                "create_action",
                "get_send_status",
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
        "create_action",
        json!({"reference":reference,"text":"确认本机待办"}),
    );
    assert_eq!(action["status"], "accepted");
    assert_eq!(
        codex.tool(
            "wait_for_events",
            json!({"after":watch["cursor"],"timeout_ms":200})
        )["events"],
        json!(["actions"])
    );
    assert_eq!(
        codex.tool("list_pending_actions", json!({}))["items"][0]["title"],
        "确认本机待办"
    );
    assert_eq!(
        codex.tool("get_send_status", json!({"send_id":action["send_id"]}))["status"],
        "accepted"
    );
    sender.stop().await.unwrap();
    receiver.stop().await.unwrap();
    bridge.offline();
    tokio::time::timeout(
        Duration::from_secs(30),
        group_sends(&bridge, &db, &mut codex, &client, dir.path()),
    )
    .await
    .expect("Codex loopback group timeout");
    bridge.change(&client, false).unwrap();
    assert_eq!(
        codex.call("list_contacts", json!({}))["result"]["isError"],
        true
    );
    drop(codex);
    bridge.shutdown();
    db.close().await;
}

// Every group endpoint uses a new in-memory identity and loopback-only UDP/TCP.
async fn group_member(seat: &Seat, index: usize) -> (Handle, tests::Events) {
    let mut local = seat.clone();
    let member = &seat.room.members[index];
    local.me = member.id.clone();
    let book = Book {
        me: local.me.clone(),
        seats: [(seat.room.id.clone(), local)].into(),
    };
    let (tx, events) = tokio::sync::mpsc::unbounded_channel();
    let handle = rooms::start(Config::local(member.nick.clone()), book, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    assert!(handle.addr().ip().is_loopback());
    (handle, events)
}

async fn observe_until(
    bridge: &Bridge,
    journal: &mut Journal,
    events: &mut tests::Events,
    done: impl Fn(&Notice) -> bool,
) {
    loop {
        if let Some(notice) = journal.push(events.recv().await.unwrap()).await.unwrap() {
            bridge.observe(&notice);
            if done(&notice) {
                return;
            }
        }
    }
}

async fn next_message(events: &mut tests::Events) -> Update {
    loop {
        if let Event::Space(update) = events.recv().await.unwrap()
            && matches!(*update, Update::Message { .. })
        {
            return *update;
        }
    }
}

async fn group_sends(bridge: &Bridge, db: &History, codex: &mut Codex, client: &str, dir: &Path) {
    // Grant once, before the group or the file exists. No scope or directory
    // needs to be picked again when either appears.
    bridge
        .authorize(
            Some(client.to_owned()),
            "Codex 测试".into(),
            vec![],
            7,
            true,
            Rights {
                all_conversations: true,
                any_file: true,
                can_group: true,
                can_members: true,
                can_attach: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        codex.tool("list_group_members", json!({}))["items"],
        json!([])
    );
    let seat = tests::room(bridge).await;
    let (host, mut outgoing) = group_member(&seat, 0).await;
    let (first, mut early) = group_member(&seat, 1).await;
    bridge.bind_handle(host.clone());
    let mut journal = Journal::new(db.clone(), None);
    host.set_targets(vec![first.addr()]).await.unwrap();
    observe_until(
        bridge,
        &mut journal,
        &mut outgoing,
        |n| matches!(n, Notice::Online {peer,..} if peer.addr == first.addr()),
    )
    .await;
    while !matches!(early.recv().await.unwrap(), Event::Online { .. }) {}
    let files = dir.join("samples");
    fs::create_dir(&files).unwrap();
    fs::write(files.join("合成文件.txt"), "测试附件").unwrap();
    let room = codex.tool("list_group_members", json!({}))["items"][0]["conversation_id"].clone();
    let members = codex.tool("list_group_members", json!({"conversation_id":room}));
    assert_eq!(members["items"].as_array().unwrap().len(), 2);
    let mention = &members["items"][0]["member_id"];
    let group = codex.tool(
        "send_group_message",
        json!({"conversation_id":room,"text":"合成群消息","mentions":[mention]}),
    );
    let Update::Message { text, details, .. } = next_message(&mut early).await else {
        unreachable!()
    };
    assert_eq!(text, "@乙 合成群消息");
    assert_eq!(details.mentions[0], seat.room.members[1].id);
    observe_until(bridge, &mut journal, &mut outgoing, |n| {
        matches!(n, Notice::Revised { .. })
    })
    .await;
    let send_id = &group["send_id"];
    let status = codex.tool("get_send_status", json!({"send_id":send_id}));
    assert_eq!(status["status"], "partial");
    let deliveries = &status["deliveries"];
    assert_eq!(deliveries[0]["status"], "delivered");
    assert_eq!(deliveries[1]["status"], "offline");
    assert_eq!(
        codex.call("retry_send", json!({"send_id":send_id,"members":[mention]}))["result"]["isError"],
        true
    );

    let (late, mut joined) = group_member(&seat, 2).await;
    host.set_targets(vec![first.addr(), late.addr()])
        .await
        .unwrap();
    observe_until(
        bridge,
        &mut journal,
        &mut outgoing,
        |n| matches!(n, Notice::Online {peer,..} if peer.addr == late.addr()),
    )
    .await;
    while !matches!(joined.recv().await.unwrap(), Event::Online { .. }) {}
    let retry = codex.tool(
        "retry_send",
        json!({"send_id":send_id,"members":[deliveries[1]["member_id"]]}),
    );
    assert_eq!(retry["send_id"], *send_id);
    assert!(matches!(next_message(&mut joined).await, Update::Message {text: t,..} if t == text));
    observe_until(bridge, &mut journal, &mut outgoing, |n| {
        matches!(n, Notice::Revised { .. })
    })
    .await;
    assert_eq!(
        codex.tool("get_send_status", json!({"send_id":send_id}))["status"],
        "delivered"
    );
    let roots = codex.tool("list_attachment_roots", json!({}));
    assert_eq!(roots["any_file"], true);
    assert_eq!(roots["items"], json!([]));
    let file = codex.tool(
        "send_attachment",
        json!({
            "conversation_id":room, "path":files.join("合成文件.txt"), "kind":"file"
        }),
    );
    assert!(file["send_id"].is_string());
    // The previously delivered member must receive only the attachment,
    // never a second copy of the text after the selective retry.
    for (receiver, events, folder) in [(&first, &mut early, "first"), (&late, &mut joined, "late")]
    {
        let Update::Message {
            file: Some(offer), ..
        } = next_message(events).await
        else {
            panic!("expected a single group attachment")
        };
        assert_eq!(offer.file.name, "合成文件.txt");
        let dst = dir.join(folder);
        fs::create_dir(&dst).unwrap();
        receiver.accept(offer.uid, dst).await.unwrap();
        loop {
            if let Event::Transfer { item } = events.recv().await.unwrap() {
                assert!(!matches!(
                    item.stage,
                    Stage::Failed | Stage::Cancelled | Stage::Rejected
                ));
                if item.stage == Stage::Completed {
                    assert_eq!(fs::read_to_string(item.path.unwrap()).unwrap(), "测试附件");
                    break;
                }
            }
        }
    }
    observe_until(bridge, &mut journal, &mut outgoing, |n| {
        matches!(n, Notice::Revised {message,..} if message.transfer.is_some()
            && message.details.as_ref().is_some_and(|d| d.deliveries.len() == 2
                && d.deliveries.iter().all(|recipient| recipient.status == "delivered")))
    })
    .await;
    let sent = codex.tool("get_send_status", json!({"send_id":file["send_id"]}));
    assert_eq!(sent["status"], "delivered");
    let files = codex.tool("list_transfers", json!({"conversation_id":room}));
    let card = codex.tool(
        "get_transfer_status",
        json!({"reference": files["items"][0]["reference"]}),
    );
    assert_eq!(card["items"][0]["status"], "completed");
    assert_eq!(card["items"][0]["recipients"]["completed"], 2);
    for h in [host, first, late] {
        h.stop().await.unwrap();
    }
}
