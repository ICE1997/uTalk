//! Run with scripts/test-transfer-performance.ps1. No live history or network.
use super::*;
use serde_json::json;
use std::time::Instant;

const COUNT: i64 = 10_000;
const EVERY: i64 = 80; // 125 attention rows across two result pages

async fn seed(db: &History) -> Result<()> {
    let mut tx = db.0.begin().await?;
    sqlx::raw_sql(
        "INSERT INTO conversations(thread,peer_json) VALUES('room:test','{}');
         WITH RECURSIVE seq(n) AS (
            SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<10000
         )
         INSERT INTO message_rows(id,thread,packet,body,sent_at,status)
         SELECT n,'room:test',n,'[文件]',n,CASE WHEN n%80=0 THEN 'timeout' ELSE 'delivered' END
         FROM seq;",
    )
    .execute(&mut *tx)
    .await?;
    let data = json!({
        "uid":"1","packet":1,"addr":"127.0.0.1:2425",
        "file":{"id":1,"name":"样例.bin","size":3,"modified":10,"image":false},
        "done":3,"outgoing":true,"stage":"completed",
        "group_share":{"room":"test","member":"m","post":"p","durable":true}
    });
    sqlx::query(
        "INSERT INTO attachment_json(message_id,uid,data)
         SELECT id,id,json_set(?1,'$.uid',CAST(id AS TEXT),'$.packet',id,'$.file.name','样例-'||id||'.bin')
         FROM messages",
    ).bind(data.to_string()).execute(&mut *tx).await?;

    let deliveries: Vec<_> = (0..8)
        .map(|i| {
            json!({"member":{"id":i.to_string(),"nick":"测试成员","joined":true},
               "uid":format!("transfer-{i}"),"status":"delivered","individual":true})
        })
        .collect();
    let mut details =
        json!({"author":deliveries[0]["member"],"id":"p","mentions":[],"deliveries":deliveries});
    let completed = details.to_string();
    details["deliveries"][7]["status"] = json!("failed");
    sqlx::query(
        "INSERT INTO message_context_json(id,details)
         SELECT id, CASE WHEN id%?1=0 THEN ?2 ELSE ?3 END FROM messages",
    )
    .bind(EVERY)
    .bind(details.to_string())
    .bind(completed)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn page(
    db: &History,
    status: FileStatus,
    before: Option<i64>,
    query: &str,
) -> Result<(Vec<i64>, u128)> {
    let start = Instant::now();
    let rows = db
        .file_page(FileFilter {
            status,
            before,
            query: query.to_owned(),
            ..Default::default()
        })
        .await?;
    let micros = start.elapsed().as_micros();
    assert!(
        rows.iter()
            .all(|r| r.details.as_ref().unwrap().deliveries.len() == 8)
    );
    Ok((rows.into_iter().map(|r| r.id).collect(), micros))
}

#[tokio::test]
#[ignore = "10,000 synthetic group attachments, sparse status pagination"]
async fn group_file_pages_benchmark() -> Result<()> {
    let root = tempfile::tempdir().unwrap();
    let db = History::open(&root.path().join("files.db")).await?;
    seed(&db).await?;
    let (all, first) = page(&db, FileStatus::All, None, "").await?;
    assert_eq!(all, (COUNT - 99..=COUNT).rev().collect::<Vec<_>>());
    let (next, more) = page(&db, FileStatus::All, all.last().copied(), "").await?;
    assert_eq!(next, (COUNT - 199..=COUNT - 100).rev().collect::<Vec<_>>());
    let (mut sparse, attention) = page(&db, FileStatus::Attention, None, "").await?;
    assert_eq!(sparse.len(), 100);
    let (rest, older) = page(&db, FileStatus::Attention, sparse.last().copied(), "").await?;
    sparse.extend(rest);
    let expected: Vec<_> = (1..=COUNT / EVERY).rev().map(|n| n * EVERY).collect();
    assert_eq!(sparse, expected);
    let (empty, active) = page(&db, FileStatus::Active, None, "").await?;
    assert!(empty.is_empty());
    let (matches, search) = page(&db, FileStatus::Attention, None, "样例-8").await?;
    assert_eq!(
        matches,
        expected
            .into_iter()
            .filter(|n| n.to_string().starts_with('8'))
            .collect::<Vec<_>>()
    );
    println!(
        "group_files rows={COUNT} members=8 first_us={first} more_us={more} attention_us={attention} older_us={older} active_us={active} search_us={search}"
    );
    db.close().await;
    Ok(())
}
