//! All checks use an isolated profile and synthetic messages.
use super::*;
use crate::desktop::TestSeal;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use utalk_core::{Charset, Client, Event};
use utalk_storage::journal::Journal;

fn peer(port: u16, name: &str) -> Peer {
    Peer {
        addr: std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port),
        nick: name.into(),
        user: "test-user".into(),
        host: "lab-pc".into(),
        group: "实验室".into(),
        client: Client::IpMsg,
        charset: Charset::Utf8,
        clipboard: false,
        replies: false,
        folders: false,
        resume: false,
        reverse: false,
        room_folders: false,
        node: None,
        fingerprint: Some(format!("{port:064x}")),
        changed: false,
        discovery_only: false,
        nwt_uid: None,
        native_profile: false,
        native_info: Default::default(),
        native_chat: false,
        native_file_port: None,
        nwt_thread: false,
    }
}

pub(super) async fn seed(bridge: &Bridge, port: u16, name: &str, text: &str) -> String {
    let mut journal = Journal::new(bridge.store.db.clone(), None);
    let peer = peer(port, name);
    let addr = peer.addr;
    let notice = journal.push(Event::Online { peer }).await.unwrap().unwrap();
    bridge.observe(&notice);
    let Notice::Online { key, .. } = notice else {
        panic!()
    };
    if !text.is_empty() {
        journal
            .push(Event::Incoming {
                segment: 0,
                document: None,
                addr,
                id: 1,
                text: text.into(),
            })
            .await
            .unwrap();
    }
    key
}

// Two fresh secure identities bound to OS-assigned loopback ports. No broadcast.
pub(super) type Events = tokio::sync::mpsc::UnboundedReceiver<Event>;
pub(super) async fn launch(cfg: utalk_core::Config) -> (utalk_core::Handle, Events) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let node = utalk_core::secure::start(
        cfg,
        utalk_core::rooms::Book {
            me: utalk_core::rooms::new_id(),
            ..Default::default()
        },
        utalk_core::secure::Identity::generate().unwrap(),
        Policy::default(),
        move |e| {
            let _ = tx.send(e);
        },
    )
    .await
    .unwrap();
    (node, rx)
}

pub(super) async fn pair(
    bridge: &Bridge,
) -> (String, utalk_core::Handle, utalk_core::Handle, Events) {
    let (b, mut rb) = launch(utalk_core::Config::local("本机测试员".into())).await;
    let mut cfg = utalk_core::Config::local("发送测试".into());
    cfg.targets.push(b.addr());
    let (a, mut ra) = launch(cfg).await;
    let mut journal = Journal::new(bridge.store.db.clone(), None);
    a.discover().await.unwrap();
    let key = tokio::time::timeout(Duration::from_secs(8), async {
        while !matches!(rb.recv().await.unwrap(), Event::Online { .. }) {}
        while let Some(e) = ra.recv().await {
            if let Some(n @ Notice::Online { .. }) = journal.push(e).await.unwrap() {
                bridge.observe(&n);
                break;
            }
        }
        b.send(a.addr(), "本机合成消息".into()).await.unwrap();
        loop {
            let e = ra.recv().await.unwrap();
            if let Some(n) = journal.push(e).await.unwrap() {
                bridge.observe(&n);
                if let Notice::Message { key, .. } = n {
                    return key;
                }
            }
        }
    })
    .await
    .unwrap();
    (key, a, b, rb)
}

pub(super) async fn expect_reply(events: &mut Events, body: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match events.recv().await.unwrap() {
                Event::Reply {
                    text,
                    quote,
                    outgoing: false,
                    ..
                } => {
                    assert_eq!(text, body);
                    assert_eq!(quote.excerpt, "本机合成消息");
                    break;
                }
                Event::Incoming { .. } => panic!("expected a structured reply"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
}

pub(super) async fn room(bridge: &Bridge) -> utalk_core::rooms::Seat {
    use utalk_core::rooms::*;
    let db = bridge.store.db.clone();
    let me = db.book().await.unwrap().me;
    let room = Room {
        id: new_id(),
        version: 1,
        name: "测试项目组".into(),
        owner: me.clone(),
        announcement: String::new(),
        members: ["甲", "乙", "丙"]
            .into_iter()
            .map(|nick| Member {
                id: if nick == "甲" { me.clone() } else { new_id() },
                nick: nick.into(),
                joined: true,
            })
            .collect(),
    };
    let seat = Seat {
        me,
        room,
        state: State::Active,
        native: None,
    };
    let mut journal = Journal::new(db, None);
    let n = journal
        .push(Event::Space(Box::new(Update::Roster(seat.clone()))))
        .await
        .unwrap()
        .unwrap();
    bridge.observe(&n);
    seat
}
pub(super) fn config(result: &Value) -> Value {
    let config: Value = serde_json::from_str(result["config"].as_str().unwrap()).unwrap();
    config["mcpServers"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone()
}
pub(super) fn secret(config: &Value) -> String {
    config["env"]["UTALK_MCP_TOKEN"]
        .as_str()
        .unwrap()
        .to_owned()
}
pub(super) async fn call(
    bridge: &Bridge,
    token: &str,
    tool: &str,
    args: Value,
) -> Result<Value, String> {
    bridge
        .store
        .dispatch(query::Request {
            token: token.into(),
            tool: tool.into(),
            args,
        })
        .await
}

#[tokio::test]
async fn isolation_revoke_reopen_and_remove_grants_before_restore() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("db")).await.unwrap();
    let exe = std::env::current_exe().unwrap();
    let locked = Arc::new(AtomicBool::new(false));
    let create = || {
        let flag = locked.clone();
        Bridge::load(dir.path(), db.clone(), exe.clone(), move || {
            (!flag.load(Ordering::Relaxed)).then(|| (0, Policy::default()))
        })
    };
    let bridge = create();
    let a = seed(
        &bridge,
        4011,
        "小王",
        "排期确认[表情:9192084c38f8edfb1579381efd8ad654]",
    )
    .await;
    let b = seed(&bridge, 4012, "小李", "排期保密").await;
    let c = seed(&bridge, 4013, "小周", "").await;
    assert_eq!(bridge.status()["enabled"], false);
    assert!(
        bridge
            .grant(None, "test".into(), vec![a.clone()], 7, false)
            .await
            .is_err()
    );
    bridge.toggle(true).await.unwrap();
    assert!(
        bridge
            .grant(None, "test".into(), vec!["no-such-thread".into()], 7, false)
            .await
            .is_err()
    );
    let settings = bridge
        .grant(None, "test".into(), vec![a.clone(), c.clone()], 7, false)
        .await
        .unwrap();
    let token = secret(&config(&settings));
    let id = bridge.status()["clients"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = bridge
        .grant(None, "B".into(), vec![b.clone()], 7, false)
        .await
        .unwrap();
    let second = secret(&config(&second));
    let list = call(&bridge, &token, "list_contacts", json!({"limit":1}))
        .await
        .unwrap();
    assert_eq!(list["items"][0]["name"], "小周");
    assert_eq!(list["items"][0]["online"], true);
    let list = call(
        &bridge,
        &token,
        "list_contacts",
        json!({"before":list["next_before"]}),
    )
    .await
    .unwrap();
    assert_eq!(list["items"][0]["name"], "小王");
    let allowed = list["items"][0]["conversation_id"].clone();
    let hits = call(&bridge, &token, "search_messages", json!({"query":"排期"}))
        .await
        .unwrap();
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    assert_eq!(hits["items"][0]["text"], "排期确认[表情]");
    assert!(!hits.to_string().contains("127.0.0.1"));
    let reference = hits["items"][0]["reference"].as_str().unwrap();
    assert_eq!(bridge.store.locate(reference).await.unwrap()["key"], a);
    assert!(
        call(
            &bridge,
            &second,
            "get_messages",
            json!({"conversation_id":allowed})
        )
        .await
        .is_err()
    );
    assert!(
        call(&bridge, &token, "send_message", json!({"text":"injection"}))
            .await
            .is_err()
    );
    assert!(
        call(&bridge, "wrong", "list_contacts", json!({}))
            .await
            .is_err()
    );
    assert_eq!(db.unread_total().await.unwrap(), 2);
    locked.store(true, Ordering::Relaxed);
    assert!(
        call(&bridge, &token, "list_contacts", json!({}))
            .await
            .is_err()
    );
    assert!(bridge.store.locate(reference).await.is_err());
    locked.store(false, Ordering::Relaxed);
    let status = bridge.status().to_string();
    assert!(!status.contains(&token) && !status.contains("排期") && !status.contains("injection"));
    assert!(
        !std::fs::read(bridge.store.file.clone())
            .unwrap()
            .windows(token.len())
            .any(|w| w == token.as_bytes())
    );
    bridge.shutdown();
    tokio::task::yield_now().await;
    let reopened = create();
    assert_eq!(reopened.status()["enabled"], true);
    let direct = call(
        &reopened,
        &token,
        "get_messages",
        json!({"conversation_id":allowed}),
    )
    .await
    .unwrap();
    assert_eq!(direct["items"][0]["text"], "排期确认[表情]");
    let updated = reopened
        .grant(Some(id.clone()), "test".into(), vec![b.clone()], 1, false)
        .await
        .unwrap();
    assert!(updated["config"].is_null());
    assert!(reopened.store.locate(reference).await.is_err());
    assert!(
        call(
            &reopened,
            &token,
            "get_messages",
            json!({"conversation_id":allowed})
        )
        .await
        .is_err()
    );
    let fresh = secret(&config(&reopened.reset_credentials(&id).unwrap()));
    assert!(
        call(&reopened, &token, "list_contacts", json!({}))
            .await
            .is_err()
    );
    assert_eq!(
        call(&reopened, &fresh, "list_contacts", json!({}))
            .await
            .unwrap()["items"][0]["name"],
        "小李"
    );
    reopened.revoke(&id).unwrap();
    assert!(
        call(&reopened, &fresh, "list_contacts", json!({}))
            .await
            .is_err()
    );
    reopened.toggle(false).await.unwrap();
    assert!(
        call(&reopened, &second, "list_contacts", json!({}))
            .await
            .is_err()
    );
    reopened.toggle(true).await.unwrap();
    assert!(
        call(&reopened, &second, "list_contacts", json!({}))
            .await
            .is_ok()
    );
    assert!(
        reopened
            .change_history(&[], db.restore(b"invalid"))
            .await
            .is_err()
    );
    assert!(
        call(&reopened, &second, "list_contacts", json!({}))
            .await
            .is_ok()
    );
    reopened
        .change_history(&[a], async { Ok(()) })
        .await
        .unwrap();
    assert_eq!(reopened.status()["clients"].as_array().unwrap().len(), 1);
    reopened
        .change_history(&[], async { Ok(()) })
        .await
        .unwrap();
    assert!(reopened.status()["clients"].as_array().unwrap().is_empty());
    db.close().await;
}

#[tokio::test]
async fn denied_if_lock_changes_during_read() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("db")).await.unwrap();
    let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let read = checks.clone();
    let bridge = Bridge::load(
        dir.path(),
        db.clone(),
        std::env::current_exe().unwrap(),
        move || (read.fetch_add(1, Ordering::Relaxed) != 2).then(|| (0, Policy::default())),
    );
    let key = seed(&bridge, 4014, "同事", "仅本人可见").await;
    bridge.toggle(true).await.unwrap();
    let token = secret(&config(
        &bridge
            .grant(None, "desktop".into(), vec![key], 1, false)
            .await
            .unwrap(),
    ));
    checks.store(0, Ordering::Relaxed);
    assert!(
        call(&bridge, &token, "list_unread", json!({}))
            .await
            .is_err()
    );
    assert_eq!(bridge.status()["logs"][0]["count"], 0);
    bridge.shutdown();
    db.close().await;
}

struct ClientProcess {
    process: std::process::Child,
    receiver: std::sync::mpsc::Receiver<Value>,
}
impl ClientProcess {
    fn start(config: &Value) -> Self {
        let mut process = Command::new(config["command"].as_str().unwrap())
            .args(
                config["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap()),
            )
            .env("UTALK_MCP_TOKEN", secret(config))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = process.stdout.take().unwrap();
        let (tx, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(data) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.send(data).is_err() {
                    break;
                }
            }
        });
        Self { process, receiver }
    }
    fn send(&mut self, msg: Value) {
        writeln!(self.process.stdin.as_mut().unwrap(), "{msg}").unwrap();
    }
    fn request(&mut self, id: u32, method: &str, params: Value) -> Value {
        // Allow the real adapter's tool deadline and 5s for test host scheduling.
        // Unrelated notifications must not extend the request deadline.
        let tool = params.get("name").and_then(Value::as_str).unwrap_or(method);
        let budget = match tool {
            "send_attachment" | "retry_send" => 60,
            "wait_for_events" => 35,
            _ => 15,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(budget);
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let data = self
                .receiver
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap_or_else(|e| panic!("stdio request {id} ({tool}) failed: {e}"));
            if data["id"] == id {
                assert!(data["error"].is_null(), "request {id} rejected");
                return data["result"].clone();
            }
        }
    }
    fn tool(&mut self, id: u32, name: &str, args: Value) -> Value {
        self.request(id, "tools/call", json!({"name":name,"arguments":args}))
    }
}
impl Drop for ClientProcess {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// A bridge that serves the adapter built next to this test executable.
pub(super) fn installed(dir: &std::path::Path, db: History) -> Bridge {
    Bridge::open(
        dir,
        crate::Setup {
            db,
            handoffs: Default::default(),
            access: Box::new(|| Some((0, Policy::default()))),
            seal: Box::new(TestSeal),
            bot: String::new(),
            relocate: None,
        },
    )
}

pub(super) fn run_installed_host(test_name: &str) -> bool {
    let this = std::env::current_exe().unwrap();
    if !this.file_name().unwrap().eq_ignore_ascii_case("uTalk.exe") {
        let adapter = std::env::var_os("UTALK_TEST_MCP_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                this.ancestors()
                    .find(|p| p.ends_with("debug") || p.ends_with("release"))
                    .unwrap()
                    .join("utalk-mcp.exe")
            });
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("uTalk.exe");
        std::fs::copy(this, &host).unwrap();
        std::fs::copy(adapter, dir.path().join("utalk-mcp.exe")).expect("build utalk-mcp first");
        assert!(
            Command::new(host)
                .args(["--ignored", "--exact", test_name, "--nocapture"])
                .status()
                .unwrap()
                .success()
        );
        return true;
    }
    false
}

// cargo build -p utalk-mcp, then cargo test -p utalk-mcp-host installed_stdio_pair -- --ignored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a built utalk-mcp.exe alongside the isolated desktop test host"]
async fn installed_stdio_pair() {
    if run_installed_host("tests::installed_stdio_pair") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("db")).await.unwrap();
    let bridge = installed(dir.path(), db.clone());
    let key = seed(&bridge, 4031, "测试员", "本机 MCP 联调").await;
    seed(&bridge, 4032, "未授权", "本机私密消息").await;
    bridge.toggle(true).await.unwrap();
    let result = bridge
        .grant(None, "测试".into(), vec![key], 7, false)
        .await
        .unwrap();
    let mut child = ClientProcess::start(&config(&result));
    let init=child.request(1,"initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}));
    assert_eq!(init["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    child.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    assert_eq!(
        child.request(2, "tools/list", json!({}))["tools"]
            .as_array()
            .unwrap()
            .len(),
        22
    );
    let contacts = child.tool(3, "list_contacts", json!({}));
    let target = &contacts["structuredContent"]["items"][0];
    assert_eq!(target["name"], "测试员", "{contacts}");
    for (id, name, args) in [
        (4, "list_conversations", json!({})),
        (
            5,
            "get_messages",
            json!({"conversation_id":target["conversation_id"]}),
        ),
        (6, "search_messages", json!({"query":"本机"})),
        (7, "list_unread", json!({})),
        (8, "list_transfers", json!({})),
    ] {
        let reply = child.tool(id, name, args);
        let items = reply["structuredContent"]["items"]
            .as_array()
            .expect("missing structured result");
        assert_eq!(items.len(), usize::from(id != 8));
        if id != 8 {
            assert!(
                bridge
                    .store
                    .locate(items[0]["reference"].as_str().unwrap())
                    .await
                    .is_ok()
            );
        }
        assert!(!reply.to_string().contains("私密"));
    }
    assert_eq!(db.unread_total().await.unwrap(), 2);
    assert_eq!(bridge.status()["clients"][0]["connected"], true);
    let client = bridge.status()["clients"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    bridge.revoke(&client).unwrap();
    assert_eq!(child.tool(9, "list_contacts", json!({}))["isError"], true);
    drop(child);
    bridge.shutdown();
    db.close().await;
}
#[test]
#[ignore = "needs a built utalk-mcp.exe and an 11 s delay to cross all three old deadlines"]
fn installed_stdio_slow_attachment() {
    if run_installed_host("tests::installed_stdio_slow_attachment") {
        return;
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap()
        .block_on(slow_attachment());
}

async fn slow_attachment() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("authorized");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("sample.bin"), b"synthetic").unwrap();
    let db = History::open(&dir.path().join("db")).await.unwrap();
    let bridge = installed(dir.path(), db.clone());
    let (key, sender, receiver, _rx) = pair(&bridge).await;
    bridge.bind_handle(sender.clone());
    bridge.toggle(true).await.unwrap();
    let root = Root::new(source).unwrap();
    let rights = Rights {
        can_attach: true,
        roots: vec![root.clone()],
        ..Default::default()
    };
    let grant = bridge
        .authorize(None, "测试".into(), vec![key], 7, true, rights)
        .await
        .unwrap();
    let mut child = ClientProcess::start(&config(&grant));
    child.request(1,"initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}));
    child.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let contacts = child.tool(2, "list_contacts", json!({}));
    let args = json!({
        "conversation_id":contacts["structuredContent"]["items"][0]["conversation_id"],
        "root_id":root.id, "path":"sample.bin", "kind":"file", "request_id":"slow_1"
    });
    // Queue the real hash behind a slow worker, independent of disk and CPU speed.
    let start = std::time::Instant::now();
    let blocker = tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(11)));
    let first = child.tool(3, "send_attachment", args.clone());
    assert_eq!(first["structuredContent"]["status"], "sent", "{first}");
    assert!(start.elapsed() >= Duration::from_secs(10));
    blocker.await.unwrap();
    let repeated = child.tool(4, "send_attachment", args);
    assert_eq!(
        first["structuredContent"]["send_id"],
        repeated["structuredContent"]["send_id"]
    );
    let drafts = child.tool(5, "list_sends", json!({}));
    assert_eq!(
        drafts["structuredContent"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    drop(child);
    sender.stop().await.unwrap();
    receiver.stop().await.unwrap();
    bridge.shutdown();
    db.close().await;
}

#[tokio::test]
async fn missing_bridge_on_restart_disables_saved_listener_until_explicit_enable() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("db")).await.unwrap();
    let load = |exe| Bridge::load(dir.path(), db.clone(), exe, || Some((0, Policy::default())));
    let exe = std::env::current_exe().unwrap();
    let bridge = load(exe.clone());
    bridge.toggle(true).await.unwrap();
    bridge.shutdown();
    tokio::task::yield_now().await;
    let unavailable = load(dir.path().join("missing.exe"));
    assert_eq!(unavailable.status()["enabled"], false);
    assert!(unavailable.status()["warning"].is_string());
    assert_eq!(load(exe).status()["enabled"], false);
    db.close().await;
}

#[tokio::test]
async fn legacy_credentials_keep_read_scopes_but_never_inherit_execution() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("history")).await.unwrap();
    let load = || {
        Bridge::load(
            dir.path(),
            db.clone(),
            std::env::current_exe().unwrap(),
            || Some((0, Policy::default())),
        )
    };
    let b = load();
    let key = seed(&b, 4410, "历史测试", "原消息").await;
    b.toggle(true).await.unwrap();
    let token = secret(&config(
        &b.grant(None, "旧客户端".into(), vec![key.clone()], 7, true)
            .await
            .unwrap(),
    ));
    let id = b.store.authenticate(&token).unwrap().0.scopes[0].id.clone();
    let restricted = secret(&config(
        &b.grant(None, "仅旧写入".into(), vec![key.clone()], 7, true)
            .await
            .unwrap(),
    ));
    b.toggle(false).await.unwrap();
    let mut registry = b.store.live.lock().unwrap().registry.clone();
    registry.grants[1].rights.tools = Some(vec!["draft_message".into()]);
    let grant = &mut registry.grants[0];
    grant.rights = Rights {
        tools: Some(
            [
                "list_contacts",
                "get_messages",
                "draft_message",
                "draft_attachment",
                "get_draft_status",
                "draft_action",
                "wait_for_events",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
        can_group: true,
        can_attach: true,
        can_members: true,
        roots: vec![Root::new(dir.path().to_owned()).unwrap()],
        action_keyword: Some("历史".into()),
        ..Default::default()
    };
    let mut legacy = serde_json::to_value(&registry).unwrap();
    legacy.as_object_mut().unwrap().remove("direct");
    let sealed = TestSeal
        .seal(&serde_json::to_vec(&legacy).unwrap(), DOMAIN)
        .unwrap();
    registry::save(&b.store.file, &sealed).unwrap();
    drop(b);
    let b = load();
    let migrated: Registry = serde_json::from_slice(
        &TestSeal
            .open(&std::fs::read(&b.store.file).unwrap(), DOMAIN)
            .unwrap(),
    )
    .unwrap();
    assert!(migrated.direct);
    let grant = &migrated.grants[0];
    assert!(!grant.can_send_direct && !grant.rights.can_group && !grant.rights.can_attach);
    assert!(grant.rights.roots.is_empty() && grant.rights.action_keyword.is_none());
    assert!(grant.rights.can_members);
    assert_eq!(
        migrated.grants[1].rights.tools.as_deref(),
        Some([].as_slice())
    );
    assert_eq!(
        grant.rights.tools.as_ref().unwrap(),
        &["list_contacts", "get_messages", "wait_for_events"]
    );
    b.toggle(true).await.unwrap();
    assert!(
        call(&b, &restricted, "list_contacts", json!({}))
            .await
            .is_err()
    );
    let restricted_id = migrated.grants[1].id.clone();
    let rights = Rights {
        tools: Some(vec!["list_contacts".into()]),
        ..Default::default()
    };
    b.authorize(
        Some(restricted_id),
        "仅新读取".into(),
        vec![key],
        7,
        true,
        rights,
    )
    .await
    .unwrap();
    let scope = call(&b, &restricted, "list_contacts", json!({}))
        .await
        .unwrap()["items"][0]["conversation_id"]
        .clone();
    assert_eq!(
        call(
            &b,
            &restricted,
            "send_message",
            json!({"conversation_id":scope,"text":"未授权"})
        )
        .await
        .unwrap_err(),
        "此工具未获授权"
    );
    assert_eq!(
        call(&b, &token, "list_contacts", json!({})).await.unwrap()["items"][0]["conversation_id"],
        id
    );
    for tool in [
        "draft_message",
        "cancel_draft",
        "send_message",
        "send_group_message",
        "send_attachment",
        "create_action",
        "retry_send",
    ] {
        assert!(
            call(
                &b,
                &token,
                tool,
                json!({"conversation_id":id,"text":"不可发送"})
            )
            .await
            .is_err()
        );
    }
    b.shutdown();
    db.close().await;
}
