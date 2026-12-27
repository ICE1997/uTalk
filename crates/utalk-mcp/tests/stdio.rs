//! Test the actual executable as a client would, without using a live user profile.
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    time::timeout,
};

const BIN: &str = env!("CARGO_BIN_EXE_utalk-mcp");
const TOKEN: &str = "f96e363882e1dd8dffff0dad05a35f7352181eab54aabada3795f01c82c6058b";
const TIMEOUT: Duration = Duration::from_secs(6);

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
}

fn check_tools(reply: Value) {
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 6);
    for name in [
        "list_contacts",
        "list_conversations",
        "search_messages",
        "get_messages",
        "list_transfers",
        "list_unread",
    ] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["openWorldHint"], false);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert_eq!(tool["inputSchema"]["properties"]["limit"]["maximum"], 50);
    }
}

#[tokio::test]
async fn legacy_initialize_tools_validation_and_offline_error() {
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
    c.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await;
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
