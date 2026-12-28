use crate::{Error, History, PAGE_SIZE, Page, Result, message};

impl History {
    /// Local midnight boundaries are computed by the desktop, including DST.
    /// The two neighboring timestamps let users skip gaps without a table scan.
    pub async fn history_day(
        &self,
        key: &str,
        start: i64,
        end: i64,
    ) -> Result<(Option<i64>, i64, Option<i64>, Option<i64>)> {
        if !matches!(end.checked_sub(start), Some(1..=172_800_000)) {
            return Err(Error::Missing);
        }
        Ok(sqlx::query_as(
            "SELECT
              (SELECT id FROM messages WHERE thread=?1 AND sent_at>=?2 AND sent_at<?3 ORDER BY sent_at,id LIMIT 1),
              (SELECT count(*) FROM messages WHERE thread=?1 AND sent_at>=?2 AND sent_at<?3),
              (SELECT max(sent_at) FROM messages WHERE thread=?1 AND sent_at<?2),
              (SELECT min(sent_at) FROM messages WHERE thread=?1 AND sent_at>=?3)"
        ).bind(key).bind(start).bind(end).fetch_one(&self.0).await?)
    }

    pub async fn history_after(&self, key: &str, after: i64) -> Result<Page> {
        let rows = sqlx::query(
            "SELECT * FROM message_details WHERE thread=? AND id>? ORDER BY id LIMIT ?",
        )
        .bind(key)
        .bind(after)
        .bind(PAGE_SIZE + 1)
        .fetch_all(&self.0)
        .await?;
        Ok(Page {
            more: rows.len() > PAGE_SIZE as usize,
            messages: rows
                .iter()
                .take(PAGE_SIZE as usize)
                .map(message)
                .collect::<Result<_>>()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{History, Result, Search};
    /// Run in release: compares plaintext with SQLCipher and times the
    /// one-time conversion of the plaintext file.
    #[tokio::test]
    #[ignore = "writes isolated 100k-message databases"]
    async fn hundred_thousand_messages() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain.db");
        hundred_thousand(&plain, None).await?;
        let key = crate::Key::new([7; 32]);
        hundred_thousand(&dir.path().join("encrypted.db"), Some(&key)).await?;
        let start = std::time::Instant::now();
        let db = History::open_encrypted(&plain, &key).await?;
        println!(
            "convert 100k plaintext ({} bytes) to SQLCipher: {:?}",
            std::fs::metadata(&plain).unwrap().len(),
            start.elapsed()
        );
        assert_eq!(db.threads().await?[0].unread, 100000);
        db.close().await;
        Ok(())
    }

    async fn hundred_thousand(file: &std::path::Path, key: Option<&crate::Key>) -> Result<()> {
        use std::time::Instant;
        let db = History::connect(file, key).await?;
        let seed = Instant::now();
        let peer = utalk_domain::Peer::nwt_device("192.0.2.1:2425".parse().unwrap());
        sqlx::query("INSERT INTO conversations(thread,peer_json) VALUES('large',?)")
            .bind(serde_json::to_string(&peer)?)
            .execute(&db.0)
            .await?;
        sqlx::raw_sql(
            "WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<100000)
             INSERT INTO messages(id,thread,packet,body,sent_at)
             SELECT n,'large',cast(n AS text),'群消息 '||n,n*60000 FROM ids;",
        )
        .execute(&db.0)
        .await?;
        db.close().await;
        let reopen = Instant::now();
        let db = History::connect(file, key).await?;
        let start = Instant::now();
        for day in 1..=50i64 {
            let t = day * 86_400_000;
            let (first, count, _, _) = db.history_day("large", t, t + 86_400_000).await?;
            let id = t / 60000;
            assert_eq!((first, count), (Some(id), 1440));
            let page = db.around("large", id).await?;
            assert_eq!(page.messages[24].id, id);
            let after = db
                .history_after("large", page.messages.last().unwrap().id)
                .await?;
            assert_eq!(after.messages[0].id, id + 26);
            assert!(after.more);
        }
        let search = Instant::now();
        let hits = db
            .search(Search {
                query: "群消息 80000".into(),
                ..Search::default()
            })
            .await?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].message.id, 80000);
        let threads = Instant::now();
        assert_eq!(db.threads().await?[0].unread, 100000);
        println!(
            "100k synthetic messages ({}): seed {:?}, reopen {:?}, 50x(date+context+after) {:?}, search {:?}, threads {:?}",
            if key.is_some() {
                "SQLCipher"
            } else {
                "plaintext"
            },
            reopen - seed,
            start - reopen,
            search - start,
            threads - search,
            threads.elapsed()
        );
        db.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn local_dates_are_half_open_scoped_and_order_ties_by_id() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("calendar.db")).await?;
        sqlx::raw_sql(
            "INSERT INTO conversations(thread,peer_json) VALUES ('x','{}'),('y','{}');
             INSERT INTO messages(id,thread,body,packet,sent_at) VALUES
             (1,'x','early','1',10),(2,'y','unrelated','2',15),
             (3,'x','exact','3',20),(4,'x','same','4',20),(5,'x','next','5',30);",
        )
        .execute(&db.0)
        .await?;
        assert_eq!(
            db.history_day("x", 11, 20).await?,
            (None, 0, Some(10), Some(20))
        );
        assert_eq!(
            db.history_day("x", 20, 30).await?,
            (Some(3), 2, Some(10), Some(30))
        );
        assert_eq!(
            db.history_day("y", 20, 30).await?,
            (None, 0, Some(15), None)
        );
        assert!(db.history_day("x", i64::MIN, i64::MAX).await.is_err());
        assert_eq!(db.history_after("x", 1).await?.messages[0].id, 3);
        assert_eq!(db.unread_total().await?, 5);
        db.close().await;
        Ok(())
    }
}
