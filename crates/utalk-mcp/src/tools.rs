//! A closed tool list. Every field is both advertised to the model and checked before IPC.
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde_json::{Value, json};

pub fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub struct Definition {
    pub name: &'static str,
    description: &'static str,
    fields: &'static [&'static str],
    required: &'static [&'static str],
}

const WINDOW: &[&str] = &["conversation_id", "since", "until"];
const STATUS: [&str; 4] = ["active", "waiting", "completed", "failed"];

pub const ALL: &[Definition] = &[
    Definition {
        name: "list_contacts",
        description: "按名称列出已授权的单聊联系人及在线状态。省略 query 可列出全部授权联系人。",
        fields: &["query"],
        required: &[],
    },
    Definition {
        name: "list_conversations",
        description: "列出已授权的单聊和群聊，获取用于后续查询的 conversation_id。可按名称筛选。",
        fields: &["query"],
        required: &[],
    },
    Definition {
        name: "search_messages",
        description: "按正文关键词查找已授权且未撤回的消息。可限定单个会话和时间范围。",
        fields: &["query", "conversation_id", "since", "until"],
        required: &["query"],
    },
    Definition {
        name: "get_messages",
        description: "分页读取指定已授权会话的消息，不改变未读计数。可限定时间范围。",
        fields: WINDOW,
        required: &["conversation_id"],
    },
    Definition {
        name: "list_transfers",
        description: "查询已授权会话的文件和图片传输进度及状态。无法读取文件内容。",
        fields: &["conversation_id", "since", "until", "status"],
        required: &[],
    },
    Definition {
        name: "list_unread",
        description: "列出已授权会话的未读消息。只读查询，不会将消息标为已读。",
        fields: WINDOW,
        required: &[],
    },
];

pub fn find(name: &str) -> Option<&'static Definition> {
    ALL.iter().find(|t| t.name == name)
}

impl Definition {
    pub fn describe(&self) -> Tool {
        let mut properties = json!({
            "limit": {"type":"integer", "minimum":1, "maximum":50, "default":20, "description":"每页最多返回的记录数"},
            "before":{"type":"string","pattern":"^[1-9][0-9]{0,18}$","description":"上一页返回的 next_before 字符串，首页省略"}
        });
        for &name in self.fields {
            properties[name] = match name {
                "query" => {
                    json!({"type":"string","minLength":1,"maxLength":256,"description":"字面关键词，最多 256 字"})
                }
                "conversation_id" => {
                    json!({"type":"string","pattern":"^[0-9a-f]{32}$","description":"list_conversations 返回的授权会话标识"})
                }
                "since" => {
                    json!({"type":"integer","minimum":0,"description":"起始时间，含此时刻，UTC Unix 毫秒"})
                }
                "until" => {
                    json!({"type":"integer","minimum":0,"description":"截止时间，不含此时刻，UTC Unix 毫秒"})
                }
                "status" => {
                    json!({"type":"string","enum":STATUS,"description":"按进行中、等待中、已完成或失败筛选"})
                }
                _ => unreachable!(),
            };
        }
        let schema = JsonObject::from_iter([
            ("type".into(), json!("object")),
            ("properties".into(), properties),
            ("additionalProperties".into(), json!(false)),
            ("required".into(), json!(self.required)),
        ]);
        Tool::new(self.name, self.description, schema).with_annotations(
            ToolAnnotations::new()
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(false),
        )
    }

    pub fn valid(&self, args: &JsonObject) -> bool {
        if !self.required.iter().all(|k| args.contains_key(*k)) {
            return false;
        }
        if let (Some(start), Some(end)) = (
            args.get("since").and_then(Value::as_i64),
            args.get("until").and_then(Value::as_i64),
        ) && start >= end
        {
            return false;
        }
        args.iter().all(|(key, value)| match key.as_str() {
            "limit" => value.as_u64().is_some_and(|n| (1..=50).contains(&n)),
            "before" => value.as_str().is_some_and(|s| {
                s.len() <= 19
                    && !s.starts_with('0')
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && s.parse::<i64>().is_ok()
            }),
            field if !self.fields.contains(&field) => false,
            "query" => value.as_str().is_some_and(|s| {
                !s.trim().is_empty() && s.chars().count() <= 256 && !s.contains('\0')
            }),
            "conversation_id" => value.as_str().is_some_and(|s| is_hex(s, 32)),
            "since" | "until" => value.as_i64().is_some_and(|n| n >= 0),
            "status" => value.as_str().is_some_and(|s| STATUS.contains(&s)),
            _ => false,
        })
    }
}
