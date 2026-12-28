//! Personal preferences stay on this installation. No wire identifiers or paths.
use super::{Error, History, Result};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Phrase {
    pub id: i64,
    pub category: String,
    pub body: String,
}
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Mark {
    pub key: String,
    pub id: i64,
    pub excerpt: String,
    pub pinned: bool,
    pub due: Option<i64>,
    pub notified: bool,
    pub action: Option<String>,
}
#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Marker {
    FinishAction,
    Pin { pinned: bool },
    Remind { due: Option<i64> },
}

impl History {
    pub async fn phrases(&self) -> Result<Vec<Phrase>> {
        sqlx::query("SELECT * FROM quick_replies ORDER BY category,id")
            .fetch_all(&self.0)
            .await?
            .iter()
            .map(|r| {
                Ok(Phrase {
                    id: r.try_get("id")?,
                    category: r.try_get("category")?,
                    body: r.try_get("body")?,
                })
            })
            .collect()
    }
    pub async fn save_phrase(&self, id: Option<i64>, category: &str, body: &str) -> Result<()> {
        let (category, body) = (category.trim(), body.trim());
        if category.is_empty()
            || category.chars().count() > 24
            || category.chars().any(char::is_control)
            || body.is_empty()
            || body.chars().count() > 1000
            || body.contains('\0')
        {
            return Err(Error::InvalidPhrase);
        }
        if let Some(id)=id {
            if sqlx::query("UPDATE quick_replies SET category=?,body=? WHERE id=?")
                .bind(category).bind(body).bind(id).execute(&self.0).await?.rows_affected()==0 {
                return Err(Error::Missing);
            }
        } else if sqlx::query("INSERT INTO quick_replies(category,body) SELECT ?,? WHERE (SELECT count(*) FROM quick_replies)<200")
            .bind(category).bind(body).execute(&self.0).await?.rows_affected()==0 {
            return Err(Error::InvalidPhrase);
        }
        Ok(())
    }
    pub async fn remove_phrase(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM quick_replies WHERE id=?")
            .bind(id)
            .execute(&self.0)
            .await?;
        Ok(())
    }
    pub async fn marks(&self) -> Result<Vec<Mark>> {
        sqlx::query(
            "SELECT m.id,thread,substr(body,1,120) AS excerpt,pinned,due,notified,NULL AS action
                     FROM message_marks r JOIN message_details m ON m.id=r.id
                     WHERE recalled=0
                     UNION ALL
                     SELECT m.id,thread,substr(body,1,120),0,due,notified,title
                     FROM message_actions r JOIN message_details m ON m.id=r.id
                     WHERE recalled=0 ORDER BY due,1",
        )
        .fetch_all(&self.0)
        .await?
        .iter()
        .map(|r| {
            Ok(Mark {
                key: r.try_get("thread")?,
                id: r.try_get("id")?,
                excerpt: r.try_get("excerpt")?,
                pinned: r.try_get("pinned")?,
                due: r.try_get("due")?,
                notified: r.try_get("notified")?,
                action: r.try_get("action")?,
            })
        })
        .collect()
    }
    pub async fn set_mark(&self, key: &str, id: i64, change: Marker) -> Result<()> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM message_details WHERE thread=? AND id=? AND recalled=0)",
        )
        .bind(key)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(Error::Missing);
        }
        match change {
            Marker::FinishAction => {
                sqlx::query("DELETE FROM message_actions WHERE id=?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            Marker::Pin { pinned } => {
                if pinned {
                    sqlx::query("UPDATE message_marks SET pinned=0 WHERE pinned=1 AND id IN (SELECT id FROM messages WHERE thread=?)")
                        .bind(key).execute(&mut *tx).await?;
                }
                sqlx::query("INSERT INTO message_marks(id,pinned) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET pinned=excluded.pinned")
                    .bind(id).bind(pinned).execute(&mut *tx).await?;
            }
            Marker::Remind { due } => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64;
                if due.is_some_and(|at| at <= now || at > 253402300799999) {
                    return Err(Error::InvalidReminder);
                }
                sqlx::query("INSERT INTO message_marks(id,due) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET due=excluded.due,notified=0")
                    .bind(id).bind(due).execute(&mut *tx).await?;
            }
        }
        sqlx::query("DELETE FROM message_marks WHERE pinned=0 AND due IS NULL")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// One local task per message. A second approval may not overwrite it or the user's reminder.
    pub async fn add_action(
        &self,
        key: &str,
        id: i64,
        title: &str,
        due: Option<i64>,
    ) -> Result<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        if title.trim().is_empty()
            || title.chars().count() > 200
            || title.chars().any(char::is_control)
            || due.is_some_and(|at| at <= now || at > 253402300799999)
        {
            return Err(Error::InvalidReminder);
        }
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO message_actions(id,title,due)
            SELECT id,?,? FROM message_details WHERE thread=? AND id=? AND recalled=0",
        )
        .bind(title.trim())
        .bind(due)
        .bind(key)
        .bind(id)
        .execute(&self.0)
        .await?
        .rows_affected();
        if inserted == 0 {
            return Err(Error::Missing);
        }
        Ok(())
    }

    pub async fn take_due(&self, now: i64) -> Result<bool> {
        // Keep the idle tray timer read-only when neither type of mark is due.
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM message_marks WHERE notified=0 AND due<=?1)
            OR EXISTS(SELECT 1 FROM message_actions WHERE notified=0 AND due<=?1)",
        )
        .bind(now)
        .fetch_one(&self.0)
        .await?
        {
            return Ok(false);
        }
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let reminders =
            sqlx::query("UPDATE message_marks SET notified=1 WHERE notified=0 AND due<=?")
                .bind(now)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        let actions =
            sqlx::query("UPDATE message_actions SET notified=1 WHERE notified=0 AND due<=?")
                .bind(now)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        tx.commit().await?;
        Ok(reminders + actions > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{History, Marker};
    #[tokio::test]
    async fn phrases_survive_reopen_and_deleting_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let db = History::open(&path).await.unwrap();
        let defaults = db.phrases().await.unwrap();
        assert_eq!(defaults.len(), 3);
        for p in defaults {
            db.remove_phrase(p.id).await.unwrap();
        }
        db.0.close().await;
        let db = History::open(&path).await.unwrap();
        assert!(db.phrases().await.unwrap().is_empty());
        assert!(db.save_phrase(None, "", "bad").await.is_err());
        assert!(db.save_phrase(None, "a", &"好".repeat(1001)).await.is_err());
        db.save_phrase(None, "进度", "收到").await.unwrap();
        let id = db.phrases().await.unwrap()[0].id;
        db.save_phrase(Some(id), "进度", "收到\n谢谢")
            .await
            .unwrap();
        db.0.close().await;
        assert_eq!(
            History::open(&path).await.unwrap().phrases().await.unwrap()[0].body,
            "收到\n谢谢"
        );
    }

    #[tokio::test]
    async fn pin_swap_preserves_reminders_and_recall_and_delete_clear_both() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let db = History::open(&path).await.unwrap();
        sqlx::raw_sql("INSERT INTO conversations(thread,peer_json) VALUES('a','{}'),('b','{}');
            INSERT INTO messages(id,thread,packet,body,sent_at) VALUES(1,'a','1','ok hidden',1),(2,'a','2','2',2),(3,'b','3','3',3);
            INSERT INTO nwt_promotion VALUES(1,2);
            INSERT INTO message_context(id) VALUES(1),(2),(3);").execute(&db.0).await.unwrap();
        let pin = || Marker::Pin { pinned: true };
        assert!(db.set_mark("b", 1, pin()).await.is_err());
        db.set_mark("a", 1, pin()).await.unwrap();
        db.set_mark("b", 3, pin()).await.unwrap();
        let at = 4102444800000;
        let remind = |due| Marker::Remind { due };
        assert!(db.set_mark("a", 1, remind(Some(1))).await.is_err());
        db.set_mark("a", 1, remind(Some(at))).await.unwrap();
        db.set_mark("a", 2, pin()).await.unwrap();
        db.0.close().await;
        let db = History::open(&path).await.unwrap();
        assert!(!db.take_due(at - 1).await.unwrap());
        assert!(db.take_due(at).await.unwrap());
        assert!(!db.take_due(at).await.unwrap());
        let all = db.marks().await.unwrap();
        assert_eq!(all.len(), 3);
        assert!(all[0].pinned && all[1].pinned && !all[2].pinned && all[2].notified);
        assert_eq!(all[2].excerpt, "ok");
        db.set_mark("a", 1, remind(Some(at + 1))).await.unwrap();
        assert!(db.take_due(at + 1).await.unwrap());
        db.set_mark("b", 3, remind(Some(at))).await.unwrap();
        db.set_mark("b", 3, remind(None)).await.unwrap();
        db.add_action("a", 1, "回电", None).await.unwrap();
        assert!(db.add_action("a", 1, "重复", None).await.is_err());
        db.add_action("a", 2, "复核", Some(at)).await.unwrap();
        sqlx::raw_sql(
            "UPDATE message_context SET recalled=1 WHERE id=1; DELETE FROM messages WHERE id=2;",
        )
        .execute(&db.0)
        .await
        .unwrap();
        assert!(db.set_mark("a", 1, pin()).await.is_err());
        assert!(db.add_action("a", 1, "已撤回", None).await.is_err());
        let left = db.marks().await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM message_actions")
                .fetch_one(&db.0)
                .await
                .unwrap(),
            0
        );
        assert_eq!(left.len(), 1);
        assert!(left[0].pinned && left[0].due.is_none());
    }
}
