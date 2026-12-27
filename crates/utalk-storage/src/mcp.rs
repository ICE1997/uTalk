//! Read-only projections for the desktop's MCP broker. Never return a serialized
//! Message, Peer, or Transfer here: each contains private transport or local data.
use super::History;
use serde_json::{Value, json};
use sqlx::{Row, sqlite::SqliteRow};

const INVALID: &str = "查询参数无效";
const UNAVAILABLE: &str = "此会话不可用";
const FAILED: &str = "无法查询本地记录";

// The ordering is the broker's grant table. In particular, restricting a request
// to the second grant must not renumber it to the first one.
const SCOPE: &str = "
WITH scope AS (
    SELECT value AS thread, key+1 AS ordinal FROM json_each(?1)
    WHERE ?2 IS NULL OR key+1=?2
)";

// Apply the cursor AFTER choosing the last visible message. Otherwise paging
// backwards would keep returning older messages from the same conversation.
const CONVERSATIONS: &str = "
SELECT s.ordinal, m.id, m.sent_at,
   (SELECT count(DISTINCT u.unit) FROM incoming_units u
      JOIN messages i ON i.id=u.id
      LEFT JOIN message_context x ON x.id=u.id
      WHERE u.thread=s.thread AND u.id>c.read_through
        AND i.sent_at>=?3 AND i.sent_at<?4 AND coalesce(x.recalled,0)=0) AS unread
FROM scope s JOIN conversations c ON c.thread=s.thread
JOIN messages m ON m.id=(
   SELECT i.id FROM messages i LEFT JOIN message_context x ON x.id=i.id
   WHERE i.thread=s.thread AND i.sent_at>=?3 AND i.sent_at<?4 AND coalesce(x.recalled,0)=0
   ORDER BY i.id DESC LIMIT 1)
WHERE (?5 IS NULL OR m.id<?5)
  AND (?6='' OR instr(lower(json_extract(c.peer_json,'$.nick')),lower(?6))>0)";

const COLUMNS: &str = "
s.ordinal, m.id, m.sent_at, m.status IS NOT NULL AS outgoing,
CASE WHEN m.thread LIKE 'room:%' THEN substr(json_extract(m.details,'$.author.nick'),1,64) END AS author,
CASE WHEN m.data IS NULL THEN 'text'
     WHEN json_extract(m.data,'$.folder') THEN 'folder'
     WHEN json_extract(m.data,'$.file.image') THEN 'image'
     ELSE 'file' END AS kind";

const VISIBLE: &str = "
FROM scope s JOIN message_details m ON m.thread=s.thread
WHERE m.recalled=0 AND m.sent_at>=?3 AND m.sent_at<?4";

// Keep the comparison on the indexed column even when the cursor is omitted.
const UPPER: &str = "coalesce(?5-1,9223372036854775807)";

// Select bounded row IDs per scope using message_order(thread,id). Only then
// join the view that hides promotions and determines the kind of attachment.
const RANGE: &str = "
SELECT i.id FROM messages i LEFT JOIN message_context x ON x.id=i.id
WHERE i.thread=s.thread AND i.sent_at>=?3 AND i.sent_at<?4 AND coalesce(x.recalled,0)=0";

fn timeline(tool: &str) -> String {
    let (ids, order) = match tool {
        "get_conversation_context" => (
            format!(
                "SELECT id FROM ({RANGE} AND i.id<=?5 ORDER BY i.id DESC LIMIT ?7+1)
                 UNION ALL SELECT id FROM ({RANGE} AND i.id>?5 ORDER BY i.id LIMIT ?7)"
            ),
            "ASC",
        ),
        "get_messages" => (
            format!("{RANGE} AND i.id<={UPPER} ORDER BY i.id DESC LIMIT ?7"),
            "DESC LIMIT ?7",
        ),
        _ => (
            format!("{RANGE} AND i.id>?5 ORDER BY i.id LIMIT ?7"),
            "ASC LIMIT ?7",
        ),
    };
    format!(
        "SELECT {COLUMNS},
        CASE WHEN m.data IS NULL THEN substr(m.body,1,2000) END AS text,
        m.data IS NULL AND length(m.body)>2000 AS truncated
        FROM scope s CROSS JOIN message_details m ON m.id IN ({ids})
        ORDER BY m.id {order}"
    )
}

fn mentions() -> String {
    // An @ in the visible text is not a mention. Use the roster's local ID.
    // Legacy history can predate the roster table and uses installation.device.
    format!(
        "SELECT {COLUMNS},
        CASE WHEN m.data IS NULL THEN substr(m.body,1,240) END AS text,
        m.data IS NULL AND length(m.body)>240 AS truncated
        FROM message_context x INDEXED BY mentioned_posts
        CROSS JOIN message_details m ON m.id=x.id
        JOIN scope s ON s.thread=m.thread
        WHERE x.recalled=0 AND x.details IS NOT NULL AND json_valid(x.details)
        AND json_array_length(x.details,'$.mentions')>0
        AND m.thread GLOB 'room:*' AND m.status IS NULL AND m.sent_at>=?3 AND m.sent_at<?4
        AND x.id<={UPPER}
        AND EXISTS(SELECT 1 FROM json_each(x.details,'$.mentions') j
            WHERE j.type='text' AND j.value=coalesce(
                (SELECT json_extract(r.data,'$.me') FROM rooms r WHERE r.id=substr(m.thread,6)),
                (SELECT device FROM installation WHERE singleton=1)))
        ORDER BY x.id DESC LIMIT ?7"
    )
}

fn actions() -> String {
    format!(
        "SELECT {COLUMNS}, a.title, a.due AS due_at,
        CASE WHEN m.data IS NULL THEN substr(m.body,1,240) END AS text,
        m.data IS NULL AND length(m.body)>240 AS truncated
        FROM message_actions a CROSS JOIN message_details m ON m.id=a.id
        JOIN scope s ON s.thread=m.thread
        WHERE m.recalled=0 AND m.sent_at>=?3 AND m.sent_at<?4 AND a.id<={UPPER}
        ORDER BY a.id DESC LIMIT ?7"
    )
}

fn messages(tool: &str, indexed: bool) -> String {
    // The visible body excludes folded promotional suffixes. Attachment bodies
    // contain filenames, so omit them even when matching the search term.
    let length = 240;
    let mut sql = format!(
        "SELECT {COLUMNS},
        CASE WHEN m.data IS NULL THEN substr(m.body,
            max(1,min(length(m.body)-{length}+1,
                      instr(lower(m.body),lower(?6))-min(60,max(0,{length}-length(?6))))),
            {length})
        END AS text,
        m.data IS NULL AND length(m.body)>{length} AS truncated
        {VISIBLE} AND m.id<={UPPER}"
    );
    if tool == "list_unread" {
        sql.push_str(
            " AND m.status IS NULL AND m.id>(
             SELECT read_through FROM conversations WHERE thread=s.thread)",
        );
    }
    if tool == "search_messages" {
        sql.push_str(" AND m.data IS NULL AND instr(lower(m.body),lower(?6))>0");
        if indexed {
            sql.push_str(" AND m.id IN (SELECT rowid FROM message_fts WHERE message_fts MATCH ?8)");
        }
    }
    sql
}

fn transfers(exact: bool, filtered: bool) -> String {
    let predicate = if exact {
        "a.message_id=?5".to_owned()
    } else {
        format!("a.message_id<={UPPER}")
    };
    // Only unfiltered lists can be bounded before expanding group recipients.
    let cap = if !exact && !filtered {
        "ORDER BY a.message_id DESC LIMIT ?7"
    } else {
        ""
    };
    let extra = if exact {
        ",
        coalesce(json_extract(m.data,'$.paused'),0) AS paused,
        coalesce(json_extract(m.data,'$.resumed'),0) AS resumed,
        coalesce(json_extract(m.data,'$.bps'),0) AS bps"
    } else {
        ""
    };
    let fields = if exact {
        ",stage,paused,interrupted,resumed,bps"
    } else {
        ""
    };
    // A group card represents several recipients. The first attachment's stage
    // alone is insufficient and per-member addresses must never leave SQLite.
    // Mirror Transfer::image_sent_without_download for direct sends. Group
    // outcomes come from the per-member journal, including cached images.
    format!(",
    cards AS (
        SELECT {COLUMNS},
            CAST(json_extract(m.data,'$.file.size') AS INTEGER) AS size,
            CAST(json_extract(m.data,'$.done') AS INTEGER) AS done,
            json_extract(m.data,'$.stage') AS stage,
            coalesce(json_extract(m.data,'$.image_acknowledged'),0) AS acknowledged,
            coalesce(json_extract(m.data,'$.interrupted'),0) AS interrupted,
            json_extract(m.data,'$.classic_document') IS NOT NULL AS classic,
            CASE WHEN m.status IS NOT NULL THEN json_extract(m.details,'$.deliveries') END AS deliveries
            {extra}
        FROM attachments a CROSS JOIN message_details m ON m.id=a.message_id
        JOIN scope s ON s.thread=m.thread
        WHERE {predicate} AND m.recalled=0 AND m.sent_at>=?3 AND m.sent_at<?4
        {cap}
    ),
    totals AS (
        SELECT c.*, count(d.key) AS recipients,
            count(*) FILTER(WHERE json_extract(d.value,'$.status')='delivered') AS completed,
            count(*) FILTER(WHERE json_extract(d.value,'$.status')='sent') AS sent,
            count(*) FILTER(WHERE json_extract(d.value,'$.status')='queued') AS queued,
            count(*) FILTER(WHERE json_extract(d.value,'$.status')='pending') AS pending,
            count(*) FILTER(WHERE json_extract(d.value,'$.status') IN ('pending','offline')) AS waiting
        FROM cards c LEFT JOIN json_each(c.deliveries) d GROUP BY c.id
    ),
    summary AS (
        SELECT *, CASE
            WHEN recipients>0 THEN CASE
                WHEN recipients=completed THEN 'completed'
                WHEN recipients=completed+sent THEN 'sent'
                WHEN queued>0 THEN 'active'
                WHEN waiting>0 THEN 'waiting'
                ELSE 'failed' END
            WHEN stage IN ('queued','transferring') THEN 'active'
            WHEN outgoing AND kind='image' AND done=0 AND (acknowledged OR classic)
                AND (stage IN ('waiting','expired') OR (stage='cancelled' AND interrupted)) THEN 'sent'
            WHEN outgoing AND kind='image' AND stage='completed' AND (size<=0 OR done<size) THEN 'failed'
            WHEN stage IN ('completed','waiting') THEN stage
            ELSE 'failed' END AS state
        FROM totals
    )
    SELECT ordinal,id,sent_at,outgoing,author,kind,state,size,done,acknowledged,
           recipients,completed,sent,queued,waiting,
           recipients-completed-sent-queued-waiting AS failed {fields}
    FROM summary
    WHERE ?6='' OR state=?6 OR (?6='waiting' AND waiting>0)
        OR (?6='active' AND ((state='waiting' AND recipients=0) OR pending>0))
        OR (?6='sent' AND sent>0)
        OR (?6='failed' AND recipients>completed+sent+queued+waiting)")
}

fn project(row: &SqliteRow, tool: &str) -> Result<Value, sqlx::Error> {
    let mut item = json!({
        "conversation_id":row.try_get::<i64,_>("ordinal")?.to_string(),
        "message_id":row.try_get::<i64,_>("id")?.to_string(),
        "at":row.try_get::<i64,_>("sent_at")?,
    });
    if tool == "list_conversations" {
        item["unread"] = json!(row.try_get::<i64, _>("unread")?);
        return Ok(item);
    }
    item["direction"] = json!(if row.try_get::<bool, _>("outgoing")? {
        "outgoing"
    } else {
        "incoming"
    });
    item["kind"] = json!(row.try_get::<&str, _>("kind")?);
    if let Some(name) = row.try_get::<Option<&str>, _>("author")?.map(str::trim)
        && !name.is_empty()
        && !name.chars().any(char::is_control)
        && !name.contains(['/', '\\'])
        && name.parse::<std::net::IpAddr>().is_err()
        && name.parse::<std::net::SocketAddr>().is_err()
    {
        item["author"] = json!(name);
    }
    if tool == "list_pending_actions" {
        item["title"] = json!(row.try_get::<&str, _>("title")?);
        item["due_at"] = json!(row.try_get::<Option<i64>, _>("due_at")?);
    }
    if matches!(tool, "list_transfers" | "get_transfer_status") {
        let recipients = row.try_get::<i64, _>("recipients")?;
        item["status"] = json!(row.try_get::<&str, _>("state")?);
        item["size"] = json!(row.try_get::<i64, _>("size")?);
        let image = item["direction"] == "outgoing" && item["kind"] == "image";
        if image {
            item["download_confirmed"] = json!(item["status"] == "completed");
        }
        if recipients == 0 {
            item["done"] = json!(row.try_get::<i64, _>("done")?);
            if image {
                item["image_acknowledged"] = json!(row.try_get::<bool, _>("acknowledged")?);
            }
            if tool == "get_transfer_status" {
                let stage = row.try_get::<&str, _>("stage")?;
                item["stage"] = json!(match stage {
                    "queued" | "waiting" | "transferring" | "completed" | "cancelled"
                    | "rejected" | "failed" | "expired" => stage,
                    _ => "unknown",
                });
                item["paused"] = json!(row.try_get::<bool, _>("paused")?);
                item["interrupted"] = json!(row.try_get::<bool, _>("interrupted")?);
                item["resumed"] = json!(row.try_get::<i64, _>("resumed")?);
                item["bps"] = json!(row.try_get::<i64, _>("bps")?);
            }
        } else {
            item["recipients"] = json!({
                "total":recipients,
                "completed":row.try_get::<i64,_>("completed")?,
                "queued":row.try_get::<i64,_>("queued")?,
                "waiting":row.try_get::<i64,_>("waiting")?,
                "failed":row.try_get::<i64,_>("failed")?,
            });
            let sent = row.try_get::<i64, _>("sent")?;
            if image || sent > 0 {
                item["recipients"]["sent"] = json!(sent);
            }
        }
    } else if let Some(body) = row.try_get::<Option<&str>, _>("text")? {
        item["text"] = json!(body);
        item["truncated"] = json!(row.try_get::<bool, _>("truncated")?);
    }
    Ok(item)
}

fn decimal(value: &Value) -> Result<i64, &'static str> {
    positive(value.as_str().ok_or(INVALID)?)
}

fn positive(s: &str) -> Result<i64, &'static str> {
    if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(INVALID);
    }
    s.parse().map_err(|_| INVALID)
}

impl History {
    /// Only the already-authorized thread keys may be supplied by the broker.
    /// Cursors are exclusive and dates are Unix milliseconds, [since, until).
    pub async fn mcp_query(
        &self,
        keys: &[String],
        tool: &str,
        args: &Value,
        earliest: i64,
    ) -> Result<Value, String> {
        let params = args.as_object().ok_or(INVALID)?;
        let context = tool == "get_conversation_context";
        let lookup = tool == "get_transfer_status";
        let incremental = tool == "get_new_messages";
        let window = matches!(
            tool,
            "get_messages" | "search_messages" | "list_mentions" | "list_unread" | "list_transfers"
        );
        for key in params.keys() {
            let allowed = match key.as_str() {
                "before" => window || matches!(tool, "list_conversations" | "list_pending_actions"),
                "limit" => !context && !lookup,
                "after" => incremental,
                "radius" => context,
                "reference" => context || lookup,
                "query" => matches!(tool, "list_conversations" | "search_messages"),
                "since" | "until" => window,
                "conversation_id" => window || incremental || tool == "list_pending_actions",
                "status" => tool == "list_transfers",
                _ => false,
            };
            if !allowed {
                return Err(INVALID.into());
            }
        }
        let number = |key: &str, default| {
            params.get(key).map_or(Ok(default), |v| {
                v.as_i64().filter(|n| *n >= 0).ok_or(INVALID)
            })
        };
        let limit = number("limit", 20)?;
        let since = number("since", 0)?;
        let until = number("until", i64::MAX)?;
        let radius = number("radius", 5)?;
        let (ordinal, cursor) = if context || lookup {
            let (scope, id) = params
                .get("reference")
                .and_then(Value::as_str)
                .and_then(|s| s.strip_prefix("utalk:"))
                .and_then(|s| s.split_once(':'))
                .ok_or(INVALID)?;
            (Some(positive(scope)?), Some(positive(id)?))
        } else {
            let cursor = if incremental {
                match params.get("after") {
                    Some(v) if v == "latest" => None,
                    None => Some(0),
                    Some(v) if v == "0" => Some(0),
                    Some(v) => Some(decimal(v)?),
                }
            } else {
                params.get("before").map(decimal).transpose()?
            };
            (
                params.get("conversation_id").map(decimal).transpose()?,
                cursor,
            )
        };
        if ordinal.is_some_and(|n| n > keys.len() as i64) {
            return Err(UNAVAILABLE.into());
        }
        if !(1..=50).contains(&limit)
            || !(1..=20).contains(&radius)
            || until <= since
            || (tool == "get_messages" && ordinal.is_none())
        {
            return Err(INVALID.into());
        }
        let keyword = match params.get("query") {
            Some(Value::String(s))
                if s.chars().count() <= 256 && !s.trim().is_empty() && !s.contains('\0') =>
            {
                s.trim()
            }
            None if tool != "search_messages" => "",
            _ => return Err(INVALID.into()),
        };
        let filter = if let Some(status) = params.get("status") {
            status
                .as_str()
                .filter(|v| matches!(*v, "active" | "waiting" | "sent" | "completed" | "failed"))
                .ok_or(INVALID)?
        } else {
            keyword
        };
        let indexed = tool == "search_messages" && self.indexed() && keyword.chars().count() >= 3;
        let keys = serde_json::to_string(keys).map_err(|_| FAILED)?;
        if incremental && cursor.is_none() {
            // One statement, one snapshot. Never reveal the highest global ID
            // or skip the first later message if this scope is currently empty.
            let sql = format!(
                "{SCOPE} SELECT coalesce(max(({RANGE} ORDER BY i.id DESC LIMIT 1)),0) FROM scope s"
            );
            let latest: i64 = sqlx::query_scalar(&sql)
                .bind(keys)
                .bind(ordinal)
                .bind(since.max(earliest))
                .bind(until)
                .fetch_one(&self.0)
                .await
                .map_err(|_| FAILED)?;
            return Ok(json!({"items":[],"next_after":latest.to_string(),"has_more":false}));
        }
        let descending = |sql: String| format!("{sql} ORDER BY id DESC LIMIT ?7");
        let body = match tool {
            "list_conversations" => descending(CONVERSATIONS.to_owned()),
            "search_messages" | "list_unread" => descending(messages(tool, indexed)),
            "list_transfers" | "get_transfer_status" => {
                descending(transfers(lookup, !filter.is_empty()))
            }
            "list_mentions" => mentions(),
            "list_pending_actions" => actions(),
            "get_messages" | "get_new_messages" | "get_conversation_context" => timeline(tool),
            _ => return Err("未知查询工具".into()),
        };
        let sql = format!("{SCOPE} {body}");
        let mut query = sqlx::query(&sql)
            .bind(keys)
            .bind(ordinal)
            .bind(since.max(earliest))
            .bind(until)
            .bind(cursor)
            .bind(filter)
            .bind(if context { radius } else { limit + 1 });
        if indexed {
            query = query.bind(format!("\"{}\"", keyword.replace('"', "\"\"")));
        }
        let rows = query.fetch_all(&self.0).await.map_err(|_| FAILED)?;
        let take = if context { radius * 2 + 1 } else { limit };
        let mut items = rows
            .iter()
            .take(take as usize)
            .map(|r| project(r, tool))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| FAILED)?;
        if context || lookup {
            let target = cursor.ok_or(INVALID)?.to_string();
            let center = items
                .iter_mut()
                .find(|item| item["message_id"] == target)
                .ok_or(UNAVAILABLE)?;
            if context {
                center["is_center"] = json!(true);
            }
            return Ok(json!({"items":items}));
        }
        if incremental {
            let next = items
                .last()
                .map(|i| i["message_id"].clone())
                .unwrap_or_else(|| json!(cursor.unwrap_or_default().to_string()));
            return Ok(json!({"items":items,"next_after":next,"has_more":rows.len()>items.len()}));
        }
        let next = (rows.len() > items.len()).then(|| &items[items.len() - 1]["message_id"]);
        Ok(json!({"items":items,"next_before":next}))
    }
}

#[cfg(test)]
mod tests;
