//! 群成员变更、文字任务撤销和附件任务撤销共用一个事务。
use crate::{History, Result, room_text};
use sqlx::SqliteConnection;
use utalk_domain::{
    Seat,
    rooms::{Book, State},
};

impl History {
    pub async fn book(&self) -> Result<Book> {
        let me = sqlx::query_scalar("SELECT device FROM installation WHERE singleton=1")
            .fetch_one(&self.0)
            .await?;
        let rows: Vec<String> = sqlx::query_scalar("SELECT data FROM rooms ORDER BY rowid DESC")
            .fetch_all(&self.0)
            .await?;
        let mut book = Book {
            me,
            ..Default::default()
        };
        for row in rows {
            let seat: Seat = serde_json::from_str(&row)?;
            book.seats.insert(seat.room.id.clone(), seat);
        }
        Ok(book)
    }

    pub(crate) async fn roster(&self, seat: &Seat) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query(
            "INSERT INTO rooms(id,data) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
        )
        .bind(&seat.room.id)
        .bind(serde_json::to_string(seat)?)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE conversations SET peer_json=? WHERE thread=?")
            .bind(serde_json::to_string(&seat.peer())?)
            .bind(seat.key())
            .execute(&mut *tx)
            .await?;

        room_text::revoke(&mut tx, seat).await?;
        revoke_classic_attachments(&mut tx, seat).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// 经典版重连时，尚未同步的成员表可能为空，不能据此取消所有任务。
/// 已确认离群的成员即使再次入群，也不能恢复以前的投递授权。
async fn revoke_classic_attachments(connection: &mut SqliteConnection, seat: &Seat) -> Result<()> {
    let Some(native) = &seat.native else {
        return Ok(());
    };
    if !native.synced && seat.state == State::Active {
        return Ok(());
    }
    let still_joined = seat.state == State::Active && seat.room.joined(&seat.me);
    let allowed: Vec<&str> = seat
        .room
        .members
        .iter()
        .filter(|member| still_joined && member.joined)
        .map(|member| member.id.as_str())
        .collect();

    let removed: Vec<(i64, i64, String)> = sqlx::query_as(
        "DELETE FROM group_jobs WHERE message_id IN (SELECT id FROM messages WHERE thread=?)
         AND member NOT IN (SELECT value FROM json_each(?)) RETURNING message_id,position,state",
    )
    .bind(seat.key())
    .bind(serde_json::to_string(&allowed)?)
    .fetch_all(&mut *connection)
    .await?;

    for (message_id, position, state) in removed {
        if matches!(
            state.as_str(),
            "queued" | "claimed" | "pending" | "offline" | "interrupted" | "failed"
        ) {
            cancel_recipient(connection, message_id, position).await?;
        }
    }
    Ok(())
}

async fn cancel_recipient(
    connection: &mut SqliteConnection,
    message_id: i64,
    position: i64,
) -> Result<()> {
    sqlx::query("UPDATE message_context SET details=json_set(details,?,'cancelled') WHERE id=?")
        .bind(format!("$.deliveries[{position}].status"))
        .bind(message_id)
        .execute(&mut *connection)
        .await?;

    // 旧版群文件卡片只投影第一位成员的传输。取消其他成员不能改动这张卡片。
    if position == 0 {
        sqlx::query(
            "UPDATE attachments SET data=json_set(data,'$.stage','cancelled')
             WHERE message_id=? AND json_extract(data,'$.stage')='queued'",
        )
        .bind(message_id)
        .execute(&mut *connection)
        .await?;
    }
    sqlx::query(
        "UPDATE messages SET status='timeout' WHERE id=? AND status='pending' AND NOT EXISTS
         (SELECT 1 FROM group_jobs WHERE message_id=? AND state IN ('queued','pending','claimed'))",
    )
    .bind(message_id)
    .bind(message_id)
    .execute(connection)
    .await?;
    Ok(())
}
