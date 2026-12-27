//! A closed tool list. Every field is both advertised to the model and checked before IPC.
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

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
    effect: Effect,
}

#[derive(Clone, Copy, PartialEq)]
enum Effect {
    Read,
    LocalAction,
    Send,
}

const DIRECTORY: &[&str] = &["query", "limit", "before"];
const WINDOW: &[&str] = &["conversation_id", "since", "until", "limit", "before"];
const STATUS: [&str; 5] = ["active", "waiting", "completed", "failed", "sent"];
const ATTACHMENT_KINDS: [&str; 2] = ["image", "file"];
const MAX_MENTIONS: usize = 16;
const MAX_RETRY: usize = 128;
const MAX_PATH_CHARS: usize = 512;
const ID_PATTERN: &str = "^[0-9a-f]{32}$";
const ACTION: &str = "create_action";
pub const WAIT: &str = "wait_for_events";
const CURSOR_LEN: usize = 128;
const MIN_WAIT_MS: u64 = 100;
const MAX_WAIT_MS: u64 = 20_000;

pub const ALL: &[Definition] = &[
    Definition {
        name: "list_contacts",
        description: "按名称列出已授权的单聊联系人及在线状态。省略 query 可列出全部授权联系人。",
        fields: DIRECTORY,
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "list_conversations",
        description: "列出已授权的单聊和群聊，获取用于后续查询的 conversation_id。可按名称筛选。",
        fields: DIRECTORY,
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "search_messages",
        description: "按正文关键词查找已授权且未撤回的消息。可限定单个会话和时间范围。",
        fields: &[
            "query",
            "conversation_id",
            "since",
            "until",
            "limit",
            "before",
        ],
        required: &["query"],
        effect: Effect::Read,
    },
    Definition {
        name: "get_messages",
        description: "分页读取指定已授权会话的消息，不改变未读计数。可限定时间范围。",
        fields: WINDOW,
        required: &["conversation_id"],
        effect: Effect::Read,
    },
    Definition {
        name: "get_new_messages",
        description: "按行号递增读取已授权会话的新消息。省略 after 从授权时间窗口起读取，传 latest 获取当前进度。保存 next_after 用于下次增量读取。",
        fields: &["conversation_id", "after", "limit"],
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "list_mentions",
        description: "分页列出已授权群聊中提及本人的消息。可限定会话和时间范围。",
        fields: WINDOW,
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "get_conversation_context",
        description: "根据消息的完整 reference 读取同一授权会话内的原消息及前后文。",
        fields: &["reference", "radius"],
        required: &["reference"],
        effect: Effect::Read,
    },
    Definition {
        name: "list_transfers",
        description: "查询已授权会话的文件和图片传输进度及状态。无法读取文件内容。",
        fields: &[
            "conversation_id",
            "since",
            "until",
            "status",
            "limit",
            "before",
        ],
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "get_transfer_status",
        description: "使用附件消息的完整 reference 查询该次传输的进度与状态。无法读取文件内容。",
        fields: &["reference"],
        required: &["reference"],
        effect: Effect::Read,
    },
    Definition {
        name: "list_unread",
        description: "列出已授权会话的未读消息。只读查询，不会将消息标为已读。",
        fields: WINDOW,
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "list_pending_actions",
        description: "分页列出授权范围内尚未完成的本地待办。",
        fields: &["conversation_id", "before", "limit"],
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: WAIT,
        description: "等待授权范围内的事件或超时。只返回 cursor、events 种类、reset 和 timed_out，不含消息正文。醒来后用 get_new_messages 等查询变化，传回 cursor 继续等待。",
        fields: &["after", "timeout_ms"],
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "list_group_members",
        description: "省略 conversation_id 时列出允许群聊发送或查询成员的授权群聊，含无历史消息的群。指定 conversation_id 时须具备成员查询权限，可获取本群 member_id 用于提及。",
        fields: &["conversation_id"],
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "list_attachment_roots",
        description: "查询附件路径模式。any_file 为 true 时可指定本机文件绝对路径。限定目录时 items 只返回 root_id 和目录名，不提供本机路径或文件列表。",
        fields: &[],
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "send_message",
        description: "向授权单聊发送文字。仅在用户明确要求时使用，核对接收者和正文。已知可靠身份的离线联系人可排队，queued 表示等待上线，尚未发出。请保留 send_id 查询状态，不要重复提交。对方上线且身份匹配时自动提交一次。本次 uTalk 运行期间最多等待 24 小时，退出、撤销或变更授权会取消等待。",
        fields: &["conversation_id", "text", "request_id"],
        required: &["conversation_id", "text"],
        effect: Effect::Send,
    },
    Definition {
        name: "send_group_message",
        description: "立即向授权群聊发送文字，可提及本群成员。仅在用户明确要求时使用，核对群聊、正文和提及对象后调用。",
        fields: &["conversation_id", "text", "mentions", "request_id"],
        required: &["conversation_id", "text"],
        effect: Effect::Send,
    },
    Definition {
        name: "send_reply",
        description: "使用原消息的完整 reference 立即发送引用回复。仅在用户明确要求时使用。单聊需对方在线，群聊可提及成员。",
        fields: &["reference", "text", "mentions", "request_id"],
        required: &["reference", "text"],
        effect: Effect::Send,
    },
    Definition {
        name: "send_attachment",
        description: "立即向授权单聊或群聊发送一张图片或一个文件，可附说明。单聊需对方在线。只发送用户明确指定的附件，调用前核对接收者与完整路径。any_file 模式省略 root_id，限定目录时必须提供 root_id。",
        fields: &[
            "conversation_id",
            "root_id",
            "path",
            "kind",
            "text",
            "request_id",
        ],
        required: &["conversation_id", "path", "kind"],
        effect: Effect::Send,
    },
    Definition {
        name: ACTION,
        description: "仅在用户明确要求时，依据一条授权消息立即创建本地待办。不会发送消息或执行脚本。",
        fields: &["reference", "text", "due_at", "request_id"],
        required: &["reference", "text"],
        effect: Effect::LocalAction,
    },
    Definition {
        name: "get_send_status",
        description: "根据 send_id 查询本客户端的操作状态。queued 表示等待上线，尚未发出，请勿重复发送。sending 表示发送中，sent 表示已发出，只有 delivered 表示已送达。cancelled 和 expired 表示取消和过期。accepted 表示已创建本地待办。群聊可查看 deliveries 中各成员的投递状态。",
        fields: &["send_id"],
        required: &["send_id"],
        effect: Effect::Read,
    },
    Definition {
        name: "list_sends",
        description: "列出本客户端最近 50 条发送及创建待办记录的标识和状态信息，不返回正文。queued 表示等待上线，可用 send_id 查询后续状态。",
        fields: &[],
        required: &[],
        effect: Effect::Read,
    },
    Definition {
        name: "retry_send",
        description: "立即向指定群成员补发原消息或附件。仅在用户明确要求时调用，先用 get_send_status 核对，限原投递失败、离线或中断的成员。不能变更内容或增加接收者。",
        fields: &["send_id", "members"],
        required: &["send_id", "members"],
        effect: Effect::Send,
    },
];

pub fn find(name: &str) -> Option<&'static Definition> {
    ALL.iter().find(|t| t.name == name)
}

pub fn writes(name: &str) -> bool {
    find(name).is_some_and(|d| d.effect != Effect::Read)
}

#[test]
fn published_tool_effects_match_the_desktop_contract() {
    let policy: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/mcp-tools.json")).unwrap();
    let mut names = std::collections::HashSet::new();
    for (kind, effect) in [
        ("read", Effect::Read),
        ("sendHistory", Effect::Read),
        ("send", Effect::Send),
        ("localAction", Effect::LocalAction),
    ] {
        for name in policy[kind].as_array().unwrap() {
            let name = name.as_str().unwrap();
            assert!(names.insert(name), "duplicate contract entry {name}");
            let tool = find(name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(tool.effect == effect, "{name}");
            assert_eq!(writes(name), effect != Effect::Read, "{name}");
            let published = serde_json::to_value(tool.describe()).unwrap();
            assert_eq!(
                published["annotations"]["readOnlyHint"],
                effect == Effect::Read,
                "{name}"
            );
            assert_eq!(
                published["annotations"]["destructiveHint"],
                effect == Effect::Send,
                "{name}"
            );
        }
    }
    assert_eq!(names.len(), ALL.len());
}

fn positive_id(s: &str) -> bool {
    s.len() <= 19
        && !s.starts_with('0')
        && s.bytes().all(|b| b.is_ascii_digit())
        && s.parse::<i64>().is_ok()
}

fn valid_reference(s: &str) -> bool {
    s.strip_prefix("utalk:")
        .and_then(|r| r.split_once(':'))
        .is_some_and(|(scope, id)| is_hex(scope, 32) && positive_id(id))
}

pub fn valid_event_cursor(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= CURSOR_LEN && !s.chars().any(char::is_control)
}

fn valid_members(members: &[Value], limit: usize) -> bool {
    members.len() <= limit
        && members.iter().enumerate().all(|(i, member)| {
            member.as_str().is_some_and(|s| is_hex(s, 32)) && !members[..i].contains(member)
        })
}

// Check syntax here. The desktop enforces the client's actual grant and validates handles.
fn valid_path(path: &str, scoped: bool) -> bool {
    if path.chars().count() > MAX_PATH_CHARS {
        return false;
    }
    let relative = if scoped {
        path
    } else if matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
    {
        &path[3..]
    } else {
        return false;
    };
    relative.split(['/', '\\']).all(|part| {
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part.contains([':', '*', '?', '"', '<', '>', '|'])
            && !part.chars().any(char::is_control)
    })
}

impl Definition {
    fn text_limit(&self) -> usize {
        if self.name == ACTION { 200 } else { 2000 }
    }

    pub fn describe(&self) -> Tool {
        let mut properties = json!({});
        for &name in self.fields {
            properties[name] = match name {
                "limit" => {
                    json!({"type":"integer","minimum":1,"maximum":50,"default":20,"description":"每页最多返回的记录数"})
                }
                "before" => {
                    json!({"type":"string","pattern":"^[1-9][0-9]{0,18}$","description":"上一页返回的 next_before 字符串，首页省略"})
                }
                "after" if self.name == WAIT => {
                    json!({"type":"string","minLength":1,"maxLength":CURSOR_LEN,"description":"上次 wait_for_events 返回的 cursor，原样传回。省略时从现在开始等待。"})
                }
                "after" => {
                    json!({"type":"string","pattern":"^(latest|0|[1-9][0-9]{0,18})$","description":"上次 get_new_messages 返回的 next_after 十进制字符串，不含该行。传 latest 从当前进度开始。"})
                }
                "timeout_ms" => {
                    json!({"type":"integer","minimum":MIN_WAIT_MS,"maximum":MAX_WAIT_MS,"default":10000,"description":"本次等待的最长毫秒数，超时后可继续等待"})
                }
                "radius" => {
                    json!({"type":"integer","minimum":1,"maximum":20,"default":5,"description":"原消息之前、之后各取的最大消息数"})
                }
                "query" => {
                    json!({"type":"string","minLength":1,"maxLength":256,"description":"字面关键词，最多 256 字"})
                }
                "conversation_id" => {
                    json!({"type":"string","pattern":ID_PATTERN,"description":"list_contacts、list_conversations 或 list_group_members 返回的授权会话标识"})
                }
                "since" => {
                    json!({"type":"integer","minimum":0,"description":"起始时间，含此时刻，UTC Unix 毫秒"})
                }
                "until" => {
                    json!({"type":"integer","minimum":0,"description":"截止时间，不含此时刻，UTC Unix 毫秒"})
                }
                "status" => {
                    json!({"type":"string","enum":STATUS,"description":"按进行中、等待中、已完成、失败或已发出（未确认下载）筛选"})
                }
                "text" => {
                    let description = if self.name == ACTION {
                        "本地待办内容，最多 200 字，不能全为空白"
                    } else {
                        "消息正文或附件说明，最多 2000 字，不能全为空白"
                    };
                    json!({"type":"string","minLength":1,"maxLength":self.text_limit(),"description":description})
                }
                "due_at" => {
                    json!({"type":"integer","minimum":1,"description":"待办截止时间，须为未来的 UTC Unix 毫秒时间戳，无截止时间时省略"})
                }
                "reference" => {
                    json!({"type":"string","pattern":"^utalk:[0-9a-f]{32}:[1-9][0-9]{0,18}$","description":"单聊或群聊原消息返回的完整 reference 字段"})
                }
                "mentions" => {
                    json!({"type":"array","items":{"type":"string","pattern":ID_PATTERN},"maxItems":MAX_MENTIONS,"uniqueItems":true,"description":"仅群聊可用。填写 list_group_members 返回的本群 member_id，最多 16 个，不可重复。"})
                }
                "members" => {
                    json!({"type":"array","items":{"type":"string","pattern":ID_PATTERN},"minItems":1,"maxItems":MAX_RETRY,"uniqueItems":true,"description":"get_send_status 返回的 deliveries 中要补发的原 member_id，限失败、离线或中断的成员，不能重复。"})
                }
                "root_id" => {
                    json!({"type":"string","pattern":ID_PATTERN,"description":"限定目录时必填，使用 list_attachment_roots 返回的目录标识。any_file 模式省略此字段。"})
                }
                "path" => {
                    json!({"type":"string","minLength":1,"maxLength":MAX_PATH_CHARS,"description":"any_file 模式传本机绝对路径，如 D:/资料/样例.pdf。指定 root_id 时只能传该目录内的相对路径。不可使用网络路径、链接、凭据文件或 . 和 .. 路径段。"})
                }
                "kind" => {
                    json!({"type":"string","enum":ATTACHMENT_KINDS,"description":"image 表示图片，file 表示文件"})
                }
                "request_id" => {
                    json!({"type":"string","pattern":"^[A-Za-z0-9_-]{1,64}$","description":"本次请求的唯一标识。重试同一请求时请原样复用。"})
                }
                "send_id" => {
                    json!({"type":"string","pattern":ID_PATTERN,"description":"首次操作或 list_sends 返回的 send_id"})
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
                .read_only(self.effect == Effect::Read)
                // Sending immediately discloses content to another device.
                // request_id is optional, so a repeated call can send twice.
                .destructive(self.effect == Effect::Send)
                .idempotent(self.effect == Effect::Read)
                .open_world(self.effect == Effect::Send),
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
            field if !self.fields.contains(&field) => false,
            "limit" => value.as_u64().is_some_and(|n| (1..=50).contains(&n)),
            "before" => value.as_str().is_some_and(positive_id),
            "after" if self.name == WAIT => value.as_str().is_some_and(valid_event_cursor),
            "after" => value
                .as_str()
                .is_some_and(|s| matches!(s, "latest" | "0") || positive_id(s)),
            "timeout_ms" => value
                .as_u64()
                .is_some_and(|ms| (MIN_WAIT_MS..=MAX_WAIT_MS).contains(&ms)),
            "radius" => value.as_u64().is_some_and(|n| (1..=20).contains(&n)),
            "query" => value.as_str().is_some_and(|s| {
                !s.trim().is_empty() && s.chars().count() <= 256 && !s.contains('\0')
            }),
            "conversation_id" | "send_id" | "root_id" => {
                value.as_str().is_some_and(|s| is_hex(s, 32))
            }
            "reference" => value.as_str().is_some_and(valid_reference),
            "mentions" => value
                .as_array()
                .is_some_and(|a| valid_members(a, MAX_MENTIONS)),
            "members" => value
                .as_array()
                .is_some_and(|a| !a.is_empty() && valid_members(a, MAX_RETRY)),
            "path" => value
                .as_str()
                .is_some_and(|p| valid_path(p, args.contains_key("root_id"))),
            "kind" => value
                .as_str()
                .is_some_and(|s| ATTACHMENT_KINDS.contains(&s)),
            "request_id" => value.as_str().is_some_and(|s| {
                (1..=64).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            }),
            "text" => value.as_str().is_some_and(|s| {
                !s.trim().is_empty() && s.chars().count() <= self.text_limit() && !s.contains('\0')
            }),
            "due_at" => value.as_i64().is_some_and(|ms| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .is_ok_and(|now| i128::from(ms) > now.as_millis() as i128)
            }),
            "since" | "until" => value.as_i64().is_some_and(|n| n >= 0),
            "status" => value.as_str().is_some_and(|s| STATUS.contains(&s)),
            _ => false,
        })
    }
}
