use super::*;
use serde_json::{Value, json};

async fn card(db: &History, id: i64, outgoing: bool, stage: &str, extra: Value) -> Result<()> {
    let mut data = json!({
        "uid":id.to_string(),"packet":id,"addr":"127.0.0.1:2425",
        "file":{"id":1,"name":"样例.txt","size":3,"modified":10,"image":false},
        "done":0,"outgoing":outgoing,"stage":stage
    });
    for (key, value) in extra.as_object().unwrap() {
        data[key] = value.clone();
    }
    let thread = if data.get("group_share").is_some() {
        "room:nwt:g"
    } else {
        "direct"
    };
    sqlx::query("INSERT OR IGNORE INTO conversations(thread,peer_json) VALUES(?,'{}')")
        .bind(thread)
        .execute(&db.0)
        .await?;
    sqlx::query("INSERT INTO messages(id,thread,packet,body,sent_at,status) VALUES(?,?,?,'',1,?)")
        .bind(id)
        .bind(thread)
        .bind(id)
        .bind(outgoing.then_some("pending"))
        .execute(&db.0)
        .await?;
    sqlx::query("INSERT INTO attachment_json(message_id,uid,data) VALUES(?,?,?)")
        .bind(id)
        .bind(id.to_string())
        .bind(data.to_string())
        .execute(&db.0)
        .await?;
    Ok(())
}

async fn ids(db: &History, status: FileStatus) -> Result<Vec<i64>> {
    Ok(db
        .file_page(FileFilter {
            status,
            ..Default::default()
        })
        .await?
        .into_iter()
        .map(|r| r.id)
        .collect())
}

#[tokio::test]
async fn archive_matches_the_desktop_classification_fixture() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("parity.db")).await?;
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../../tests/fixtures/file-status.json"))?;
    for (index, row) in cases.iter().enumerate() {
        let id = index as i64 + 1;
        let mut extra = json!({
            "file":{"id":1,"name":"file","size":3,"modified":10,"image":row["image"]==true},
            "image_acknowledged":row["ack"]==true,
            "outbox_managed":row["managed"]==true,"interrupted":row["interrupted"]==true
        });
        if row["members"].is_array() {
            extra["group_share"] = json!({"room":"test","post":"p","member":"m","durable":true,
                                           "auto_until":row["until"].as_i64().unwrap_or(0)});
        }
        card(
            &db,
            id,
            row["outgoing"] == true,
            row["stage"].as_str().unwrap(),
            extra,
        )
        .await?;
        if let Some(members) = row["members"].as_array() {
            let member = json!({"id":"m","nick":"test","joined":true});
            let mut deliveries:Vec<Value> = members.iter().enumerate().map(|(i,status)|{
                json!({"member":member,"uid":i.to_string(),"status":status,"individual":row["shared"]!=true})
            }).collect();
            deliveries.push(json!({"member":member,"uid":null,"status":"failed"}));
            let details = json!({"author":member,"id":"p","mentions":[],"deliveries":deliveries});
            sqlx::query("INSERT INTO message_context_json(id,details) VALUES(?,?)")
                .bind(id)
                .bind(details.to_string())
                .execute(&db.0)
                .await?;
        }
    }
    for (status, name) in [
        (FileStatus::Active, "active"),
        (FileStatus::Attention, "attention"),
        (FileStatus::Completed, "completed"),
    ] {
        let expected: Vec<_> = cases
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, row)| row["tab"] == name)
            .map(|(index, _)| index as i64 + 1)
            .collect();
        assert_eq!(ids(&db, status).await?, expected, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn direct_tabs_separate_incoming_offers_from_automatic_and_final_states() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("tabs.db")).await?;
    for (id, outgoing, stage, extra) in [
        (1, false, "waiting", json!({})),
        (2, true, "waiting", json!({})),
        (3, false, "queued", json!({})),
        (4, true, "transferring", json!({"paused":true})),
        (5, false, "failed", json!({"retained":1})),
        (6, true, "cancelled", json!({"interrupted":true})),
        (
            7,
            true,
            "cancelled",
            json!({"interrupted":true,"outbox_managed":true}),
        ),
        (8, false, "cancelled", json!({})),
        (9, false, "rejected", json!({})),
        (10, true, "expired", json!({})),
        (11, true, "completed", json!({})),
    ] {
        card(&db, id, outgoing, stage, extra).await?;
    }
    let filter: FileFilter = serde_json::from_str(r#"{"status":"attention","outgoing":false}"#)?;
    assert_eq!(db.file_page(filter).await?.len(), 2);
    assert_eq!(ids(&db, FileStatus::Attention).await?, [6, 5, 1]);
    assert_eq!(ids(&db, FileStatus::Active).await?, [4, 3, 2]);
    assert_eq!(ids(&db, FileStatus::Completed).await?, [11]);
    assert_eq!(ids(&db, FileStatus::All).await?.len(), 11);
    assert_eq!(ids(&db, FileStatus::Interrupted).await?, [7, 6, 5]);
    Ok(())
}

#[tokio::test]
async fn classic_images_need_confirmation_to_count_as_sent_without_a_download() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("images.db")).await?;
    let file = json!({"id":1,"name":"图.png","size":3,"modified":10,"image":true});
    for (id, stage, ack, done) in [
        (1, "waiting", true, 0),
        (2, "expired", true, 0),
        (3, "cancelled", true, 0),
        (4, "waiting", false, 0),
        (5, "expired", false, 0),
        (6, "cancelled", false, 0),
        (7, "cancelled", true, 1),
    ] {
        card(
            &db,
            id,
            true,
            stage,
            json!({
                "file":file,"image_acknowledged":ack,"done":done,
                "classic_document":"doc","interrupted":stage=="cancelled"
            }),
        )
        .await?;
    }
    assert_eq!(ids(&db, FileStatus::Completed).await?, [3, 2, 1]);
    assert_eq!(ids(&db, FileStatus::Active).await?, [4]);
    assert_eq!(ids(&db, FileStatus::Attention).await?, [7]);
    Ok(())
}

#[tokio::test]
async fn mixed_group_cards_use_member_outcomes_and_automatic_deadlines() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("groups.db")).await?;
    let future = 4_102_444_800_i64;
    for (id, states, individual, until) in [
        (1, ["sent", "delivered"], false, 0),
        (2, ["failed", "pending"], true, future),
        (3, ["queued", "changed"], true, future),
        (4, ["cancelled", "rejected"], true, future),
        (5, ["offline", "interrupted"], true, future),
        (6, ["offline", "pending"], false, future),
        (7, ["sent", "interrupted"], true, 1),
        (8, ["queued", "pending"], false, 0),
        (9, ["delivered", "cancelled"], true, 0),
    ] {
        card(&db, id, true, "failed", json!({
           "group_share":{"room":"nwt:g","post":"p","member":"m","durable":true,"auto_until":until}
        })).await?;
        let member = json!({"id":"m","nick":"test","joined":true});
        let details = json!({
            "author":member,"id":"p","mentions":[],
            "deliveries":[
                {"member":member,"uid":"a","status":states[0],"individual":individual},
                {"member":member,"uid":"b","status":states[1],"individual":individual},
                {"member":member,"uid":null,"status":"failed"}
            ]
        });
        sqlx::query("INSERT INTO message_context_json(id,details) VALUES(?,?)")
            .bind(id)
            .bind(details.to_string())
            .execute(&db.0)
            .await?;
    }
    assert_eq!(ids(&db, FileStatus::Attention).await?, [7, 6, 3, 2]);
    assert_eq!(ids(&db, FileStatus::Active).await?, [8, 5]);
    assert_eq!(ids(&db, FileStatus::Completed).await?, [1]);
    Ok(())
}

#[tokio::test]
async fn old_offers_survive_live_initialization_and_filtering_before_pagination() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("pages.db")).await?;
    card(&db, 1, false, "waiting", json!({})).await?;
    for id in 2..=101 {
        card(&db, id, true, "completed", json!({})).await?;
    }
    assert_eq!(ids(&db, FileStatus::All).await?.len(), 100);
    assert_eq!(ids(&db, FileStatus::Attention).await?, [1]);
    assert!(ids(&db, FileStatus::Active).await?.is_empty());
    assert_eq!(db.recent_transfers().await?.last().unwrap().id, 1);
    Ok(())
}

#[tokio::test]
async fn crash_recovery_only_marks_the_interrupted_attempt_linked_by_uid() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("reopen.db");
    let db = History::open(&path).await?;
    for id in [1, 2] {
        card(&db, id, true, "waiting", json!({})).await?;
    }
    sqlx::raw_sql(
        "INSERT INTO outbox(id,thread,identity,body,state) VALUES(3,'direct','file:secure:x','样例.txt','sending');
         INSERT INTO outbox_files(id,snapshot,transfer_uid,attempts,recover) VALUES(3,'{}','1',1,1);"
    ).execute(&db.0).await?;
    db.close().await;
    let db = History::open(&path).await?;
    assert!(db.transfer("1").await?.outbox_managed);
    assert!(!db.transfer("2").await?.outbox_managed);
    assert_eq!(ids(&db, FileStatus::Attention).await?, [2]);
    assert_eq!(ids(&db, FileStatus::Interrupted).await?, [2, 1]);
    Ok(())
}
