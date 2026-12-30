//! Typed tool arguments. Every field type checks itself while it is
//! deserialized and describes its own JSON schema, so the schema advertised to
//! the model and the parser used by both processes come from one definition.
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Object = Map<String, Value>;

const INVALID: &str = "invalid tool argument";
const ID_PATTERN: &str = "^[0-9a-f]{32}$";
const STATUS: [&str; 5] = ["active", "waiting", "completed", "failed", "sent"];
const ATTACHMENT_KINDS: [&str; 2] = ["image", "file"];
const MAX_MENTIONS: usize = 16;
const MAX_RETRY: usize = 128;
const MAX_PATH_CHARS: usize = 512;
const MAX_TEXT: usize = 2000;
const MAX_ACTION_TEXT: usize = 200;
const MAX_QUERY: usize = 256;
pub const CURSOR_LEN: usize = 128;
pub const MIN_WAIT_MS: u64 = 100;
pub const MAX_WAIT_MS: u64 = 20_000;

/// A value with a self-describing JSON schema.
pub trait Field {
    fn schema() -> Value;
}

/// The arguments of one tool.
pub trait Arguments: for<'de> Deserialize<'de> {
    const FIELDS: &'static [&'static str];
    const REQUIRED: &'static [&'static str];
    fn properties() -> Object;
    /// Rules spanning several fields.
    fn consistent(&self) -> bool;

    /// Accept exactly what the schema allows: known fields, no nulls.
    fn parse(args: &Object) -> Option<Self> {
        let parsed: Self = serde_json::from_value(Value::Object(args.clone())).ok()?;
        parsed.consistent().then_some(parsed)
    }
}

/// An optional field may be omitted, but never sent as null.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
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

fn valid_text(s: &str, limit: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= limit && !s.contains('\0')
}

/// The part after the root of a local absolute path: a drive letter on
/// Windows, `/` elsewhere.
fn absolute(path: &str) -> Option<&str> {
    if cfg!(windows) {
        matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
            .then(|| &path[3..])
    } else {
        path.strip_prefix('/')
    }
}

// Check syntax here. The desktop enforces the client's actual grant and validates handles.
fn valid_path(path: &str, scoped: bool) -> bool {
    if path.chars().count() > MAX_PATH_CHARS {
        return false;
    }
    let relative = if scoped {
        path
    } else if let Some(rest) = absolute(path) {
        rest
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

fn now_ms() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i128)
}

macro_rules! text {
    ($(#[$doc:meta])* $name:ident, $check:expr, $schema:tt) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);
        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(s: String) -> Result<Self, Self::Error> {
                let check: fn(&str) -> bool = $check;
                if check(&s) { Ok(Self(s)) } else { Err(INVALID) }
            }
        }
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
            pub fn into_string(self) -> String {
                self.0
            }
        }
        impl Field for $name {
            fn schema() -> Value {
                json!($schema)
            }
        }
    };
}

macro_rules! number {
    ($(#[$doc:meta])* $name:ident, $ty:ty, $from:literal, $check:expr, $schema:tt) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
        #[serde(try_from = $from)]
        pub struct $name(pub $ty);
        impl TryFrom<$ty> for $name {
            type Error = &'static str;
            fn try_from(n: $ty) -> Result<Self, Self::Error> {
                let check: fn($ty) -> bool = $check;
                if check(n) { Ok(Self(n)) } else { Err(INVALID) }
            }
        }
        impl Field for $name {
            fn schema() -> Value {
                json!($schema)
            }
        }
    };
}

number!(Limit, u64, "u64", |n| (1..=50).contains(&n),
    {"type":"integer","minimum":1,"maximum":50,"default":20,"description":"每页最多返回的记录数"});
number!(TimeoutMs, u64, "u64", |ms| (MIN_WAIT_MS..=MAX_WAIT_MS).contains(&ms),
    {"type":"integer","minimum":MIN_WAIT_MS,"maximum":MAX_WAIT_MS,"default":10000,"description":"本次等待的最长毫秒数，超时后可继续等待"});
number!(Radius, u64, "u64", |n| (1..=20).contains(&n),
    {"type":"integer","minimum":1,"maximum":20,"default":5,"description":"原消息之前、之后各取的最大消息数"});
number!(Since, i64, "i64", |n| n >= 0,
    {"type":"integer","minimum":0,"description":"起始时间，含此时刻，UTC Unix 毫秒"});
number!(Until, i64, "i64", |n| n >= 0,
    {"type":"integer","minimum":0,"description":"截止时间，不含此时刻，UTC Unix 毫秒"});
number!(
    /// Checked against the clock when parsed.
    DueAt, i64, "i64", |ms| i128::from(ms) > now_ms(),
    {"type":"integer","minimum":1,"description":"待办截止时间，须为未来的 UTC Unix 毫秒时间戳，无截止时间时省略"});

text!(Before, positive_id,
    {"type":"string","pattern":"^[1-9][0-9]{0,18}$","description":"上一页返回的 next_before 字符串，首页省略"});
text!(
    /// A row cursor of `get_new_messages`.
    After, |s| matches!(s, "latest" | "0") || positive_id(s),
    {"type":"string","pattern":"^(latest|0|[1-9][0-9]{0,18})$","description":"上次 get_new_messages 返回的 next_after 十进制字符串，不含该行。传 latest 从当前进度开始。"});
text!(
    /// An opaque event cursor of `wait_for_events`.
    Cursor, valid_event_cursor,
    {"type":"string","minLength":1,"maxLength":CURSOR_LEN,"description":"上次 wait_for_events 返回的 cursor，原样传回。省略时从现在开始等待。"});
text!(Query, |s| valid_text(s, MAX_QUERY),
    {"type":"string","minLength":1,"maxLength":MAX_QUERY,"description":"字面关键词，最多 256 字"});
text!(ConversationId, |s| is_hex(s, 32),
    {"type":"string","pattern":ID_PATTERN,"description":"list_contacts、list_conversations 或 list_group_members 返回的授权会话标识"});
text!(SendId, |s| is_hex(s, 32),
    {"type":"string","pattern":ID_PATTERN,"description":"首次操作或 list_sends 返回的 send_id"});
text!(RootId, |s| is_hex(s, 32),
    {"type":"string","pattern":ID_PATTERN,"description":"限定目录时必填，使用 list_attachment_roots 返回的目录标识。any_file 模式省略此字段。"});
text!(MemberId, |s| is_hex(s, 32), {"type":"string","pattern":ID_PATTERN});
text!(Status, |s| STATUS.contains(&s),
    {"type":"string","enum":STATUS,"description":"按进行中、等待中、已完成、失败或已发出（未确认下载）筛选"});
text!(Text, |s| valid_text(s, MAX_TEXT),
    {"type":"string","minLength":1,"maxLength":MAX_TEXT,"description":"消息正文或附件说明，最多 2000 字，不能全为空白"});
text!(ActionText, |s| valid_text(s, MAX_ACTION_TEXT),
    {"type":"string","minLength":1,"maxLength":MAX_ACTION_TEXT,"description":"本地待办内容，最多 200 字，不能全为空白"});
text!(Reference, valid_reference,
    {"type":"string","pattern":"^utalk:[0-9a-f]{32}:[1-9][0-9]{0,18}$","description":"单聊或群聊原消息返回的完整 reference 字段"});
text!(
    /// Its syntax depends on `root_id`. See [`SendAttachment::consistent`].
    AttachmentPath, |s| s.chars().count() <= MAX_PATH_CHARS,
    {"type":"string","minLength":1,"maxLength":MAX_PATH_CHARS,"description":"any_file 模式传本机绝对路径，如 Windows 上的 D:/资料/样例.pdf 或 macOS 上的 /Users/me/样例.pdf。指定 root_id 时只能传该目录内的相对路径。不可使用网络路径、链接、凭据文件或 . 和 .. 路径段。"});
text!(Kind, |s| ATTACHMENT_KINDS.contains(&s),
    {"type":"string","enum":ATTACHMENT_KINDS,"description":"image 表示图片，file 表示文件"});
text!(RequestId, |s| (1..=64).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
    {"type":"string","pattern":"^[A-Za-z0-9_-]{1,64}$","description":"本次请求的唯一标识。重试同一请求时请原样复用。"});

impl Kind {
    pub fn image(&self) -> bool {
        self.0 == "image"
    }
}

fn unique(ids: &[MemberId]) -> bool {
    ids.iter().enumerate().all(|(i, id)| !ids[..i].contains(id))
}

macro_rules! members {
    ($(#[$doc:meta])* $name:ident, $range:expr, $schema:tt) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
        #[serde(try_from = "Vec<MemberId>")]
        pub struct $name(Vec<MemberId>);
        impl TryFrom<Vec<MemberId>> for $name {
            type Error = &'static str;
            fn try_from(ids: Vec<MemberId>) -> Result<Self, Self::Error> {
                if $range.contains(&ids.len()) && unique(&ids) { Ok(Self(ids)) } else { Err(INVALID) }
            }
        }
        impl $name {
            pub fn into_strings(self) -> Vec<String> {
                self.0.into_iter().map(MemberId::into_string).collect()
            }
        }
        impl Field for $name {
            fn schema() -> Value {
                json!($schema)
            }
        }
    };
}

members!(Mentions, 0..=MAX_MENTIONS,
    {"type":"array","items":{"type":"string","pattern":ID_PATTERN},"maxItems":MAX_MENTIONS,"uniqueItems":true,"description":"仅群聊可用。填写 list_group_members 返回的本群 member_id，最多 16 个，不可重复。"});
members!(Members, 1..=MAX_RETRY,
    {"type":"array","items":{"type":"string","pattern":ID_PATTERN},"minItems":1,"maxItems":MAX_RETRY,"uniqueItems":true,"description":"get_send_status 返回的 deliveries 中要补发的原 member_id，限失败、离线或中断的成员，不能重复。"});

fn ordered(since: Option<Since>, until: Option<Until>) -> bool {
    !matches!((since, until), (Some(Since(s)), Some(Until(u))) if s >= u)
}

macro_rules! arguments {
    ($(#[$doc:meta])* $name:ident {
        required: [$($req:ident : $rty:ty),* $(,)?],
        optional: [$($opt:ident : $oty:ty),* $(,)?] $(,)?
        $(check: $check:expr $(,)?)?
    }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(pub $req: $rty,)*
            $(#[serde(default, deserialize_with = "present")] pub $opt: Option<$oty>,)*
        }
        impl Arguments for $name {
            const FIELDS: &'static [&'static str] = &[$(stringify!($req),)* $(stringify!($opt),)*];
            const REQUIRED: &'static [&'static str] = &[$(stringify!($req),)*];
            #[allow(unused_mut)]
            fn properties() -> Object {
                let mut map = Object::new();
                $(map.insert(stringify!($req).to_owned(), <$rty as Field>::schema());)*
                $(map.insert(stringify!($opt).to_owned(), <$oty as Field>::schema());)*
                map
            }
            #[allow(unreachable_code, unused_variables)]
            fn consistent(&self) -> bool {
                let args = self;
                $(return ($check)(args);)?
                true
            }
        }
    };
}

arguments!(
    /// `list_contacts` and `list_conversations`.
    Directory { required: [], optional: [query: Query, limit: Limit, before: Before] }
);
arguments!(SearchMessages {
    required: [query: Query],
    optional: [conversation_id: ConversationId, since: Since, until: Until, limit: Limit, before: Before],
    check: |a: &Self| ordered(a.since, a.until),
});
arguments!(GetMessages {
    required: [conversation_id: ConversationId],
    optional: [since: Since, until: Until, limit: Limit, before: Before],
    check: |a: &Self| ordered(a.since, a.until),
});
arguments!(GetNewMessages {
    required: [],
    optional: [conversation_id: ConversationId, after: After, limit: Limit],
});
arguments!(
    /// `list_mentions` and `list_unread`.
    Window {
        required: [],
        optional: [conversation_id: ConversationId, since: Since, until: Until, limit: Limit, before: Before],
        check: |a: &Self| ordered(a.since, a.until),
    }
);
arguments!(ConversationContext { required: [reference: Reference], optional: [radius: Radius] });
arguments!(ListTransfers {
    required: [],
    optional: [conversation_id: ConversationId, since: Since, until: Until, status: Status, limit: Limit, before: Before],
    check: |a: &Self| ordered(a.since, a.until),
});
arguments!(
    /// `get_transfer_status`.
    ByReference { required: [reference: Reference], optional: [] }
);
arguments!(PendingActions {
    required: [],
    optional: [conversation_id: ConversationId, before: Before, limit: Limit],
});
arguments!(WaitForEvents { required: [], optional: [after: Cursor, timeout_ms: TimeoutMs] });
arguments!(GroupMembers { required: [], optional: [conversation_id: ConversationId] });
arguments!(
    /// `list_attachment_roots` and `list_sends`.
    Empty {
        required: [],
        optional: []
    }
);
arguments!(SendMessage {
    required: [conversation_id: ConversationId, text: Text],
    optional: [request_id: RequestId],
});
arguments!(SendGroupMessage {
    required: [conversation_id: ConversationId, text: Text],
    optional: [mentions: Mentions, request_id: RequestId],
});
arguments!(SendReply {
    required: [reference: Reference, text: Text],
    optional: [mentions: Mentions, request_id: RequestId],
});
arguments!(SendAttachment {
    required: [conversation_id: ConversationId, path: AttachmentPath, kind: Kind],
    optional: [root_id: RootId, text: Text, request_id: RequestId],
    check: |a: &Self| valid_path(a.path.as_str(), a.root_id.is_some()),
});
arguments!(CreateAction {
    required: [reference: Reference, text: ActionText],
    optional: [due_at: DueAt, request_id: RequestId],
});
arguments!(SendStatus { required: [send_id: SendId], optional: [] });
arguments!(WaitForSend { required: [send_id: SendId], optional: [timeout_ms: TimeoutMs] });
arguments!(RetrySend { required: [send_id: SendId, members: Members], optional: [] });

#[cfg(test)]
mod tests {
    use super::*;

    fn object(v: Value) -> Object {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn optional_fields_reject_null_and_unknown_fields() {
        assert!(Directory::parse(&object(json!({}))).is_some());
        assert!(Directory::parse(&object(json!({"limit":null}))).is_none());
        assert!(Directory::parse(&object(json!({"other":1}))).is_none());
        assert!(Directory::parse(&object(json!({"limit":5.0}))).is_none());
        assert!(Directory::parse(&object(json!({"limit":50,"before":"7"}))).is_some());
        assert!(Directory::parse(&object(json!({"before":"07"}))).is_none());
    }

    #[test]
    fn cross_field_rules() {
        let id = "a".repeat(32);
        assert!(
            GetMessages::parse(&object(json!({"conversation_id":id,"since":2,"until":2})))
                .is_none()
        );
        assert!(
            GetMessages::parse(&object(json!({"conversation_id":id,"since":1,"until":2})))
                .is_some()
        );
        let attach = |extra: Value| {
            let mut args = object(json!({"conversation_id":id,"kind":"file"}));
            args.extend(object(extra));
            SendAttachment::parse(&args).is_some()
        };
        let absolute = if cfg!(windows) {
            "D:/资料/a.pdf"
        } else {
            "/资料/a.pdf"
        };
        assert!(attach(json!({"path":absolute})));
        assert!(!attach(json!({"path":"资料/a.pdf"})));
        assert!(attach(json!({"path":"资料/a.pdf","root_id":id})));
        assert!(!attach(json!({"path":"资料/../a.pdf","root_id":id})));
        let members =
            |list: Value| RetrySend::parse(&object(json!({"send_id":id,"members":list}))).is_some();
        assert!(members(json!([id])));
        assert!(!members(json!([])));
        assert!(!members(json!([id, id])));
    }
}
