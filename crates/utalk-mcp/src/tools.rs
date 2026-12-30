//! Publishes the closed tool list from `utalk-mcp-contract`. Every field is
//! both advertised to the model and checked before IPC.
use rmcp::model::{Tool, ToolAnnotations};
use utalk_mcp_contract::tools::Category;
pub use utalk_mcp_contract::{
    args::{is_hex, valid_event_cursor},
    tools::{ALL, Definition, WAIT, WAIT_SEND, find, writes},
};

pub fn describe(tool: &Definition) -> Tool {
    let send = tool.category == Category::Send;
    Tool::new(tool.name, tool.description, tool.input_schema()).with_annotations(
        ToolAnnotations::new()
            .read_only(tool.read_only())
            // Sending immediately discloses content to another device.
            // request_id is optional, so a repeated call can send twice.
            .destructive(send)
            .idempotent(tool.read_only())
            .open_world(send),
    )
}

#[test]
fn published_annotations_follow_the_tool_category() {
    for tool in ALL {
        let published = serde_json::to_value(describe(tool)).unwrap();
        assert_eq!(
            published["annotations"]["readOnlyHint"],
            !writes(tool.name),
            "{}",
            tool.name
        );
        assert_eq!(
            published["annotations"]["destructiveHint"],
            tool.category == Category::Send,
            "{}",
            tool.name
        );
        assert_eq!(published["inputSchema"]["additionalProperties"], false);
    }
}
