//! Test the actual executable as a client would, without using a live user profile.
use serde_json::{Value, json};
use std::{
    process::Stdio,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    time::timeout,
};

const BIN: &str = env!("CARGO_BIN_EXE_utalk-mcp");
const TOKEN: &str = "f96e363882e1dd8dffff0dad05a35f7352181eab54aabada3795f01c82c6058b";
const TIMEOUT: Duration = Duration::from_secs(6);
const PRIVATE: &str = "私密发送样本";

struct Client {
    process: Child,
    replies: Lines<BufReader<ChildStdout>>,
}

impl Client {
    fn spawn() -> Self {
        let mut process = Command::new(BIN)
            .args(["--endpoint", "59f58c5ef546171245c37801af93df00"])
            .env("UTALK_MCP_TOKEN", TOKEN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let replies = BufReader::new(process.stdout.take().unwrap()).lines();
        Self { process, replies }
    }

    async fn send(&mut self, request: Value) {
        self.process
            .stdin
            .as_mut()
            .unwrap()
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        let line = timeout(TIMEOUT, self.replies.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!line.contains(TOKEN));
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        reply
    }

    async fn close(mut self) {
        drop(self.process.stdin.take());
        let result = timeout(TIMEOUT, self.process.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert!(result.status.success());
        assert!(result.stderr.is_empty());
    }

    async fn reject(&mut self, name: &str, args: Value) {
        let reply = self
            .request(2, "tools/call", json!({"name":name,"arguments":args}))
            .await;
        assert_eq!(reply["error"]["code"], -32602, "{name} {args} {reply}");
        assert!(!reply.to_string().contains(PRIVATE));
    }

    async fn offline(&mut self, name: &str, args: Value) {
        let reply = self
            .request(2, "tools/call", json!({"name":name,"arguments":args}))
            .await;
        assert_eq!(reply["result"]["isError"], true, "{name} {reply}");
        assert!(!reply.to_string().contains("🙂"));
        assert!(!reply.to_string().contains(PRIVATE));
    }
}

fn check_tools(reply: Value) {
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 23);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(!name.contains("draft"));
        let sends = name.starts_with("send_") || name == "retry_send";
        let reads = !sends && name != "create_action";
        assert_eq!(tool["annotations"]["readOnlyHint"], reads);
        assert_eq!(tool["annotations"]["destructiveHint"], sends);
        assert_eq!(tool["annotations"]["idempotentHint"], reads);
        assert_eq!(tool["annotations"]["openWorldHint"], sends);
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        let description = tool["description"].as_str().unwrap();
        match name {
            "send_message" | "get_send_status" | "list_sends" => {
                assert!(description.contains("queued") && description.contains("等待上线"));
            }
            "send_reply" | "send_attachment" => {
                assert!(description.contains("单聊需对方在线"));
            }
            _ => {}
        }
    }
    // Each tool's own rules live in its description, not the instructions.
    let descriptions: String = tools
        .iter()
        .map(|t| t["description"].as_str().unwrap())
        .collect();
    for phrase in [
        "补发",
        "deliveries",
        "accepted",
        "外部脚本",
        "settled",
        "message_reference",
    ] {
        assert!(descriptions.contains(phrase), "{phrase}");
    }
    for name in [
        "list_contacts",
        "list_conversations",
        "search_messages",
        "get_messages",
        "list_transfers",
        "list_unread",
        "get_new_messages",
        "list_mentions",
        "list_pending_actions",
    ] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["properties"]["limit"]["maximum"], 50);
    }
    let schema =
        |name: &str| &tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"];
    for (name, fields, required) in [
        (
            "get_new_messages",
            &["conversation_id", "after", "limit"][..],
            false,
        ),
        (
            "list_mentions",
            &["conversation_id", "since", "until", "limit", "before"][..],
            false,
        ),
        (
            "list_pending_actions",
            &["conversation_id", "before", "limit"][..],
            false,
        ),
        (
            "get_conversation_context",
            &["reference", "radius"][..],
            true,
        ),
        ("get_transfer_status", &["reference"][..], true),
        ("wait_for_events", &["after", "timeout_ms"][..], false),
    ] {
        let input = schema(name);
        let properties = input["properties"].as_object().unwrap();
        assert_eq!(properties.len(), fields.len());
        assert!(fields.iter().all(|key| properties.contains_key(*key)));
        assert_eq!(
            input["required"],
            if required {
                json!(["reference"])
            } else {
                json!([])
            }
        );
    }
    let radius = &schema("get_conversation_context")["properties"]["radius"];
    assert_eq!(radius["minimum"], 1);
    assert_eq!(radius["maximum"], 20);
    assert_eq!(radius["default"], 5);
    let wait = &schema("wait_for_events")["properties"];
    assert_eq!(wait["timeout_ms"]["minimum"], 100);
    assert_eq!(wait["timeout_ms"]["maximum"], 20000);
    assert_eq!(wait["timeout_ms"]["default"], 10000);
    assert_eq!(wait["after"]["maxLength"], 128);
    let after = &schema("get_new_messages")["properties"]["after"];
    assert!(after["pattern"].as_str().unwrap().contains("latest"));
    for (name, required) in [
        ("list_group_members", json!([])),
        ("list_attachment_roots", json!([])),
        ("send_message", json!(["conversation_id", "text"])),
        ("send_group_message", json!(["conversation_id", "text"])),
        ("send_reply", json!(["reference", "text"])),
        ("create_action", json!(["reference", "text"])),
        (
            "send_attachment",
            json!(["conversation_id", "path", "kind"]),
        ),
        ("get_send_status", json!(["send_id"])),
        ("list_sends", json!([])),
        ("retry_send", json!(["send_id", "members"])),
    ] {
        let schema = &tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"];
        assert_eq!(schema["required"], required);
        let declared = schema["properties"].as_object().unwrap();
        let required = required.as_array().unwrap();
        for k in required {
            assert_eq!(
                declared[k.as_str().unwrap()]["type"],
                if k == "members" { "array" } else { "string" }
            );
        }
        if name.starts_with("send_") || name == "create_action" {
            assert_eq!(
                declared["text"]["maxLength"],
                if name == "create_action" { 200 } else { 2000 }
            );
            assert_eq!(declared["request_id"]["type"], "string");
            let optional = match name {
                "create_action" => {
                    assert_eq!(declared["due_at"]["type"], "integer");
                    2
                }
                "send_reply" | "send_group_message" => {
                    let mentions = &declared["mentions"];
                    assert_eq!(mentions["type"], "array");
                    assert_eq!(mentions["items"]["type"], "string");
                    assert_eq!(mentions["items"]["pattern"], "^[0-9a-f]{32}$");
                    assert_eq!(mentions["maxItems"], 16);
                    assert_eq!(mentions["uniqueItems"], true);
                    2
                }
                "send_attachment" => {
                    assert_eq!(declared["path"]["maxLength"], 512);
                    assert_eq!(declared["root_id"]["type"], "string");
                    assert_eq!(declared["root_id"]["pattern"], "^[0-9a-f]{32}$");
                    assert_eq!(declared["kind"]["enum"], json!(["image", "file"]));
                    3
                }
                _ => 1,
            };
            assert_eq!(declared.len(), required.len() + optional);
        } else if name == "retry_send" {
            assert_eq!(declared.len(), 2);
            assert_eq!(declared["send_id"]["pattern"], "^[0-9a-f]{32}$");
            assert_eq!(declared["members"]["items"]["pattern"], "^[0-9a-f]{32}$");
            assert_eq!(declared["members"]["minItems"], 1);
            assert_eq!(declared["members"]["maxItems"], 128);
            assert_eq!(declared["members"]["uniqueItems"], true);
        } else if name == "list_group_members" {
            assert_eq!(declared.len(), 1);
            assert_eq!(declared["conversation_id"]["pattern"], "^[0-9a-f]{32}$");
        } else {
            assert_eq!(declared.len(), required.len());
        }
    }
}

async fn initialized() -> Client {
    let mut c = Client::spawn();
    let start = c
        .request(
            1,
            "initialize",
            json!({
                "protocolVersion":"2025-11-25",
                "clientInfo":{"name":"test","version":"1"},
                "capabilities":{}
            }),
        )
        .await;
    assert_eq!(start["result"]["serverInfo"]["name"], "utalk-mcp");
    assert_eq!(
        start["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    let instructions = start["result"]["instructions"].as_str().unwrap();
    for phrase in [
        "仅在用户明确要求时调用",
        "queued 表示等待上线，尚未发出",
        "24 小时",
        "撤销或变更授权",
        "只有 delivered 表示已送达",
        "send_message",
        "send_attachment",
        "send_group_message",
        "send_reply",
        "send_id",
        "切勿自动重发",
        "get_new_messages",
        "wait_for_send",
    ] {
        assert!(instructions.contains(phrase), "{phrase}");
    }
    c.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await;
    c
}

#[tokio::test]
async fn legacy_initialize_tools_validation_and_offline_error() {
    let mut c = initialized().await;
    check_tools(c.request(2, "tools/list", json!({})).await);
    for (name, args) in [
        ("_session", json!({})),
        ("send_message", json!({})),
        ("search_messages", json!({"query":"\n"})),
        ("list_contacts", json!({"limit":51})),
        ("list_unread", json!({"since":42,"until":41})),
        ("list_transfers", json!({"status":"invalid"})),
        ("get_messages", json!({})),
        ("get_messages", json!({"conversation_id":"prefix/123"})),
        ("list_conversations", json!({"before":"1 OR 1"})),
        ("list_conversations", json!({"token":"not a tool argument"})),
    ] {
        let reply = c
            .request(3, "tools/call", json!({"name":name,"arguments":args}))
            .await;
        assert_eq!(reply["error"]["code"], -32602, "{name} {reply}");
    }
    let reply = c
        .request(4, "tools/call", json!({"name":"list_conversations"}))
        .await;
    assert_eq!(reply["result"]["isError"], true);
    c.close().await;
}

#[tokio::test]
async fn incremental_queries_and_event_wait_use_independent_cursors() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let reference = format!("utalk:{id}:41");
    for (name, args) in [
        ("get_new_messages", json!({})),
        (
            "get_new_messages",
            json!({"after":"latest","conversation_id":id}),
        ),
        ("get_new_messages", json!({"after":"0","limit":1})),
        (
            "get_new_messages",
            json!({"after":"9223372036854775807","limit":50}),
        ),
        ("list_mentions", json!({})),
        (
            "list_mentions",
            json!({"conversation_id":id,"since":0,"until":2,"before":"99","limit":4}),
        ),
        ("get_conversation_context", json!({"reference":reference})),
        (
            "get_conversation_context",
            json!({"reference":reference,"radius":1}),
        ),
        (
            "get_conversation_context",
            json!({"reference":reference,"radius":20}),
        ),
        ("get_transfer_status", json!({"reference":reference})),
        ("list_pending_actions", json!({})),
        (
            "list_pending_actions",
            json!({"conversation_id":id,"before":"85","limit":4}),
        ),
        ("wait_for_events", json!({})),
        (
            "wait_for_events",
            json!({"after":"opaque:a-b_1","timeout_ms":100}),
        ),
        (
            "wait_for_events",
            json!({"after":"x".repeat(128),"timeout_ms":20000}),
        ),
    ] {
        c.offline(name, args).await;
    }
    for after in [
        json!(""),
        json!(1),
        json!("LATEST"),
        json!("00"),
        json!("-1"),
        json!("9223372036854775808"),
        json!("opaque:a-b_1"),
    ] {
        c.reject("get_new_messages", json!({"after":after})).await;
    }
    for (name, args) in [
        ("get_new_messages", json!({"before":"1"})),
        ("get_new_messages", json!({"limit":0})),
        ("list_mentions", json!({"since":10,"until":10})),
        ("list_mentions", json!({"conversation_id":"group"})),
        ("get_conversation_context", json!({"radius":1})),
        (
            "get_conversation_context",
            json!({"reference":reference,"radius":0}),
        ),
        (
            "get_conversation_context",
            json!({"reference":reference,"radius":21}),
        ),
        ("get_transfer_status", json!({})),
        (
            "get_transfer_status",
            json!({"reference":"utalk:invalid:10"}),
        ),
        (
            "get_transfer_status",
            json!({"reference":reference,"retry":true}),
        ),
        ("list_pending_actions", json!({"before":5})),
        ("list_pending_actions", json!({"since":1})),
        ("wait_for_events", json!({"after":1})),
        ("wait_for_events", json!({"after":""})),
        ("wait_for_events", json!({"after":"x".repeat(129)})),
        ("wait_for_events", json!({"timeout_ms":99})),
        ("wait_for_events", json!({"timeout_ms":20001})),
        ("wait_for_events", json!({"timeout_ms":100.5})),
        ("wait_for_events", json!({"include_text":true})),
        ("wait_for_events", json!({"script":PRIVATE})),
    ] {
        c.reject(name, args).await;
    }
    c.close().await;
}

#[tokio::test]
async fn local_action_has_a_future_optional_deadline() {
    let mut c = initialized().await;
    let reference = "utalk:1234567890abcdef1234567890abcdef:41";
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    c.offline("create_action", json!({"reference":reference,"text":"办"}))
        .await;
    c.offline("create_action",json!({"reference":reference,"text":"🙂".repeat(200),"due_at":now+86400000,"request_id":"act-1"})).await;
    for args in [
        json!({"text":PRIVATE}),
        json!({"reference":reference}),
        json!({"reference":"bad","text":PRIVATE}),
        json!({"reference":reference,"text":" \n "}),
        json!({"reference":reference,"text":"🙂".repeat(201)}),
        json!({"reference":reference,"text":PRIVATE,"due_at":now-1}),
        json!({"reference":reference,"text":PRIVATE,"due_at":"tomorrow"}),
        json!({"reference":reference,"text":PRIVATE,"due_at":null}),
        json!({"reference":reference,"text":PRIVATE,"request_id":"bad id"}),
        json!({"reference":reference,"text":PRIVATE,"approve":true}),
        json!({"reference":reference,"text":PRIVATE,"command":"script"}),
    ] {
        c.reject("create_action", args).await;
    }
    for name in [
        "draft_action",
        "approve_action",
        "execute_action",
        "run_script",
        "complete_action",
    ] {
        c.reject(name, json!({})).await;
    }
    c.close().await;
}

#[tokio::test]
async fn send_tools_reject_legacy_calls_and_undeclared_fields() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let reference = format!("utalk:{id}:9223372036854775807");
    let text = PRIVATE;
    for (name, args) in [
        ("draft_message", json!({"conversation_id":id,"text":text})),
        (
            "draft_group_message",
            json!({"conversation_id":id,"text":text}),
        ),
        ("draft_reply", json!({"reference":reference,"text":text})),
        (
            "draft_attachment",
            json!({"conversation_id":id,"root_id":id,"path":"doc.txt","kind":"file"}),
        ),
        ("draft_action", json!({"reference":reference,"text":text})),
        ("get_draft_status", json!({"draft_id":id})),
        ("list_drafts", json!({})),
        ("cancel_draft", json!({"draft_id":id})),
        ("approve_draft", json!({"draft_id":id})),
        ("list_group_members", json!({"conversation_id":"bad"})),
        (
            "list_group_members",
            json!({"conversation_id":id,"limit":10}),
        ),
        ("list_attachment_roots", json!({"path":"files"})),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"mentions":[id]}),
        ),
        (
            "send_group_message",
            json!({"conversation_id":id,"text":text,"approved":true}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"send":true}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"approved":true}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"before":"1"}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":" \n\t "}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":"坏\0值"}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":"测".repeat(2001)}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"request_id":""}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"request_id":"中文"}),
        ),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"request_id":"dir/file"}),
        ),
        (
            "send_reply",
            json!({"reference":reference,"text":text,"request_id":"X".repeat(65)}),
        ),
        (
            "send_reply",
            json!({"reference":reference,"conversation_id":id,"text":text}),
        ),
        (
            "send_reply",
            json!({"reference":format!("utalk:{id}:0"),"text":text}),
        ),
        (
            "send_reply",
            json!({"reference":format!("utalk:{id}:9223372036854775808"),"text":text}),
        ),
        ("send_reply", json!({"reference":"utalk:bad:9","text":text})),
        ("send_reply", json!({"reference":reference})),
        ("get_send_status", json!({"send_id":"bad"})),
        ("list_sends", json!({"limit":10})),
        ("get_send_status", json!({"draft_id":id})),
    ] {
        c.reject(name, args).await;
    }
    c.close().await;
}

#[tokio::test]
async fn retry_requires_nonempty_unique_original_member_ids_without_new_content() {
    let mut c = initialized().await;
    let id = "a".repeat(32);
    let members: Vec<_> = (0..129).map(|i| format!("{i:032x}")).collect();
    for args in [
        json!({}),
        json!({"send_id":id}),
        json!({"members":[id]}),
        json!({"send_id":"invalid","members":[id]}),
        json!({"send_id":id,"members":[]}),
        json!({"send_id":id,"members":id}),
        json!({"send_id":id,"members":[id,id]}),
        json!({"send_id":id,"members":["A".repeat(32)]}),
        json!({"send_id":id,"members":[null]}),
        json!({"send_id":id,"members":members}),
        json!({"send_id":id,"members":[id],"text":PRIVATE}),
        json!({"send_id":id,"members":[id],"request_id":"extra"}),
    ] {
        c.reject("retry_send", args).await;
    }
    c.offline("retry_send", json!({"send_id":id,"members":members[..128]}))
        .await;
    c.close().await;
}

#[tokio::test]
async fn group_mentions_must_be_unique_and_bounded_for_messages_and_replies() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let reference = format!("utalk:{id}:1");
    for mentions in [
        json!(null),
        json!(id),
        json!([id, id]),
        json!([id, null]),
        json!([id.to_uppercase()]),
        json!(["f".repeat(31)]),
        json!((0..17).map(|i| format!("{i:032x}")).collect::<Vec<_>>()),
    ] {
        c.reject(
            "send_group_message",
            json!({"conversation_id":id,"text":PRIVATE,"mentions":mentions}),
        )
        .await;
        c.reject(
            "send_reply",
            json!({"reference":reference,"text":PRIVATE,"mentions":mentions}),
        )
        .await;
    }
    c.close().await;
}

#[tokio::test]
async fn attachments_require_one_unambiguous_file_and_optional_nonblank_caption() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let args =
        json!({"conversation_id":id,"root_id":id,"path":"a/b.png","kind":"image","text":PRIVATE});
    for key in ["conversation_id", "root_id", "path", "kind"] {
        let mut missing = args.clone();
        missing.as_object_mut().unwrap().remove(key);
        c.reject("send_attachment", missing).await;
    }
    for (field, value) in [
        ("root_id", json!("root")),
        ("root_id", json!(id.to_uppercase())),
        ("kind", json!("folder")),
        ("kind", json!("IMAGE")),
        ("text", json!(" \n ")),
        ("text", json!("字".repeat(2001))),
        ("path", json!(["a.png", "b.png"])),
        ("path", json!("字".repeat(513))),
        ("mentions", json!([id])),
        ("send", json!(true)),
        ("request_id", json!("bad id")),
    ] {
        let mut invalid = args.clone();
        invalid[field] = value;
        c.reject("send_attachment", invalid).await;
    }
    for path in [
        "",
        ".",
        "..",
        "../a",
        "a/.",
        "a/../b",
        r"a\.\b",
        r"..\b",
        "a//b",
        r"a\/b",
        "a/",
        r"a\",
        "/a",
        r"\a",
        r"\\server\share\file",
        "//server/file",
        "C:foo",
        r"C:\foo",
        "a/b:stream",
        "a/.. /b",
        "a./b",
        "a\0b",
        "a\nb",
        "*.png",
    ] {
        let mut invalid = args.clone();
        invalid["path"] = json!(path);
        c.reject("send_attachment", invalid).await;
    }
    // Absolute paths use a drive letter on Windows and start at `/` elsewhere.
    let foreign = if cfg!(windows) { "/foo" } else { r"C:\foo" };
    for path in [
        "",
        "foo.txt",
        foreign,
        r"\foo",
        r"\\host\share\foo",
        r"\\?\C:\foo",
        r"\\.\C:\foo",
        r"C:",
        r"C:foo",
        r"C:\",
        r"5:\foo",
        r"中:\foo",
        "D://foo",
        r"D:\..\foo",
        "D:/file.txt:stream",
        "d:/a/./b",
        "C:/foo.",
        "C:/foo ",
        "C:/foo\n.txt",
        "//foo",
        "/a/../b",
        "/a/b:stream",
        "/foo.",
        "/foo\n.txt",
    ] {
        let invalid = json!({"conversation_id":id,"path":path,"kind":"file"});
        c.reject("send_attachment", invalid).await;
    }
    c.close().await;
}

#[cfg(windows)]
const ABSOLUTE_FILE: &str = r"D:\文档\私密发送样本 1.txt";
#[cfg(windows)]
const ABSOLUTE_IMAGE: &str = "c:/图集/私密发送样本.png";
#[cfg(not(windows))]
const ABSOLUTE_FILE: &str = "/Users/测试/文档/私密发送样本 1.txt";
#[cfg(not(windows))]
const ABSOLUTE_IMAGE: &str = "/Volumes/资料/图集/私密发送样本.png";

#[tokio::test]
async fn valid_sends_reach_the_offline_desktop_without_echoing_content() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let text = "🙂".repeat(2000);
    let members: Vec<_> = (0..16).map(|i| format!("{i:032x}")).collect();
    for (name, args) in [
        ("list_group_members", json!({})),
        ("list_group_members", json!({"conversation_id":id})),
        ("list_attachment_roots", json!({})),
        ("send_message", json!({"conversation_id":id,"text":text})),
        (
            "send_message",
            json!({"conversation_id":id,"text":text,"request_id":"_-Aa99"}),
        ),
        (
            "send_reply",
            json!({"reference":format!("utalk:{id}:1"),"text":text,"request_id":"X".repeat(64)}),
        ),
        (
            "send_group_message",
            json!({"conversation_id":id,"text":text}),
        ),
        (
            "send_group_message",
            json!({"conversation_id":id,"text":text,"mentions":members,"request_id":"group1"}),
        ),
        (
            "send_reply",
            json!({"reference":format!("utalk:{id}:1"),"text":text,"mentions":members}),
        ),
        (
            "send_attachment",
            json!({"conversation_id":id,"root_id":id,"path":"图集/私密发送样本.png","kind":"image"}),
        ),
        (
            "send_attachment",
            json!({"conversation_id":id,"root_id":id,"path":r"文档\私密发送样本 1.txt","kind":"file","text":text,"request_id":"attachment1"}),
        ),
        (
            "send_attachment",
            json!({"conversation_id":id,"root_id":id,"path":"😀".repeat(512),"kind":"file"}),
        ),
        (
            "send_attachment",
            json!({"conversation_id":id,"path":ABSOLUTE_FILE,"kind":"file"}),
        ),
        (
            "send_attachment",
            json!({"conversation_id":id,"path":ABSOLUTE_IMAGE,"kind":"image","text":text}),
        ),
        ("get_send_status", json!({"send_id":id})),
        ("list_sends", json!({})),
        ("retry_send", json!({"send_id":id,"members":[id]})),
    ] {
        c.offline(name, args).await;
    }
    c.close().await;
}

#[tokio::test]
async fn inline_discovery_and_tool_list() {
    let mut c = Client::spawn();
    let params = json!({"_meta":{
        "io.modelcontextprotocol/protocolVersion":"2026-07-28",
        "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},
        "io.modelcontextprotocol/clientCapabilities":{}
    }});
    let discovery = c.request(1, "server/discover", params.clone()).await;
    assert_eq!(
        discovery["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "utalk-mcp",
        "{discovery}"
    );
    check_tools(c.request(2, "tools/list", params).await);
    c.close().await;
}

#[tokio::test]
async fn cli_help_and_version_are_available_without_an_endpoint() {
    for (flag, expected) in [
        ("--help", "--endpoint"),
        ("--version", env!("CARGO_PKG_VERSION")),
    ] {
        let output = Command::new(BIN)
            .arg(flag)
            .env("UTALK_MCP_TOKEN", TOKEN)
            .output()
            .await
            .unwrap();
        assert!(output.status.success() && output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(expected));
        assert!(!text.contains(TOKEN));
    }
}

#[tokio::test]
async fn repeated_tool_discovery_stays_responsive() {
    let mut c = initialized().await;
    let start = Instant::now();
    timeout(TIMEOUT, async {
        for id in 2..102 {
            let result = c.request(id, "tools/list", json!({})).await;
            assert_eq!(result["result"]["tools"].as_array().unwrap().len(), 23);
        }
    })
    .await
    .expect("100 local tool listings exceeded the latency budget");
    eprintln!("100 stdio tools/list calls took {:?}", start.elapsed());
    c.close().await;
}

#[tokio::test]
async fn bad_config_has_no_stdout_or_secrets() {
    let output = Command::new(BIN)
        .args(["--endpoint", "invalid/path"])
        .env("UTALK_MCP_TOKEN", TOKEN)
        .output()
        .await
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains(TOKEN));
}
