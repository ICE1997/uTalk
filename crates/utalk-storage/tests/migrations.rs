//! Upgrade committed 1.7.0 / 1.8.0 databases and compare them with a fresh one.
//!
//! The fixtures are produced by `regenerate_fixtures` from the schema files
//! of the corresponding release (`git show <rev>:crates/utalk-storage/src/schema.sql`):
//! v1.7.0 = 0865d27, v1.8.0 = 1b6e488. Run it with
//! `cargo test -p utalk-storage --test migrations -- --ignored regenerate`.
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use utalk_domain::{
    Charset, Client, FileMeta, FileSnapshot, GroupShare, Peer, Preferences, Seat, Stage, Transfer,
    TransferLimits,
    rooms::{Delivery, Details, Member, Room, State},
};
use utalk_storage::{History, journal::peer_key, schema};

const FIXTURES: &[&str] = &["v1.7.0", "v1.8.0"];
const ME: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const DAN: &str = "dddddddddddddddddddddddddddddddd";
const EVE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const FAR: i64 = 4_102_444_800; // 2100-01-01 in seconds, as stored by 1.7/1.8
const T0: i64 = 1_766_000_000_000;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(name: &str) -> PathBuf {
    dir().join(format!("history-{name}.sqlite3"))
}

async fn connect(path: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

fn direct_peer() -> Peer {
    Peer {
        addr: "192.0.2.5:2425".parse().unwrap(),
        nick: "张三".into(),
        user: "zhang".into(),
        host: "pc-1".into(),
        group: "研发".into(),
        client: Client::Nwt,
        charset: Charset::Gbk,
        clipboard: false,
        replies: false,
        folders: false,
        resume: false,
        reverse: false,
        room_folders: false,
        node: None,
        fingerprint: None,
        changed: false,
        discovery_only: false,
        nwt_uid: Some("c".repeat(32)),
        native_profile: true,
        native_info: Default::default(),
        native_chat: false,
        native_file_port: None,
        nwt_thread: true,
    }
}

fn member(id: &str, nick: &str) -> Member {
    Member {
        id: id.into(),
        nick: nick.into(),
        joined: true,
    }
}

fn seat() -> Seat {
    Seat {
        native: None,
        room: Room {
            id: format!("nwt:{}", "f".repeat(32)),
            owner: ME.into(),
            version: 1,
            name: "项目组".into(),
            members: vec![member(ME, "我"), member(DAN, "Dan"), member(EVE, "Eve")],
            announcement: String::new(),
        },
        me: ME.into(),
        state: State::Active,
    }
}

fn delivery(id: &str, nick: &str, status: &str, uid: Option<&str>, individual: bool) -> Delivery {
    Delivery {
        individual,
        summary: None,
        member: member(id, nick),
        status: status.into(),
        uid: uid.map(Into::into),
        route: None,
    }
}

fn details(id: &str, author: Member, mentions: &[&str], deliveries: Vec<Delivery>) -> String {
    serde_json::to_string(&Details {
        document: None,
        id: id.into(),
        author,
        mentions: mentions.iter().map(|m| m.to_string()).collect(),
        reply: None,
        deliveries,
    })
    .unwrap()
}

#[allow(clippy::too_many_arguments)]
fn transfer(
    uid: &str,
    name: &str,
    size: u64,
    image: bool,
    outgoing: bool,
    done: u64,
    stage: Stage,
    share: Option<GroupShare>,
) -> String {
    serde_json::to_string(&Transfer {
        group_share: share.map(Box::new),
        classic_document: None,
        native_image: None,
        uid: uid.into(),
        addr: "192.0.2.5:2425".parse::<SocketAddrV4>().unwrap(),
        packet: 7,
        file: FileMeta {
            id: 1,
            name: name.into(),
            size,
            modified: 1_700_000_000,
            image,
        },
        folder: false,
        outgoing,
        image_acknowledged: false,
        done,
        resumed: 0,
        retained: 0,
        bps: 512,
        rate_kib: 0,
        elapsed_ms: 10,
        paused: false,
        interrupted: false,
        outbox_managed: false,
        pushed: false,
        items: 0,
        items_done: 0,
        stage,
        failure: None,
        detail: None,
        path: Some(PathBuf::from("C:/文件").join(name)),
    })
    .unwrap()
}

fn snapshot(name: &str) -> String {
    serde_json::to_string(&FileSnapshot {
        path: PathBuf::from("C:/文件").join(name),
        size: 3,
        items: None,
        modified: std::time::SystemTime::UNIX_EPOCH,
        digest: [7; 32],
    })
    .unwrap()
}

/// Representative rows written with the SQL of the old releases.
async fn populate(db: &mut SqliteConnection, name: &str) {
    let peer = direct_peer();
    let t1 = peer_key(&peer).unwrap();
    let seat = seat();
    let t2 = seat.key();
    let mut card = serde_json::to_value(&peer).unwrap();
    card["last_seen"] = T0.into();
    let mut dan = direct_peer();
    dan.addr = "192.0.2.7:2425".parse().unwrap();
    dan.nwt_uid = Some(DAN.into());
    dan.nick = "Dan".into();
    let mut dan_card = serde_json::to_value(&dan).unwrap();
    dan_card["last_seen"] = (T0 + 5).into();
    let share = GroupShare {
        durable: true,
        auto_until: FAR,
        plan: None,
        repeated: false,
        room: seat.room.id.clone(),
        member: ME.into(),
        ticket: None,
        post: "p9".into(),
        resume_dir: None,
    };
    let promo = "好的--我在用内网通，比飞鸽改进了很多，你看看。http://www.51nwt.com/feige.htm";
    let at = |i: i64| T0 + i * 1000;
    let statements: Vec<(&str, Vec<String>)> = vec![
        ("UPDATE installation SET device=?", vec!["a".repeat(32)]),
        (
            "INSERT INTO conversations VALUES(?,?,1),(?,?,0)",
            vec![
                t1.clone(),
                serde_json::to_string(&peer).unwrap(),
                t2.clone(),
                serde_json::to_string(&seat.peer()).unwrap(),
            ],
        ),
        (
            "INSERT INTO messages(id,thread,packet,body,sent_at,status) VALUES
             (1,?1,'101','你好',?3,NULL),(2,?1,'102','收到',?4,'delivered'),
             (3,?1,'103','稍等',?5,'pending'),(4,?1,'104','报告.pdf',?6,NULL),
             (5,?1,'105','图.png',?7,'pending'),(6,?1,'106',?13,?8,NULL),
             (7,?2,'107','大家好 @Dan',?9,'pending'),(8,?2,'108','@我 看一下',?10,NULL),
             (9,?2,'109','设计.zip',?11,'timeout'),(10,?2,'110','补发',?12,'timeout')",
            vec![
                t1.clone(),
                t2.clone(),
                at(1).to_string(),
                at(2).to_string(),
                at(3).to_string(),
                at(4).to_string(),
                at(5).to_string(),
                at(6).to_string(),
                at(7).to_string(),
                at(8).to_string(),
                at(9).to_string(),
                at(10).to_string(),
                promo.into(),
            ],
        ),
        ("UPDATE message_sequence SET value=10", vec![]),
        ("INSERT INTO nwt_promotion VALUES(6,2)", vec![]),
        (
            "INSERT INTO attachments VALUES(4,'u4',?),(5,'u5',?),(9,'u9',?)",
            vec![
                transfer(
                    "u4",
                    "报告.pdf",
                    2048,
                    false,
                    false,
                    2048,
                    Stage::Completed,
                    None,
                ),
                transfer(
                    "u5",
                    "图.png",
                    4096,
                    true,
                    true,
                    1000,
                    Stage::Transferring,
                    None,
                ),
                transfer(
                    "u9",
                    "设计.zip",
                    9000,
                    false,
                    true,
                    0,
                    Stage::Failed,
                    Some(share),
                ),
            ],
        ),
        (
            "INSERT INTO message_context(id,device,details,recalled) VALUES
             (7,NULL,?,0),(8,NULL,?,0),(9,NULL,?,0),(10,NULL,?,0)",
            vec![
                details(
                    "p7",
                    member(ME, "我"),
                    &[DAN],
                    vec![
                        delivery(DAN, "Dan", "pending", None, false),
                        delivery(EVE, "Eve", "delivered", None, false),
                    ],
                ),
                details("p8", member(DAN, "Dan"), &[ME], vec![]),
                details(
                    "p9",
                    member(ME, "我"),
                    &[],
                    vec![
                        delivery(DAN, "Dan", "offline", Some("u9d"), true),
                        delivery(EVE, "Eve", "delivered", Some("u9e"), false),
                    ],
                ),
                details(
                    "p10",
                    member(ME, "我"),
                    &[],
                    vec![delivery(DAN, "Dan", "offline", None, false)],
                ),
            ],
        ),
        (
            "INSERT INTO received_posts VALUES(?,?,'p8')",
            vec![t2.clone(), DAN.into()],
        ),
        (
            "INSERT INTO rooms VALUES(?,?)",
            vec![seat.room.id.clone(), serde_json::to_string(&seat).unwrap()],
        ),
        ("INSERT INTO replies VALUES(2,1,0,'你好')", vec![]),
        ("INSERT INTO bookmarks VALUES(1)", vec![]),
        (
            "INSERT INTO message_marks VALUES(1,1,?,0)",
            vec![(at(1) + 86_400_000).to_string()],
        ),
        (
            "INSERT INTO message_actions VALUES(2,'跟进',NULL,0)",
            vec![],
        ),
        ("INSERT INTO thread_flags VALUES(?,1,0)", vec![t1.clone()]),
        (
            "INSERT INTO contact_profiles VALUES(?,?)",
            vec![
                t1.clone(),
                serde_json::json!({"key": t1, "peer": peer, "alias": "老张",
                    "category": "同事", "favorite": true, "pinned": false})
                .to_string(),
            ],
        ),
        (
            "INSERT INTO nwt_contacts VALUES('192.0.2.5:2425',?),('192.0.2.7:2425',?)",
            vec![card.to_string(), dan_card.to_string()],
        ),
        (
            "INSERT INTO group_sources VALUES(9,?,?)",
            vec![snapshot("设计.zip"), FAR.to_string()],
        ),
        (
            "INSERT INTO group_jobs VALUES('u9d',9,0,?,'192.0.2.7:2425','offline',0,1),
             ('u9e',9,1,?,NULL,'delivered',0,0)",
            vec![DAN.into(), EVE.into()],
        ),
        (
            "INSERT INTO room_text_jobs VALUES(10,0,?,?,NULL,?,0,NULL)",
            vec![DAN.into(), ME.into(), (FAR * 1000).to_string()],
        ),
        (
            "INSERT INTO outbox(id,thread,identity,expires,body,state) VALUES
             (1,?1,'nwt:x',?2,'离线文字','waiting'),(2,?1,'content:nwt:x',?2,'图文','waiting'),
             (3,?1,'file:nwt:x',NULL,'文件.txt','sending'),(4,?1,'mcp:nwt:x',?2,'mcp','waiting'),
             (5,?1,'nwt:x',1700000000,'过期','expired')",
            vec![t1.clone(), FAR.to_string()],
        ),
        ("INSERT INTO outbox_content VALUES(2,NULL,1)", vec![]),
        (
            "INSERT INTO outbox_inline VALUES(2,0,'文字',NULL,NULL),(2,1,NULL,x'89504e47',NULL)",
            vec![],
        ),
        (
            "INSERT INTO outbox_files VALUES(3,?,'u-o3',0,1)",
            vec![snapshot("文件.txt")],
        ),
        ("INSERT INTO outbox_mcp VALUES(4,?)", vec!["f".repeat(32)]),
        (
            "INSERT INTO quick_replies(category,body) VALUES('工作','明天见')",
            vec![],
        ),
        (
            "INSERT INTO transfer_limits VALUES(1,?)",
            vec![
                serde_json::to_string(&TransferLimits {
                    parallel: 2,
                    upload_kib: 100,
                    download_kib: 0,
                    active_send: false,
                })
                .unwrap(),
            ],
        ),
        (
            "INSERT INTO network_preferences VALUES(1,?)",
            vec![serde_json::to_string(&Preferences::default()).unwrap()],
        ),
        ("INSERT INTO downloads VALUES(1,'D:/下载')", vec![]),
        (
            "INSERT INTO image_rules VALUES(?,'all',4)",
            vec![t1.clone()],
        ),
        (
            "INSERT INTO own_card VALUES(1,1,'签名',x'89504e470d0a')",
            vec![],
        ),
    ];
    for (sql, binds) in statements {
        let mut query = sqlx::query(sql);
        for value in binds {
            query = query.bind(value);
        }
        query.execute(&mut *db).await.unwrap();
    }
    if name != "v1.7.0" {
        sqlx::raw_sql(
            "INSERT INTO outbox(id,thread,identity,expires,body,state)
             SELECT 6,thread,'nwt:x',expires,'转发',state FROM outbox WHERE id=1;
             INSERT INTO outbox_forwards VALUES(6,1);",
        )
        .execute(&mut *db)
        .await
        .unwrap();
    }
}

#[tokio::test]
#[ignore = "rewrites the committed fixtures"]
async fn regenerate_fixtures() {
    for name in FIXTURES {
        let path = fixture(name);
        let _ = std::fs::remove_file(&path);
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true)
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal),
        )
        .await
        .unwrap();
        // What the bootstrap of these releases executed on a new database.
        let schema = std::fs::read_to_string(dir().join(format!("schema-{name}.sql"))).unwrap();
        sqlx::raw_sql(&schema).execute(&mut db).await.unwrap();
        let search = std::fs::read_to_string(dir().join("search-v1.sql")).unwrap();
        sqlx::raw_sql(&search).execute(&mut db).await.unwrap();
        sqlx::raw_sql(
            "CREATE TRIGGER IF NOT EXISTS search_edit AFTER UPDATE OF body ON messages BEGIN
                INSERT INTO message_fts(message_fts,rowid,body) VALUES('delete',old.id,old.body);
                INSERT INTO message_fts(rowid,body) VALUES(new.id,new.body);
            END;
            CREATE INDEX IF NOT EXISTS outbox_deadlines ON outbox(expires) WHERE expires IS NOT NULL;
            INSERT OR IGNORE INTO installation VALUES(1,'x');",
        )
        .execute(&mut db)
        .await
        .unwrap();
        populate(&mut db, name).await;
        db.close().await.unwrap();
    }
}

/// Normalised sqlite_master plus every column of every table.
async fn layout(path: &Path) -> Vec<String> {
    let mut db = connect(path).await;
    let mut out = vec![];
    for pragma in ["user_version", "auto_vacuum", "foreign_keys"] {
        let value: i64 = sqlx::query_scalar(&format!("PRAGMA {pragma}"))
            .fetch_one(&mut db)
            .await
            .unwrap();
        out.push(format!("{pragma}={value}"));
    }
    let rows = sqlx::query(
        "SELECT type,name,tbl_name,coalesce(sql,'') AS sql FROM sqlite_master
         WHERE name NOT LIKE 'sqlite_stat%' ORDER BY type,name",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    for row in rows {
        let kind: String = row.get("type");
        let name: String = row.get("name");
        let sql: String = row.get("sql");
        let sql = sql.split_whitespace().collect::<Vec<_>>().join(" ");
        out.push(format!(
            "{kind} {name} on {}: {sql}",
            row.get::<String, _>("tbl_name")
        ));
        if kind == "table" {
            let columns = sqlx::query(
                "SELECT cid,name,type,\"notnull\",coalesce(dflt_value,'∅') AS dflt,pk,hidden
                 FROM pragma_table_xinfo(?) ORDER BY cid",
            )
            .bind(&name)
            .fetch_all(&mut db)
            .await
            .unwrap();
            for c in columns {
                out.push(format!(
                    "  {name}.{}#{} {} nn={} d={} pk={} h={}",
                    c.get::<String, _>("name"),
                    c.get::<i64, _>("cid"),
                    c.get::<String, _>("type"),
                    c.get::<i64, _>("notnull"),
                    c.get::<String, _>("dflt"),
                    c.get::<i64, _>("pk"),
                    c.get::<i64, _>("hidden"),
                ));
            }
        }
    }
    db.close().await.unwrap();
    out
}

async fn cookie(path: &Path) -> (i64, i64) {
    let mut db = connect(path).await;
    let version = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let schema = sqlx::query_scalar("PRAGMA schema_version")
        .fetch_one(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    (version, schema)
}

async fn count(path: &Path, table: &str) -> i64 {
    let mut db = connect(path).await;
    let n = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
        .fetch_one(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    n
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with("-wal") && !n.ends_with("-shm"))
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn fixtures_upgrade_to_the_fresh_schema_and_keep_their_data() {
    let fresh_dir = tempfile::tempdir().unwrap();
    let fresh = fresh_dir.path().join("history.sqlite3");
    History::open(&fresh).await.unwrap().close().await;
    let expected = layout(&fresh).await;
    assert!(expected.contains(&format!("user_version={}", schema::LATEST)));

    for name in FIXTURES {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("history.sqlite3");
        std::fs::copy(fixture(name), &path).unwrap();
        let before: Vec<(String, i64)> = {
            let mut out = vec![];
            for table in [
                "conversations",
                "messages",
                "attachments",
                "message_context",
                "replies",
                "bookmarks",
                "received_posts",
                "rooms",
                "nwt_contacts",
                "nwt_promotion",
                "group_sources",
                "group_jobs",
                "room_text_jobs",
                "message_marks",
                "message_actions",
                "quick_replies",
                "contact_profiles",
                "image_rules",
            ] {
                out.push((table.to_owned(), count(&path, table).await));
            }
            out
        };

        let db = History::open(&path).await.unwrap();
        check_data(&db, name).await;
        db.close().await;
        assert_eq!(
            layout(&path).await,
            expected,
            "{name} differs from a fresh schema"
        );
        for (table, n) in &before {
            assert_eq!(count(&path, table).await, *n, "{name}: rows of {table}");
        }
        // Receipts and mentions moved out of the details JSON.
        assert_eq!(count(&path, "message_deliveries").await, 5);
        assert_eq!(count(&path, "message_mentions").await, 2);
        // The observation time left the address book JSON for a column.
        assert_eq!(
            count(&path, "nwt_contacts WHERE last_seen IS NOT NULL").await,
            2
        );
        assert_eq!(
            count(
                &path,
                "nwt_contacts WHERE json_type(peer_json,'$.last_seen') IS NOT NULL"
            )
            .await,
            0
        );
        // Seconds became milliseconds; the AUTOINCREMENT mark survived.
        assert_eq!(
            count(&path, &format!("outbox WHERE expires_ms={}", FAR * 1000)).await,
            if *name == "v1.7.0" { 2 } else { 3 }
        );
        assert_eq!(
            count(
                &path,
                &format!("group_sources WHERE auto_until_ms={}", FAR * 1000)
            )
            .await,
            1
        );
        let mut db = connect(&path).await;
        let seq: i64 = sqlx::query_scalar("SELECT seq FROM sqlite_sequence WHERE name='outbox'")
            .fetch_one(&mut db)
            .await
            .unwrap();
        db.close().await.unwrap();
        assert_eq!(seq, if *name == "v1.7.0" { 5 } else { 6 });
        // The direction is explicit; received rows keep a NULL status.
        assert_eq!(count(&path, "messages WHERE outgoing=1").await, 6);
        assert_eq!(
            count(&path, "messages WHERE outgoing=0 AND status IS NULL").await,
            4
        );
        // The first table rebuild copied the baseline database aside.
        let backup = schema::backup_path(&path, 2);
        assert_eq!(cookie(&backup).await.0, 1, "{name}: backup is the baseline");
        assert_eq!(count(&backup, "messages").await, 10);

        // Reopening runs no migration and leaves the schema untouched.
        let cookie_before = cookie(&path).await;
        let listing = files(tmp.path());
        let db = History::open(&path).await.unwrap();
        check_data(&db, name).await;
        db.close().await;
        assert_eq!(
            cookie(&path).await,
            cookie_before,
            "{name}: reopen changed the schema"
        );
        assert_eq!(files(tmp.path()), listing, "{name}: reopen wrote a backup");
    }
}

async fn check_data(db: &History, name: &str) {
    let peer = direct_peer();
    let t1 = peer_key(&peer).unwrap();
    let t2 = seat().key();
    let threads = db.threads().await.unwrap();
    assert_eq!(threads.len(), 2);
    let room = threads.iter().find(|t| t.key == t2).unwrap();
    assert_eq!(room.peer.nick, "项目组");
    assert!(room.mentioned, "{name}: the incoming mention is unread");
    let direct = threads.iter().find(|t| t.key == t1).unwrap();
    assert_eq!(direct.peer.nwt_uid, peer.nwt_uid);
    assert_eq!(
        direct.unread, 2,
        "{name}: two incoming rows after read_through=1"
    );
    assert!(db.is_muted(&t1).await.unwrap());

    let page = db.page(&t1, None, "").await.unwrap();
    assert_eq!(page.messages.len(), 6);
    let by_id = |id: i64| page.messages.iter().find(|m| m.id == id).unwrap();
    assert_eq!(by_id(1).text, "你好");
    assert!(by_id(1).starred && by_id(1).status.is_none());
    assert_eq!(by_id(2).status.as_deref(), Some("delivered"));
    assert_eq!(by_id(2).quote.as_ref().unwrap().target, Some(1));
    // No outstanding request survives a restart.
    assert_eq!(by_id(3).status.as_deref(), Some("timeout"));
    assert_eq!(by_id(6).text, "好的");
    let received = by_id(4).transfer.as_ref().unwrap();
    assert_eq!(
        (received.file.name.as_str(), received.done),
        ("报告.pdf", 2048)
    );
    assert_eq!(received.stage, Stage::Completed);
    assert!(
        received.native_image.is_none(),
        "{name}: no 重新接收 details"
    );
    let sent = by_id(5).transfer.as_ref().unwrap();
    assert_eq!(sent.stage, Stage::Cancelled);
    assert!(sent.interrupted && sent.outgoing && sent.file.image);
    assert_eq!(sent.bps, 0);
    assert_eq!(sent.path.as_deref(), Some(Path::new("C:/文件/图.png")));

    let posts = db.page(&t2, None, "").await.unwrap().messages;
    let post = |id: i64| posts.iter().find(|m| m.id == id).unwrap();
    let p7 = post(7).details.as_ref().unwrap();
    assert_eq!(p7.mentions, [DAN]);
    assert_eq!(
        p7.deliveries
            .iter()
            .map(|d| d.status.as_str())
            .collect::<Vec<_>>(),
        ["failed", "delivered"]
    );
    assert_eq!(post(8).details.as_ref().unwrap().author.id, DAN);
    let share = post(9).transfer.as_ref().unwrap();
    assert!(share.group_share.as_ref().unwrap().durable);
    assert_eq!(share.group_share.as_ref().unwrap().auto_until, FAR);
    let p9 = post(9).details.as_ref().unwrap();
    assert_eq!(p9.deliveries[0].uid.as_deref(), Some("u9d"));
    assert!(p9.deliveries[0].individual);

    let jobs = db
        .group_jobs(utalk_storage::group_jobs::Trigger::Online, None, None, None)
        .await
        .unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].target.auto_until, FAR);
    let texts = db.room_text_tasks(None, None, true).await.unwrap();
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].auto_until, FAR * 1000);

    let contacts = db.nwt_contacts().await.unwrap();
    assert_eq!(contacts.len(), 2);
    let zhang = contacts.iter().find(|c| c.peer.addr == peer.addr).unwrap();
    assert_eq!(zhang.last_seen, Some(T0));
    assert_eq!(zhang.peer.nick, "张三");

    let queued = db.queued_texts(&t1).await.unwrap();
    let ids: Vec<i64> = queued.iter().map(|q| q.id).collect();
    let mut expected = vec![1, 2, 3, 5];
    if name != "v1.7.0" {
        expected.push(6);
    }
    assert_eq!(ids, expected, "{name}: the waiting MCP send is dropped");
    let first = &queued[0];
    assert_eq!(
        (first.expires, first.state.as_str()),
        (Some(FAR), "waiting")
    );
    assert_eq!(queued[2].state, "unknown");
    assert_eq!(queued[3].expires, Some(1_700_000_000));
    assert_eq!(queued[1].images, 1);

    let marks = db.marks().await.unwrap();
    assert_eq!(marks.len(), 2, "one mark and one action");
    let phrases = db.phrases().await.unwrap();
    assert_eq!(phrases.len(), 4);
    assert_eq!(db.transfer_limits().await.unwrap().upload_kib, 100);
    assert_eq!(db.download_dir().await.unwrap().as_deref(), Some("D:/下载"));
    assert_eq!(db.image_rule(&t1).await.unwrap(), Some(("all".into(), 4)));
    assert_eq!(db.own_card().await.unwrap().1, "签名");
    let profiles = db.profiles().await.unwrap();
    assert_eq!(profiles[0].alias, "老张");
    let hits = db
        .search(utalk_storage::Search {
            query: "大家好".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
}

#[tokio::test]
async fn a_newer_schema_is_refused_without_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    History::open(&path).await.unwrap().close().await;
    let mut db = connect(&path).await;
    sqlx::raw_sql(&format!("PRAGMA user_version={}", schema::LATEST + 1))
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    let before = layout(&path).await;
    let error = History::open(&path).await.err().expect("must refuse");
    assert!(matches!(error, utalk_storage::Error::SchemaTooNew(v) if v == schema::LATEST + 1));
    assert_eq!(layout(&path).await, before);
}

#[tokio::test]
async fn edited_objects_are_recreated_on_an_existing_database() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    History::open(&path).await.unwrap().close().await;
    let expected = layout(&path).await;
    // An older build left a stale trigger body and a missing index behind.
    let mut db = connect(&path).await;
    sqlx::raw_sql(
        "DROP INDEX message_order;
         DROP TRIGGER unmark_recalled;
         CREATE TRIGGER unmark_recalled AFTER UPDATE OF recalled ON message_context BEGIN SELECT 1; END;
         UPDATE schema_meta SET value='stale' WHERE key='objects';",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    History::open(&path).await.unwrap().close().await;
    assert_eq!(layout(&path).await, expected);
}

/// The schema_meta rowid of each object changes only when it is recreated.
async fn object_rows(path: &Path) -> Vec<(String, i64)> {
    let mut db = connect(path).await;
    let rows = sqlx::query_as(
        "SELECT name,rowid FROM sqlite_master
         WHERE type IN ('index','view','trigger') AND sql IS NOT NULL ORDER BY name",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    rows
}

#[tokio::test]
async fn an_objects_edit_rebuilds_only_what_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    History::open(&path).await.unwrap().close().await;
    let expected = layout(&path).await;
    let before = object_rows(&path).await;
    // An older build: one index defined differently, one no longer wanted.
    let mut db = connect(&path).await;
    sqlx::raw_sql(
        "DROP INDEX message_date;
         CREATE INDEX message_date ON messages(sent_at);
         CREATE INDEX retired ON messages(packet);
         UPDATE schema_meta SET value='stale' WHERE key='objects';",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    History::open(&path).await.unwrap().close().await;
    assert_eq!(layout(&path).await, expected);
    let after = object_rows(&path).await;
    let changed: Vec<_> = before
        .iter()
        .filter(|row| !after.contains(row))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(changed, ["message_date"]);
}

#[tokio::test]
async fn a_table_only_step_keeps_existing_indexes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    History::open(&path).await.unwrap().close().await;
    let expected = layout(&path).await;
    let mut db = connect(&path).await;
    sqlx::raw_sql(&format!(
        "DROP TRIGGER stamp_queued_outbox; ALTER TABLE outbox DROP COLUMN queued_ms; PRAGMA user_version={};",
        schema::LATEST - 1
    ))
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    let before = object_rows(&path).await;
    History::open(&path).await.unwrap().close().await;
    assert_eq!(layout(&path).await, expected);
    let after = object_rows(&path).await;
    for (name, row) in before
        .iter()
        .filter(|(name, _)| name == "message_order" || name == "message_date")
    {
        assert!(after.contains(&(name.clone(), *row)), "{name} was rebuilt");
    }
}

/// Version 8 adds a column to a populated version 7 database. Existing rows
/// read back without an image to receive again; new ones keep it.
#[tokio::test]
async fn version_7_gains_native_images_without_changing_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    std::fs::copy(fixture("v1.8.0"), &path).unwrap();
    History::open(&path).await.unwrap().close().await;
    let expected = layout(&path).await;
    // Turn it back into what version 7 left: no column, no objects using it.
    let mut db = connect(&path).await;
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type,name FROM sqlite_master WHERE type IN ('trigger','view')
         ORDER BY CASE type WHEN 'trigger' THEN 0 ELSE 1 END",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    for (kind, name) in objects {
        sqlx::raw_sql(&format!("DROP {kind} \"{name}\""))
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        "ALTER TABLE attachments DROP COLUMN native_image;
         DROP TABLE relocations;
         DROP TABLE shakes;
         DROP TABLE mcp_sends;
         ALTER TABLE outbox DROP COLUMN queued_ms;
         DELETE FROM schema_meta WHERE key='objects';
         PRAGMA user_version=7;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    assert_eq!(cookie(&path).await.0, 7);

    let history = History::open(&path).await.unwrap();
    check_data(&history, "v7").await;
    let uid: String = {
        let mut db = connect(&path).await;
        let uid = sqlx::query_scalar("SELECT uid FROM attachments WHERE message_id=4")
            .fetch_one(&mut db)
            .await
            .unwrap();
        db.close().await.unwrap();
        uid
    };
    assert!(history.transfer(&uid).await.unwrap().native_image.is_none());
    history.close().await;
    assert_eq!(layout(&path).await, expected);
    assert_eq!(
        count(&path, "attachments WHERE native_image IS NOT NULL").await,
        0
    );
    assert_eq!(
        count(
            &path,
            "attachment_json WHERE json_type(data,'$.native_image') IS NOT NULL"
        )
        .await,
        0
    );

    // A stored image round-trips through its column, not the residual JSON.
    let image = utalk_domain::NativeImage::new(&"c".repeat(32), u64::MAX - 1, [0xab; 16]);
    let mut db = connect(&path).await;
    sqlx::query(
        "UPDATE attachment_json SET data=json_set(data,'$.native_image',json(?)) WHERE uid=?",
    )
    .bind(serde_json::to_string(&image).unwrap())
    .bind(&uid)
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    assert_eq!(
        count(&path, "attachments WHERE native_image IS NOT NULL AND json_type(extra,'$.native_image') IS NULL").await,
        1
    );
    let history = History::open(&path).await.unwrap();
    let item = history.transfer(&uid).await.unwrap();
    assert_eq!(item.native_image.as_ref(), Some(&image));
    assert_eq!(image.parts(), Some((u64::MAX - 1, [0xab; 16])));
    history.close().await;
}

/// Version 9 adds an empty table of address changes to a version 8 database.
#[tokio::test]
async fn version_8_gains_an_empty_relocation_table() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    std::fs::copy(fixture("v1.8.0"), &path).unwrap();
    History::open(&path).await.unwrap().close().await;
    let expected = layout(&path).await;
    let mut db = connect(&path).await;
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type,name FROM sqlite_master WHERE type IN ('trigger','view','index')
         AND sql IS NOT NULL ORDER BY CASE type WHEN 'trigger' THEN 0 WHEN 'view' THEN 1 ELSE 2 END",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    for (kind, name) in objects {
        sqlx::raw_sql(&format!("DROP {kind} IF EXISTS \"{name}\""))
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        "DROP TABLE relocations;
         DROP TABLE shakes;
         DROP TABLE mcp_sends;
         ALTER TABLE outbox DROP COLUMN queued_ms;
         DELETE FROM schema_meta WHERE key='objects';
         PRAGMA user_version=8;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    assert_eq!(cookie(&path).await.0, 8);

    let history = History::open(&path).await.unwrap();
    check_data(&history, "v8").await;
    history.close().await;
    assert_eq!(layout(&path).await, expected);
    assert_eq!(count(&path, "relocations").await, 0);
}

#[tokio::test]
async fn version_9_gains_an_empty_shake_table() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    std::fs::copy(fixture("v1.8.0"), &path).unwrap();
    History::open(&path).await.unwrap().close().await;
    let expected = layout(&path).await;
    let mut db = connect(&path).await;
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type,name FROM sqlite_master WHERE type IN ('trigger','view','index')
         AND sql IS NOT NULL ORDER BY CASE type WHEN 'trigger' THEN 0 WHEN 'view' THEN 1 ELSE 2 END",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    for (kind, name) in objects {
        sqlx::raw_sql(&format!("DROP {kind} IF EXISTS \"{name}\""))
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        "DROP TABLE shakes;
         DROP TABLE mcp_sends;
         ALTER TABLE outbox DROP COLUMN queued_ms;
         DELETE FROM schema_meta WHERE key='objects';
         PRAGMA user_version=9;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    assert_eq!(cookie(&path).await.0, 9);

    let history = History::open(&path).await.unwrap();
    check_data(&history, "v9").await;
    history.close().await;
    assert_eq!(layout(&path).await, expected);
    assert_eq!(count(&path, "shakes").await, 0);
}

#[tokio::test]
async fn version_10_gains_an_empty_mcp_send_table() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("history.sqlite3");
    std::fs::copy(fixture("v1.8.0"), &path).unwrap();
    History::open(&path).await.unwrap().close().await;
    let expected = layout(&path).await;
    let mut db = connect(&path).await;
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type,name FROM sqlite_master WHERE type IN ('trigger','view','index')
         AND sql IS NOT NULL ORDER BY CASE type WHEN 'trigger' THEN 0 WHEN 'view' THEN 1 ELSE 2 END",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    for (kind, name) in objects {
        sqlx::raw_sql(&format!("DROP {kind} IF EXISTS \"{name}\""))
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        "DROP TABLE mcp_sends;
         ALTER TABLE outbox DROP COLUMN queued_ms;
         DELETE FROM schema_meta WHERE key='objects';
         PRAGMA user_version=10;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    assert_eq!(cookie(&path).await.0, 10);

    let history = History::open(&path).await.unwrap();
    check_data(&history, "v10").await;
    history.close().await;
    assert_eq!(layout(&path).await, expected);
    assert_eq!(count(&path, "mcp_sends").await, 0);
}
