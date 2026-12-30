//! The closed tool list. Each entry names its argument type, from which both
//! the advertised input schema and the validation are derived.
use crate::args::{self, Arguments, Object};
use serde_json::{Value, json};

pub const WAIT: &str = "wait_for_events";
pub const ATTACHMENT: &str = "send_attachment";
pub const RETRY: &str = "retry_send";
pub const ACTION: &str = "create_action";
pub const WAIT_SEND: &str = "wait_for_send";

/// The groups of `tests/fixtures/mcp-tools.json`, shared with the settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Read,
    /// Reads this client's own send records. Granted together with sending.
    SendHistory,
    Send,
    LocalAction,
}

pub struct Definition {
    pub name: &'static str,
    pub description: &'static str,
    pub category: Category,
    /// Whether a grant without an explicit tool list includes the tool.
    pub default_enabled: bool,
    pub fields: &'static [&'static str],
    pub required: &'static [&'static str],
    properties: fn() -> Object,
    valid: fn(&Object) -> bool,
}

fn accepts<A: Arguments>(args: &Object) -> bool {
    A::parse(args).is_some()
}

const fn tool<A: Arguments>(
    name: &'static str,
    category: Category,
    description: &'static str,
) -> Definition {
    Definition {
        name,
        description,
        category,
        default_enabled: true,
        fields: A::FIELDS,
        required: A::REQUIRED,
        properties: A::properties,
        valid: accepts::<A>,
    }
}

const fn opt_in(mut d: Definition) -> Definition {
    d.default_enabled = false;
    d
}

use Category::*;

pub const ALL: &[Definition] = &[
    tool::<args::Directory>(
        "list_contacts",
        Read,
        "按名称列出已授权的单聊联系人及在线状态。省略 query 可列出全部授权联系人。",
    ),
    tool::<args::Directory>(
        "list_conversations",
        Read,
        "列出已授权的单聊和群聊，获取用于后续查询的 conversation_id。可按名称筛选。",
    ),
    tool::<args::SearchMessages>(
        "search_messages",
        Read,
        "按正文关键词查找已授权且未撤回的消息。可限定单个会话和时间范围。",
    ),
    tool::<args::GetMessages>(
        "get_messages",
        Read,
        "分页读取指定已授权会话的消息，不改变未读计数。可限定时间范围。",
    ),
    tool::<args::GetNewMessages>(
        "get_new_messages",
        Read,
        "按行号递增读取已授权会话的新消息。省略 after 从授权时间窗口起读取，传 latest 获取当前进度。保存 next_after 用于下次增量读取。",
    ),
    tool::<args::Window>(
        "list_mentions",
        Read,
        "分页列出已授权群聊中提及本人的消息。可限定会话和时间范围。",
    ),
    tool::<args::ConversationContext>(
        "get_conversation_context",
        Read,
        "根据消息的完整 reference 读取同一授权会话内的原消息及前后文。",
    ),
    tool::<args::ListTransfers>(
        "list_transfers",
        Read,
        "查询已授权会话的文件和图片传输进度及状态。无法读取文件内容。",
    ),
    tool::<args::ByReference>(
        "get_transfer_status",
        Read,
        "使用附件消息的完整 reference 查询该次传输的进度与状态。无法读取文件内容。",
    ),
    tool::<args::Window>(
        "list_unread",
        Read,
        "列出已授权会话的未读消息。只读查询，不会将消息标为已读。",
    ),
    opt_in(tool::<args::PendingActions>(
        "list_pending_actions",
        Read,
        "分页列出授权范围内尚未完成的本地待办。",
    )),
    opt_in(tool::<args::WaitForEvents>(
        WAIT,
        Read,
        "等待授权范围内的事件或超时。只返回 cursor、events 种类、reset 和 timed_out，不含消息正文。醒来后用 get_new_messages 等查询变化，传回 cursor 继续等待。reset 为 true 时先全面核对进度。",
    )),
    tool::<args::GroupMembers>(
        "list_group_members",
        Read,
        "省略 conversation_id 时列出允许群聊发送或查询成员的授权群聊，含无历史消息的群。指定 conversation_id 时须具备成员查询权限，可获取本群 member_id 用于提及。",
    ),
    tool::<args::Empty>(
        "list_attachment_roots",
        Read,
        "查询附件路径模式。any_file 为 true 时可指定本机文件绝对路径。限定目录时 items 只返回 root_id 和目录名，不提供本机路径或文件列表。",
    ),
    tool::<args::SendMessage>(
        "send_message",
        Send,
        "向授权单聊发送文字。仅在用户明确要求时使用，核对接收者和正文。对方离线但身份可靠时返回 queued，表示等待上线，上线后自动提交一次，切勿重复提交。",
    ),
    tool::<args::SendGroupMessage>(
        "send_group_message",
        Send,
        "立即向授权群聊发送文字，可提及本群成员。仅在用户明确要求时使用，核对群聊、正文和提及对象后调用。",
    ),
    tool::<args::SendReply>(
        "send_reply",
        Send,
        "使用原消息的完整 reference 立即发送引用回复。仅在用户明确要求时使用。单聊需对方在线，群聊可提及成员。",
    ),
    tool::<args::SendAttachment>(
        ATTACHMENT,
        Send,
        "立即向授权单聊或群聊发送一张图片或一个文件，可附说明。单聊需对方在线。只发送用户明确指定的附件，调用前核对接收者与完整路径。any_file 模式省略 root_id，限定目录时必须提供 root_id。",
    ),
    opt_in(tool::<args::CreateAction>(
        ACTION,
        LocalAction,
        "仅在用户明确要求时，依据一条授权消息立即创建本地待办。不会发送消息或执行外部脚本。",
    )),
    tool::<args::SendStatus>(
        "get_send_status",
        SendHistory,
        "按 send_id 查询本客户端的发送状态。queued 表示等待上线，sending 发送中，sent 已发出，delivered 已送达，partial、failed、cancelled、expired 分别为部分成功、失败、取消、过期，unknown 表示 uTalk 重启时结果未确认，请核对、切勿重发，accepted 表示已创建待办。群聊见 deliveries。附件另有 message_reference 和 transfer（status、size、done、progress），message_reference 为 null 表示尚未入库。",
    ),
    tool::<args::WaitForSend>(
        WAIT_SEND,
        SendHistory,
        "等待一条发送有结果或超时，免去反复查询。附件等到接收完成，文字等到送达，群聊等到各成员不再进行中，失败或取消时立即返回。返回同 get_send_status，另有 settled，false 表示超时，可再次等待。",
    ),
    tool::<args::Empty>(
        "list_sends",
        SendHistory,
        "列出本客户端最近 50 条发送和待办记录的标识与状态，不含正文。queued 表示等待上线。",
    ),
    tool::<args::RetrySend>(
        RETRY,
        Send,
        "立即向指定群成员补发原消息或附件。仅在用户明确要求时调用，先用 get_send_status 核对，限原投递失败、离线或中断的成员。不能变更内容或增加接收者。",
    ),
];

pub fn find(name: &str) -> Option<&'static Definition> {
    ALL.iter().find(|t| t.name == name)
}

/// The tool changes state outside the read model.
pub fn writes(name: &str) -> bool {
    find(name).is_some_and(|d| d.writes())
}

/// Read access granted to every client, including migrated legacy grants.
pub fn read_tool(name: &str) -> bool {
    find(name).is_some_and(|d| d.category == Read)
}

impl Definition {
    pub fn read_only(&self) -> bool {
        matches!(self.category, Read | SendHistory)
    }

    pub fn writes(&self) -> bool {
        !self.read_only()
    }

    /// The JSON schema of the arguments object.
    pub fn input_schema(&self) -> Object {
        Object::from_iter([
            ("type".into(), json!("object")),
            ("properties".into(), Value::Object((self.properties)())),
            ("additionalProperties".into(), json!(false)),
            ("required".into(), json!(self.required)),
        ])
    }

    /// Exactly the arguments the schema allows, plus rules spanning fields.
    pub fn valid(&self, args: &Object) -> bool {
        (self.valid)(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn contract() -> Value {
        serde_json::from_str(include_str!("../../../tests/fixtures/mcp-tools.json")).unwrap()
    }

    #[test]
    fn categories_and_defaults_match_the_settings_contract() {
        let policy = contract();
        let mut names = HashSet::new();
        for (group, category) in [
            ("read", Read),
            ("sendHistory", SendHistory),
            ("send", Send),
            ("localAction", LocalAction),
        ] {
            for name in policy[group].as_array().unwrap() {
                let name = name.as_str().unwrap();
                assert!(names.insert(name), "duplicate contract entry {name}");
                let tool = find(name).unwrap_or_else(|| panic!("missing {name}"));
                assert_eq!(tool.category, category, "{name}");
            }
        }
        assert_eq!(names.len(), ALL.len());
        let disabled: HashSet<_> = policy["disabledByDefault"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        for tool in ALL {
            assert_eq!(
                !tool.default_enabled,
                disabled.contains(tool.name),
                "{}",
                tool.name
            );
        }
    }

    /// The schema and the parser are generated from the same type. Check
    /// that every advertised field is accepted and every required one enforced.
    #[test]
    fn schema_and_parser_agree() {
        for tool in ALL {
            let schema = tool.input_schema();
            let properties = schema["properties"].as_object().unwrap();
            let fields: HashSet<_> = properties.keys().map(String::as_str).collect();
            assert_eq!(
                fields,
                tool.fields.iter().copied().collect(),
                "{}",
                tool.name
            );
            for field in tool.required {
                assert!(fields.contains(field), "{}.{field}", tool.name);
            }
            let mut unknown = Object::new();
            unknown.insert("unexpected".into(), json!(1));
            assert!(!tool.valid(&unknown), "{}", tool.name);
            assert_eq!(
                tool.valid(&Object::new()),
                tool.required.is_empty(),
                "{}",
                tool.name
            );
            for (name, field) in properties {
                assert!(field["type"].is_string(), "{}.{name}", tool.name);
            }
        }
    }
}
