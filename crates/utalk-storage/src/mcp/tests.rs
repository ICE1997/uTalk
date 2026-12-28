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
    sqlx::raw_sql(
        r#"
        INSERT INTO conversations(thread,peer_json,read_through) VALUES
        ('192.0.2.10:2425','{"nick":"小李","host":"hidden"}',2),
        ('room:internal','{"nick":"项目进度群"}',0),
        ('other','{"nick":"范围外"}',0);
        INSERT INTO message_rows(id,thread,packet,body,sent_at,status) VALUES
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
        INSERT INTO message_context_json(id,device,details,recalled) VALUES
        (4,'nwt:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',null,0),
        (5,'device','{"author":{"nick":"小张","id":"hidden"},"reply":{"excerpt":"隐藏引用"}}',0),
        (6,'nwt:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:t2',null,0),
        (7,'hidden',null,1);
    "#,
    )
    .execute(&db.0)
    .await
    .unwrap();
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
    let through: i64 = sqlx::query_scalar("SELECT read_through FROM conversations WHERE thread=?")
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

fn ids(page: &Value) -> Vec<&str> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["message_id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn incremental_pages_use_only_visible_rows_and_resume_after_empty_poll() {
    let (_dir, db) = db().await;
    let tool = "get_new_messages";
    let first = query(&db, tool, json!({"limit":2})).await;
    assert_eq!(ids(&first), ["2", "4"]);
    assert_eq!(first["has_more"], true);
    assert_eq!(first["next_after"], "4");
    let second = query(&db, tool, json!({"after":first["next_after"],"limit":2})).await;
    assert_eq!(ids(&second), ["5", "6"]);
    assert_eq!(second["has_more"], false);
    assert_eq!(second["items"][0]["conversation_id"], "2");
    let poll = query(&db, tool, json!({"after":second["next_after"]})).await;
    assert_eq!(poll, json!({"items":[],"next_after":"6","has_more":false}));
    assert_eq!(query(&db, tool, json!({"after":"latest"})).await, poll);
    assert_eq!(
        query(&db, tool, json!({"after":"latest","conversation_id":"2"})).await["next_after"],
        "5"
    );
    let empty = db
        .mcp_query(&grants(), tool, &json!({"after":"latest"}), 200)
        .await
        .unwrap();
    assert_eq!(empty, json!({"items":[],"next_after":"0","has_more":false}));
    assert_eq!(
        db.mcp_query(&[], tool, &json!({"after":"latest"}), 0)
            .await
            .unwrap(),
        empty
    );
    sqlx::raw_sql(
        "INSERT INTO messages(id,thread,packet,body,sent_at) VALUES
        (9007199254740993,'room:internal','raw','后续消息',210),
        (9007199254740994,'other','raw','未授权',210);",
    )
    .execute(&db.0)
    .await
    .unwrap();
    for cursor in [empty["next_after"].clone(), poll["next_after"].clone()] {
        let next = db
            .mcp_query(&grants(), tool, &json!({"after":cursor}), 200)
            .await
            .unwrap();
        assert_eq!(ids(&next), ["9007199254740993"]);
        assert_eq!(next["next_after"], "9007199254740993");
    }
    assert_eq!(
        query(&db, tool, json!({"after":"6","conversation_id":"1"})).await,
        poll
    );
}

#[tokio::test]
async fn context_is_bounded_around_visible_anchor_in_one_thread() {
    let (_dir, db) = db().await;
    let tool = "get_conversation_context";
    let page = query(&db, tool, json!({"reference":"utalk:1:4","radius":1})).await;
    assert_eq!(ids(&page), ["2", "4", "6"]);
    assert_eq!(page["items"][1]["is_center"], true);
    assert_eq!(page["items"][1]["text"], "项目进度B");
    let page = query(&db, tool, json!({"reference":"utalk:2:5"})).await;
    assert_eq!(ids(&page), ["5"]);
    assert_eq!(page["items"][0]["conversation_id"], "2");
    for reference in [
        "utalk:2:4",
        "utalk:1:1",
        "utalk:2:7",
        "utalk:3:8",
        "utalk:1:8",
        "utalk:2:9",
        "utalk:1:100",
    ] {
        assert!(
            db.mcp_query(&grants(), tool, &json!({"reference":reference}), 100)
                .await
                .is_err()
        );
    }
    sqlx::raw_sql(
        "WITH RECURSIVE batch(n) AS (
        SELECT 20 UNION ALL SELECT n+1 FROM batch WHERE n<64)
      INSERT INTO messages(id,thread,packet,body,sent_at)
      SELECT n,'room:internal','raw','邻近消息',250 FROM batch;
      INSERT INTO message_context(id,recalled) VALUES(41,1),(43,1);",
    )
    .execute(&db.0)
    .await
    .unwrap();
    let page = query(&db, tool, json!({"reference":"utalk:2:42"})).await;
    assert_eq!(
        ids(&page),
        [
            "36", "37", "38", "39", "40", "42", "44", "45", "46", "47", "48"
        ]
    );
    assert_eq!(
        ids(&query(&db, tool, json!({"reference":"utalk:2:42","radius":20})).await).len(),
        41
    );
}

#[tokio::test]
async fn mentions_are_structured_incoming_group_events_for_the_local_member() {
    let (_dir, db) = db().await;
    sqlx::raw_sql(r#"
        UPDATE installation SET device='me';
        INSERT INTO rooms(id,data) VALUES('internal','{"me":"local-member"}');
        INSERT INTO message_rows(id,thread,packet,body,sent_at,status) VALUES
        (10,'room:internal','raw','请查阅',180,NULL),
        (11,'room:internal','raw','@我',190,NULL),
        (12,'room:internal','raw','我发的',200,'delivered'),
        (13,'room:internal','raw','确认',210,NULL),
        (14,'room:internal','raw','其他成员',220,NULL),
        (15,'room:internal','raw','无效格式',230,NULL);
        INSERT INTO message_context_json(id,details)
        SELECT id,'{"mentions":["local-member","local-member"]}' FROM messages WHERE id IN(3,8,10,12,13);
        INSERT INTO message_context_json(id,details) VALUES
        (14,'{"mentions":["me"]}'),(15,'{"mentions":"local-member"}');
        UPDATE message_context_json SET details='{"mentions":["local-member"]}' WHERE id IN(4,7);
    "#).execute(&db.0).await.unwrap();
    let tool = "list_mentions";
    let first = query(&db, tool, json!({"limit":1})).await;
    assert_eq!(ids(&first), ["13"]);
    assert_eq!(first["next_before"], "13");
    let older = query(&db, tool, json!({"before":"13","conversation_id":"2"})).await;
    assert_eq!(ids(&older), ["10"]);
    assert_eq!(older["next_before"], Value::Null);
    assert_eq!(
        ids(&query(&db, tool, json!({"since":180,"until":210})).await),
        ["10"]
    );
    assert!(ids(&query(&db, tool, json!({"conversation_id":"1"})).await).is_empty());
    sqlx::query("DELETE FROM rooms")
        .execute(&db.0)
        .await
        .unwrap();
    assert_eq!(ids(&query(&db, tool, json!({})).await), ["14"]);
}

#[tokio::test]
async fn pending_actions_include_notified_and_undated_but_not_standalone_reminders() {
    let (_dir, db) = db().await;
    sqlx::raw_sql(
        "INSERT INTO message_marks(id,due) VALUES(6,123);
        INSERT INTO message_actions(id,title,due,notified) VALUES
        (1,'早期',123,0),(2,'尚待提醒',500,0),(4,'已提醒',120,1),
        (5,'待办',NULL,0),(7,'撤回',300,0),(8,'未授权',NULL,0);",
    )
    .execute(&db.0)
    .await
    .unwrap();
    let tool = "list_pending_actions";
    let page = query(&db, tool, json!({"limit":2})).await;
    assert_eq!(ids(&page), ["5", "4"]);
    assert_eq!(page["items"][0]["due_at"], Value::Null);
    assert_eq!(page["items"][1]["title"], "已提醒");
    assert_eq!(page["items"][1]["due_at"], 120);
    assert_eq!(page["items"][1]["text"], "项目进度B");
    let next = query(&db, tool, json!({"before":page["next_before"]})).await;
    assert_eq!(ids(&next), ["2"]);
    assert_eq!(
        ids(&query(&db, tool, json!({"conversation_id":"2"})).await),
        ["5"]
    );
    sqlx::query("UPDATE message_context SET recalled=1 WHERE id=5")
        .execute(&db.0)
        .await
        .unwrap();
    assert_eq!(ids(&query(&db, tool, json!({})).await), ["4", "2"]);
}

#[tokio::test]
async fn transfers_hide_local_paths_and_preserve_mixed_group_results() {
    let (_dir, db) = db().await;
    sqlx::raw_sql(r#"
        INSERT INTO message_rows(id,thread,packet,body,sent_at,status) VALUES
        (10,'192.0.2.10:2425','raw','[图片] 机密.png',200,null),
        (11,'room:internal','raw','[文件] 机密报告',220,'timeout');
        INSERT INTO attachment_json(message_id,uid,data) VALUES
        (10,'hidden1','{"file":{"name":"机密.png","size":200,"image":true},"stage":"waiting","done":1,"path":"D:/机密","addr":"192.0.2.10:2425"}'),
        (11,'hidden2','{"file":{"name":"机密报告","size":160},"stage":"completed","done":160,"detail":"机密报告"}'),
        (7,'hidden3','{"file":{"name":"a","size":1},"stage":"completed","done":1}'),
        (8,'hidden4','{"file":{"name":"b","size":1},"stage":"completed","done":1}');
        INSERT INTO message_context_json(id,details) VALUES(11,'{"author":{"nick":"192.0.2.10:2425"},"deliveries":[{"member":{"id":"h1","nick":"h","joined":true},"status":"delivered","uid":null},{"member":{"id":"h2","nick":"h","joined":true},"status":"failed","uid":null},{"member":{"id":"h3","nick":"h","joined":true},"status":"pending","uid":null}]}');
    "#).execute(&db.0).await.unwrap();
    let page = query(&db, "list_transfers", json!({"status":"failed"})).await;
    let tool = "get_transfer_status";
    let one = query(&db, tool, json!({"reference":"utalk:1:10"})).await;
    assert_eq!(ids(&one), ["10"]);
    assert_eq!(one["items"][0]["stage"], "waiting");
    assert_eq!(one["items"][0]["paused"], false);
    assert_eq!(one["items"][0]["done"], 1);
    let group = query(&db, tool, json!({"reference":"utalk:2:11"})).await;
    assert_eq!(group["items"], page["items"]);
    for reference in ["utalk:1:11", "utalk:1:6", "utalk:2:7", "utalk:1:8"] {
        assert!(
            db.mcp_query(&grants(), tool, &json!({"reference":reference}), 100)
                .await
                .is_err()
        );
    }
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
async fn classic_image_acknowledgements_do_not_count_as_downloads() {
    let (_dir, db) = db().await;
    for (id, stage, done, ack, deliveries) in [
        (10, "waiting", 0, true, vec![]),
        (11, "expired", 0, true, vec![]),
        (12, "completed", 32, true, vec![]),
        (13, "waiting", 0, false, vec!["pending"]),
        (14, "expired", 0, false, vec!["sent"]),
        (15, "cancelled", 0, false, vec!["sent", "delivered"]),
        (16, "waiting", 0, false, vec![]),
        (17, "expired", 0, false, vec![]),
        (
            18,
            "completed",
            32,
            false,
            vec!["delivered", "offline", "sent", "failed"],
        ),
        (19, "waiting", 0, false, vec![]),
        (20, "expired", 0, false, vec![]),
        (21, "cancelled", 0, false, vec![]),
        (22, "cancelled", 0, true, vec![]),
        (23, "cancelled", 5, true, vec![]),
    ] {
        let thread = if deliveries.is_empty() { DIRECT } else { ROOM };
        sqlx::query("INSERT INTO message_rows(id,thread,packet,body,sent_at,status) VALUES(?,?,'raw','机密',300,'delivered')")
            .bind(id).bind(thread).execute(&db.0).await.unwrap();
        let data = json!({
            "file":{"name":"机密.png","size":32,"image":true},
            "stage":stage,"done":done,"image_acknowledged":ack,
            "classic_document":(!deliveries.is_empty() || id>=19).then_some("hidden"),
            "interrupted":stage=="cancelled" && id!=22,"path":"C:/机密.png","detail":"机密"
        });
        sqlx::query("INSERT INTO attachment_json(message_id,uid,data) VALUES(?,?,?)")
            .bind(id)
            .bind(format!("hidden-{id}"))
            .bind(data.to_string())
            .execute(&db.0)
            .await
            .unwrap();
        if !deliveries.is_empty() {
            let details = json!({"deliveries":deliveries.iter().map(|status|json!({"member":{"id":"hidden","nick":"h","joined":true},"status":status,"uid":null})).collect::<Vec<_>>()});
            sqlx::query("INSERT INTO message_context_json(id,details) VALUES(?,?)")
                .bind(id)
                .bind(details.to_string())
                .execute(&db.0)
                .await
                .unwrap();
        }
    }
    for (status, want) in [
        ("sent", vec!["21", "20", "19", "18", "15", "14", "11", "10"]),
        ("completed", vec!["12"]),
        ("waiting", vec!["18", "16", "13"]),
        ("failed", vec!["23", "22", "18", "17"]),
        ("active", vec!["16", "13"]),
    ] {
        let results = query(&db, "list_transfers", json!({"status":status})).await;
        assert_eq!(ids(&results), want);
    }
    let single = query(
        &db,
        "get_transfer_status",
        json!({"reference":"utalk:1:10"}),
    )
    .await;
    let card = &single["items"][0];
    assert_eq!(card["status"], "sent");
    assert_eq!(card["stage"], "waiting");
    assert_eq!(card["image_acknowledged"], true);
    assert_eq!(card["download_confirmed"], false);
    let group = query(
        &db,
        "get_transfer_status",
        json!({"reference":"utalk:2:15"}),
    )
    .await;
    let card = &group["items"][0];
    assert_eq!(card["status"], "sent");
    assert_eq!(card["download_confirmed"], false);
    assert_eq!(
        card["recipients"],
        json!({"total":2,"completed":1,"sent":1,"waiting":0,"queued":0,"failed":0})
    );
    assert!(!card.as_object().unwrap().contains_key("image_acknowledged"));
    let last = query(&db, "list_transfers", json!({"before":"13","limit":1})).await;
    assert_eq!(ids(&last), ["12"]);
    assert_eq!(last["items"][0]["download_confirmed"], true);
    assert_eq!(last["next_before"], "12");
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
        ("get_new_messages", json!({"before":"3"})),
        ("get_new_messages", json!({"after":1})),
        ("get_new_messages", json!({"after":"00"})),
        ("get_new_messages", json!({"after":"-1"})),
        ("get_new_messages", json!({"after":"9223372036854775808"})),
        ("list_mentions", json!({"after":"1"})),
        ("list_pending_actions", json!({"since":1})),
        ("get_conversation_context", json!({})),
        (
            "get_conversation_context",
            json!({"reference":"utalk:1:4","limit":1}),
        ),
        (
            "get_conversation_context",
            json!({"reference":"utalk:1:4","radius":0}),
        ),
        (
            "get_conversation_context",
            json!({"reference":"utalk:1:4","radius":21}),
        ),
        ("get_transfer_status", json!({"reference":"utalk:01:3"})),
        ("get_transfer_status", json!({"reference":"utalk:1:2:3"})),
        (
            "get_transfer_status",
            json!({"reference":"utalk:1:2","conversation_id":"1"}),
        ),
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
