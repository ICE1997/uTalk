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
const PRIVATE: &str = "私密草稿样本";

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
    assert_eq!(tools.len(), 22);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let creates = name.starts_with("draft_");
        let cancels = name == "cancel_draft";
        assert_eq!(tool["annotations"]["readOnlyHint"], !creates && !cancels);
        assert_eq!(tool["annotations"]["destructiveHint"], cancels);
        assert_eq!(tool["annotations"]["idempotentHint"], !creates);
        assert_eq!(tool["annotations"]["openWorldHint"], false);
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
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
        ("draft_message", json!(["conversation_id", "text"])),
        ("draft_group_message", json!(["conversation_id", "text"])),
        ("draft_reply", json!(["reference", "text"])),
        ("draft_action", json!(["reference", "text"])),
        (
            "draft_attachment",
            json!(["conversation_id", "root_id", "path", "kind"]),
        ),
        ("get_draft_status", json!(["draft_id"])),
        ("list_drafts", json!([])),
        ("cancel_draft", json!(["draft_id"])),
    ] {
        let schema = &tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"];
        assert_eq!(schema["required"], required);
        let declared = schema["properties"].as_object().unwrap();
        let required = required.as_array().unwrap();
        for k in required {
            assert_eq!(declared[k.as_str().unwrap()]["type"], "string");
        }
        if name.starts_with("draft_") {
            assert_eq!(
                declared["text"]["maxLength"],
                if name == "draft_action" { 200 } else { 2000 }
            );
            assert_eq!(declared["request_id"]["type"], "string");
            let optional = match name {
                "draft_action" => {
                    assert_eq!(declared["due_at"]["type"], "integer");
                    2
                }
                "draft_reply" | "draft_group_message" => {
                    let mentions = &declared["mentions"];
                    assert_eq!(mentions["type"], "array");
                    assert_eq!(mentions["items"]["type"], "string");
                    assert_eq!(mentions["items"]["pattern"], "^[0-9a-f]{32}$");
                    assert_eq!(mentions["maxItems"], 16);
                    assert_eq!(mentions["uniqueItems"], true);
                    2
                }
                "draft_attachment" => {
                    assert_eq!(declared["path"]["maxLength"], 512);
                    assert_eq!(declared["root_id"]["pattern"], "^[0-9a-f]{32}$");
                    assert_eq!(declared["kind"]["enum"], json!(["image", "file"]));
                    2
                }
                _ => 1,
            };
            assert_eq!(declared.len(), required.len() + optional);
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
        "桌面端确认",
        "list_group_members",
        "list_attachment_roots",
        "deliveries",
        "wait_for_events",
        "get_new_messages",
        "draft_action",
        "accepted",
        "外部脚本",
    ] {
        assert!(instructions.contains(phrase));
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
async fn action_is_a_reviewable_draft_with_a_future_optional_deadline() {
    let mut c = initialized().await;
    let reference = "utalk:1234567890abcdef1234567890abcdef:41";
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    c.offline("draft_action", json!({"reference":reference,"text":"办"}))
        .await;
    c.offline("draft_action",json!({"reference":reference,"text":"🙂".repeat(200),"due_at":now+86400000,"request_id":"act-1"})).await;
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
        c.reject("draft_action", args).await;
    }
    for name in [
        "send_message",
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
async fn draft_tools_accept_only_declared_fields_and_never_approve_or_send() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let reference = format!("utalk:{id}:9223372036854775807");
    let text = PRIVATE;
    for (name, args) in [
        ("send_draft", json!({"draft_id":id})),
        ("approve_draft", json!({"draft_id":id})),
        ("retry_draft", json!({"draft_id":id})),
        ("list_group_members", json!({"conversation_id":"bad"})),
        (
            "list_group_members",
            json!({"conversation_id":id,"limit":10}),
        ),
        ("list_attachment_roots", json!({"path":"files"})),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"mentions":[id]}),
        ),
        (
            "draft_group_message",
            json!({"conversation_id":id,"text":text,"approved":true}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"send":true}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"approved":true}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"before":"1"}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":" \n\t "}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":"坏\0值"}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":"测".repeat(2001)}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"request_id":""}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"request_id":"中文"}),
        ),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"request_id":"dir/file"}),
        ),
        (
            "draft_reply",
            json!({"reference":reference,"text":text,"request_id":"X".repeat(65)}),
        ),
        (
            "draft_reply",
            json!({"reference":reference,"conversation_id":id,"text":text}),
        ),
        (
            "draft_reply",
            json!({"reference":format!("utalk:{id}:0"),"text":text}),
        ),
        (
            "draft_reply",
            json!({"reference":format!("utalk:{id}:9223372036854775808"),"text":text}),
        ),
        (
            "draft_reply",
            json!({"reference":"utalk:bad:9","text":text}),
        ),
        ("draft_reply", json!({"reference":reference})),
        ("get_draft_status", json!({"draft_id":"bad"})),
        ("list_drafts", json!({"limit":10})),
        ("cancel_draft", json!({"draft_id":id,"status":"sent"})),
    ] {
        c.reject(name, args).await;
    }
    c.close().await;
}

#[tokio::test]
async fn group_mentions_must_be_unique_and_bounded_for_both_draft_types() {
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
            "draft_group_message",
            json!({"conversation_id":id,"text":PRIVATE,"mentions":mentions}),
        )
        .await;
        c.reject(
            "draft_reply",
            json!({"reference":reference,"text":PRIVATE,"mentions":mentions}),
        )
        .await;
    }
    c.close().await;
}

#[tokio::test]
async fn attachment_drafts_require_a_single_relative_file_and_optional_nonblank_caption() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let args =
        json!({"conversation_id":id,"root_id":id,"path":"a/b.png","kind":"image","text":PRIVATE});
    for key in ["conversation_id", "root_id", "path", "kind"] {
        let mut missing = args.clone();
        missing.as_object_mut().unwrap().remove(key);
        c.reject("draft_attachment", missing).await;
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
        c.reject("draft_attachment", invalid).await;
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
        c.reject("draft_attachment", invalid).await;
    }
    c.close().await;
}

#[tokio::test]
async fn valid_drafts_reach_the_offline_desktop_without_echoing_content() {
    let mut c = initialized().await;
    let id = "1234567890abcdef1234567890abcdef";
    let text = "🙂".repeat(2000);
    let members: Vec<_> = (0..16).map(|i| format!("{i:032x}")).collect();
    for (name, args) in [
        ("list_group_members", json!({})),
        ("list_group_members", json!({"conversation_id":id})),
        ("list_attachment_roots", json!({})),
        ("draft_message", json!({"conversation_id":id,"text":text})),
        (
            "draft_message",
            json!({"conversation_id":id,"text":text,"request_id":"_-Aa99"}),
        ),
        (
            "draft_reply",
            json!({"reference":format!("utalk:{id}:1"),"text":text,"request_id":"X".repeat(64)}),
        ),
        (
            "draft_group_message",
            json!({"conversation_id":id,"text":text}),
        ),
        (
            "draft_group_message",
            json!({"conversation_id":id,"text":text,"mentions":members,"request_id":"group1"}),
        ),
        (
            "draft_reply",
            json!({"reference":format!("utalk:{id}:1"),"text":text,"mentions":members}),
        ),
        (
            "draft_attachment",
            json!({"conversation_id":id,"root_id":id,"path":"图集/私密草稿样本.png","kind":"image"}),
        ),
        (
            "draft_attachment",
            json!({"conversation_id":id,"root_id":id,"path":r"文档\私密草稿样本 1.txt","kind":"file","text":text,"request_id":"attachment1"}),
        ),
        (
            "draft_attachment",
            json!({"conversation_id":id,"root_id":id,"path":"😀".repeat(512),"kind":"file"}),
        ),
        ("get_draft_status", json!({"draft_id":id})),
        ("list_drafts", json!({})),
        ("cancel_draft", json!({"draft_id":id})),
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
            assert_eq!(result["result"]["tools"].as_array().unwrap().len(), 22);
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
