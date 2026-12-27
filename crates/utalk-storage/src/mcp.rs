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
WHERE m.recalled=0 AND m.sent_at>=?3 AND m.sent_at<?4 AND (?5 IS NULL OR m.id<?5)";

fn messages(tool: &str, indexed: bool) -> String {
    // The visible body excludes folded promotional suffixes. Attachment bodies
    // contain filenames, so omit them even when matching the search term.
    let length = if tool == "get_messages" { 2000 } else { 240 };
    let mut sql = format!(
        "SELECT {COLUMNS},
        CASE WHEN m.data IS NULL THEN substr(m.body,
            max(1,min(length(m.body)-{length}+1,
                      instr(lower(m.body),lower(?6))-min(60,max(0,{length}-length(?6))))),
            {length})
        END AS text,
        m.data IS NULL AND length(m.body)>{length} AS truncated
        {VISIBLE}"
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

fn transfers() -> String {
    // A group card represents several recipients. The first attachment's stage
    // alone is insufficient and per-member addresses must never leave SQLite.
    format!(",
    cards AS (
        SELECT {COLUMNS},
            CAST(json_extract(m.data,'$.file.size') AS INTEGER) AS size,
            CAST(json_extract(m.data,'$.done') AS INTEGER) AS done,
            json_extract(m.data,'$.stage') AS stage,
            CASE WHEN m.status IS NOT NULL THEN json_extract(m.details,'$.deliveries') END AS deliveries
        {VISIBLE} AND m.data IS NOT NULL
    ),
    totals AS (
        SELECT c.*, count(d.key) AS recipients,
            count(*) FILTER(WHERE json_extract(d.value,'$.status') IN ('delivered','sent')) AS completed,
            count(*) FILTER(WHERE json_extract(d.value,'$.status')='queued') AS queued,
            count(*) FILTER(WHERE json_extract(d.value,'$.status')='pending') AS pending,
            count(*) FILTER(WHERE json_extract(d.value,'$.status') IN ('pending','offline')) AS waiting
        FROM cards c LEFT JOIN json_each(c.deliveries) d GROUP BY c.id
    ),
    summary AS (
        SELECT *, CASE
            WHEN recipients>0 THEN CASE
                WHEN recipients=completed THEN 'completed'
                WHEN queued>0 THEN 'active'
                WHEN waiting>0 THEN 'waiting'
                ELSE 'failed' END
            WHEN stage IN ('queued','transferring') THEN 'active'
            WHEN stage IN ('completed','waiting') THEN stage
            ELSE 'failed' END AS state
        FROM totals
    )
    SELECT ordinal,id,sent_at,outgoing,author,kind,state,size,done,recipients,completed,queued,waiting,
           recipients-completed-queued-waiting AS failed
    FROM summary
    WHERE ?6='' OR state=?6 OR (?6='waiting' AND waiting>0)
        OR (?6='active' AND ((stage='waiting' AND recipients=0) OR pending>0))
        OR (?6='failed' AND recipients>completed+queued+waiting)")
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
    if tool == "list_transfers" {
        let recipients = row.try_get::<i64, _>("recipients")?;
        item["status"] = json!(row.try_get::<&str, _>("state")?);
        item["size"] = json!(row.try_get::<i64, _>("size")?);
        if recipients == 0 {
            item["done"] = json!(row.try_get::<i64, _>("done")?);
        } else {
            item["recipients"] = json!({
                "total":recipients,
                "completed":row.try_get::<i64,_>("completed")?,
                "queued":row.try_get::<i64,_>("queued")?,
                "waiting":row.try_get::<i64,_>("waiting")?,
                "failed":row.try_get::<i64,_>("failed")?,
            });
        }
    } else if let Some(body) = row.try_get::<Option<&str>, _>("text")? {
        item["text"] = json!(body);
        item["truncated"] = json!(row.try_get::<bool, _>("truncated")?);
    }
    Ok(item)
}

fn decimal(value: &Value) -> Result<i64, &'static str> {
    let s = value.as_str().ok_or(INVALID)?;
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
        for key in params.keys() {
            let allowed = match key.as_str() {
                "before" | "limit" => true,
                "query" => matches!(tool, "list_conversations" | "search_messages"),
                "since" | "until" | "conversation_id" => tool != "list_conversations",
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
        let before = params.get("before").map(decimal).transpose()?;
        let ordinal = params.get("conversation_id").map(decimal).transpose()?;
        if ordinal.is_some_and(|n| n > keys.len() as i64) {
            return Err(UNAVAILABLE.into());
        }
        if !(1..=50).contains(&limit)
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
                .filter(|v| matches!(*v, "active" | "waiting" | "completed" | "failed"))
                .ok_or(INVALID)?
        } else {
            keyword
        };
        let indexed = tool == "search_messages" && self.indexed() && keyword.chars().count() >= 3;
        let body = match tool {
            "list_conversations" => CONVERSATIONS.to_owned(),
            "get_messages" | "search_messages" | "list_unread" => messages(tool, indexed),
            "list_transfers" => transfers(),
            _ => return Err("未知查询工具".into()),
        };
        let sql = format!("{SCOPE} {body} ORDER BY id DESC LIMIT ?7");
        let mut query = sqlx::query(&sql)
            .bind(serde_json::to_string(keys).map_err(|_| FAILED)?)
            .bind(ordinal)
            .bind(since.max(earliest))
            .bind(until)
            .bind(before)
            .bind(filter)
            .bind(limit + 1);
        if indexed {
            query = query.bind(format!("\"{}\"", keyword.replace('"', "\"\"")));
        }
        let rows = query.fetch_all(&self.0).await.map_err(|_| FAILED)?;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(|r| project(r, tool))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| FAILED)?;
        let next = (rows.len() > items.len()).then(|| &items[items.len() - 1]["message_id"]);
        Ok(json!({"items":items,"next_before":next}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECT: &str = "192.0.2.10:2425";
    const ROOM: &str = "room:internal";
    fn grants() -> Vec<String> {
        vec![DIRECT.into(), ROOM.into()]
    }

    async fn db() -> (tempfile::TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("temp.sqlite3"))
            .await
            .unwrap();
        sqlx::raw_sql(r#"
            INSERT INTO conversations(thread,peer_json,read_through) VALUES
            ('192.0.2.10:2425','{"nick":"小李","host":"hidden"}',2),
            ('room:internal','{"nick":"项目进度群"}',0),
            ('other','{"nick":"范围外"}',0);
            INSERT INTO messages(id,thread,packet,body,sent_at,status) VALUES
            (1,'192.0.2.10:2425','raw','项目进度早期',99,null),
            (2,'192.0.2.10:2425','raw','项目进度a',100,null),
            (3,'room:internal','raw','项目进度历史',50,null),
            (4,'192.0.2.10:2425','raw','项目进度B隐藏广告',120,null),
            (5,'room:internal','raw','项目进度C',150,'delivered'),
            (6,'192.0.2.10:2425','raw','项目进度D',150,null),
            (7,'room:internal','raw','项目进度撤回',160,null),
            (8,'other','raw','项目进度未授权',165,null),
            (9,'other','raw','项目进度未授权',166,null);
            INSERT INTO nwt_promotion VALUES(4,5);
            INSERT INTO message_context(id,device,details,recalled) VALUES
            (4,'nwt:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',null,0),
            (5,'device','{"author":{"nick":"小张","id":"hidden"},"reply":{"excerpt":"隐藏引用"}}',0),
            (6,'nwt:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:t2',null,0),
            (7,'hidden',null,1);
        "#).execute(&db.0).await.unwrap();
        (dir, db)
    }
    async fn query(db: &History, name: &str, args: Value) -> Value {
        let page = db.mcp_query(&grants(), name, &args, 100).await.unwrap();
        for secret in [
            DIRECT,
            ROOM,
            "raw",
            "hidden",
            "隐藏",
            "撤回",
            "未授权",
            "早期",
            "历史",
            "device",
            "bbbbbb",
            "机密",
        ] {
            assert!(!page.to_string().contains(secret), "{name} leaked {secret}");
        }
        page
    }

    #[tokio::test]
    async fn conversations_filter_before_paging_and_never_mark_read() {
        let (_dir, db) = db().await;
        let first = query(&db, "list_conversations", json!({"limit":1})).await;
        assert_eq!(
            first,
            json!({"items":[{"conversation_id":"1","message_id":"6","at":150,"unread":1}],"next_before":"6"})
        );
        let second = query(
            &db,
            "list_conversations",
            json!({"limit":1,"before":first["next_before"]}),
        )
        .await;
        assert_eq!(
            second,
            json!({"items":[{"conversation_id":"2","message_id":"5","at":150,"unread":0}],"next_before":null})
        );
        assert_eq!(
            query(&db, "list_conversations", json!({"query":"群"})).await,
            second
        );

        let unread = query(&db, "list_unread", json!({"limit":1})).await;
        assert_eq!(unread["items"][0]["message_id"], "6");
        let older = query(&db, "list_unread", json!({"before":unread["next_before"]})).await;
        assert_eq!(
            older,
            json!({"items":[{"conversation_id":"1","message_id":"4","at":120,"direction":"incoming","kind":"text","text":"项目进度B","truncated":false}],"next_before":null})
        );
        let through: i64 =
            sqlx::query_scalar("SELECT read_through FROM conversations WHERE thread=?")
                .bind(DIRECT)
                .fetch_one(&db.0)
                .await
                .unwrap();
        assert_eq!(through, 2);
    }

    #[tokio::test]
    async fn scoped_visible_text_and_literal_terms_only() {
        let (_dir, db) = db().await;
        let sample = query(
            &db,
            "get_messages",
            json!({"conversation_id":"2","since":0}),
        )
        .await;
        assert_eq!(
            sample,
            json!({"items":[{"conversation_id":"2","message_id":"5","at":150,"direction":"outgoing","kind":"text","text":"项目进度C","author":"小张","truncated":false}],"next_before":null})
        );
        assert_eq!(
            query(
                &db,
                "search_messages",
                json!({"query":"项目进度","conversation_id":"2"})
            )
            .await,
            sample
        );
        for q in ["隐藏广告", "度撤回", "隐藏引用", "未授权", "\" OR *", "%_"] {
            assert_eq!(
                query(&db, "search_messages", json!({"query":q})).await["items"],
                json!([])
            );
        }
        let result = query(
            &db,
            "search_messages",
            json!({"query":"进度","since":100,"until":150}),
        )
        .await;
        assert_eq!(result["items"].as_array().unwrap().len(), 2);
        assert_eq!(result["items"][1]["message_id"], "2");
        let long = format!("{}abc引号\"末尾", "测🙂".repeat(1200));
        sqlx::query("UPDATE messages SET body=? WHERE id=5")
            .bind(&long)
            .execute(&db.0)
            .await
            .unwrap();
        for (tool, args, size) in [
            ("search_messages", json!({"query":"ABC引号\"末尾"}), 240),
            ("get_messages", json!({"conversation_id":"2"}), 2000),
        ] {
            let page = query(&db, tool, args).await;
            let row = &page["items"][0];
            assert_eq!(row["truncated"], true);
            let body = row["text"].as_str().unwrap();
            assert_eq!(body.chars().count(), size);
            if tool == "search_messages" {
                assert!(body.ends_with("abc引号\"末尾"))
            }
        }
    }

    #[tokio::test]
    async fn cursor_preserves_large_ids_and_filters_before_the_limit() {
        let (_dir, db) = db().await;
        // More ungranted results than the largest possible page. Identical
        // timestamps cannot be used as a cursor, and IDs exceed JS precision.
        sqlx::raw_sql(
            "WITH RECURSIVE batch(n) AS (
            SELECT 1 UNION ALL SELECT n+1 FROM batch WHERE n<122
        )
        INSERT INTO messages(id,thread,packet,body,sent_at)
        SELECT 9007199254740992+n,CASE WHEN n<=51 THEN 'room:internal' ELSE 'other' END,
               'raw','项目排期',250 FROM batch;",
        )
        .execute(&db.0)
        .await
        .unwrap();
        let first = query(&db, "search_messages", json!({"query":"排期"})).await;
        assert_eq!(first["items"].as_array().unwrap().len(), 20);
        assert_eq!(first["items"][0]["message_id"], "9007199254741043");
        assert_eq!(first["next_before"], "9007199254741024");
        let rest = query(
            &db,
            "search_messages",
            json!({"query":"排期","limit":50,"before":first["next_before"]}),
        )
        .await;
        assert_eq!(rest["items"].as_array().unwrap().len(), 31);
        assert_eq!(rest["items"][0]["message_id"], "9007199254741023");
        assert_eq!(rest["items"][30]["message_id"], "9007199254740993");
        assert_eq!(rest["next_before"], Value::Null);
    }

    #[tokio::test]
    async fn transfers_hide_local_paths_and_preserve_mixed_group_results() {
        let (_dir, db) = db().await;
        sqlx::raw_sql(r#"
            INSERT INTO messages(id,thread,packet,body,sent_at,status) VALUES
            (10,'192.0.2.10:2425','raw','[图片] 机密.png',200,null),
            (11,'room:internal','raw','[文件] 机密报告',220,'timeout');
            INSERT INTO attachments VALUES
            (10,'hidden1','{"file":{"name":"机密.png","size":200,"image":true},"stage":"waiting","done":1,"path":"D:/机密","addr":"192.0.2.10:2425"}'),
            (11,'hidden2','{"file":{"name":"机密报告","size":160},"stage":"completed","done":160,"detail":"机密报告"}'),
            (7,'hidden3','{"file":{"size":1},"stage":"completed","done":1}'),
            (8,'hidden4','{"file":{"size":1},"stage":"completed","done":1}');
            INSERT INTO message_context(id,details) VALUES(11,'{"author":{"nick":"192.0.2.10:2425"},"deliveries":[{"member":"hidden","status":"delivered"},{"member":"hidden","status":"failed"},{"member":"hidden","status":"pending"}]}');
        "#).execute(&db.0).await.unwrap();
        let page = query(&db, "list_transfers", json!({"status":"failed"})).await;
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            page["items"][0]["recipients"],
            json!({"total":3,"completed":1,"waiting":1,"queued":0,"failed":1})
        );
        assert_eq!(
            query(&db, "list_transfers", json!({"status":"completed"})).await["items"],
            json!([])
        );
        let direct = query(
            &db,
            "list_transfers",
            json!({"status":"waiting","conversation_id":"1"}),
        )
        .await;
        assert_eq!(
            direct["items"],
            json!([{"conversation_id":"1","message_id":"10","at":200,"direction":"incoming","kind":"image","status":"waiting","size":200,"done":1}])
        );
        assert_eq!(
            query(&db, "list_transfers", json!({"status":"active","limit":1})).await["next_before"],
            "11"
        );
        for name in ["list_unread", "get_messages"] {
            let page = query(&db, name, json!({"conversation_id":"1","since":200})).await;
            assert_eq!(page["items"][0]["kind"], "image");
            assert!(page["items"][0].get("text").is_none());
        }
        assert_eq!(
            query(&db, "search_messages", json!({"query":"机密报告"})).await["items"],
            json!([])
        );
    }

    #[tokio::test]
    async fn invalid_scopes_and_arguments_cannot_broaden_queries() {
        let (_dir, db) = db().await;
        for tool in ["list_conversations", "list_transfers", "list_unread"] {
            assert_eq!(
                db.mcp_query(&[], tool, &json!({}), 0).await.unwrap(),
                json!({"items":[],"next_before":null})
            );
        }
        for (tool, args) in [
            ("delete", json!({})),
            ("list_unread", json!({"conversation_id":"3"})),
            ("list_unread", json!({"conversation_id":0})),
            ("list_unread", json!({"conversation_id":"01"})),
            ("list_unread", json!({"before":"2' OR 1=1"})),
            ("list_unread", json!({"limit":0})),
            ("list_unread", json!({"limit":51})),
            ("list_unread", json!({"limit":"5"})),
            ("list_transfers", json!({"status":"unknown"})),
            ("get_messages", json!({})),
            ("get_messages", json!({"conversation_id":DIRECT})),
            ("search_messages", json!({"query":" "})),
            (
                "search_messages",
                json!({"query":"test","since":12,"until":11}),
            ),
            ("list_conversations", json!({"thread":"other"})),
        ] {
            let err = db.mcp_query(&grants(), tool, &args, 0).await.unwrap_err();
            assert!(!err.contains(DIRECT));
        }
    }
}
