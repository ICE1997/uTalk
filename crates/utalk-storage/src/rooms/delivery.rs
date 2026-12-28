//! 单个成员回执、附件进度和整条消息必须在同一事务内更新。
use super::status::{GroupStatus, MemberStatus};
use crate::{Error, History, Message, Result, message};
use sqlx::SqliteConnection;
use utalk_domain::{Transfer, rooms::Delivery};

impl History {
    pub(crate) async fn delivered_to(
        &self,
        key: &str,
        message_id: i64,
        index: usize,
        status: MemberStatus,
        transfer: Option<&Transfer>,
    ) -> Result<Message> {
        // 在读出明细前锁定写事务，防止两个成员的回执互相覆盖。
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let row =
            sqlx::query("SELECT * FROM message_details WHERE thread=? AND id=? AND recalled=0")
                .bind(key)
                .bind(message_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(Error::Missing)?;
        let mut msg = message(&row)?;
        let details = msg.details.as_mut().ok_or(Error::Missing)?;
        let member = details.deliveries.get_mut(index).ok_or(Error::Missing)?;
        if !status.apply(member, transfer) {
            return Ok(msg);
        }
        update_member_job(&mut tx, message_id, index, member, status, transfer).await?;

        // 群附件共用一张卡片，只有卡片对应的 UID 可以更新附件本身。
        if let Some(item) = transfer
            && msg
                .transfer
                .as_ref()
                .is_some_and(|first| first.uid == item.uid)
        {
            sqlx::query("UPDATE attachment_json SET data=? WHERE uid=?")
                .bind(serde_json::to_string(item)?)
                .bind(&item.uid)
                .execute(&mut *tx)
                .await?;
            msg.transfer = Some(Box::new(item.clone()));
        }

        let aggregate = GroupStatus::aggregate(&details.deliveries);
        msg.status = Some(aggregate.as_str().into());
        let member = &details.deliveries[index];
        sqlx::query(
            "UPDATE message_deliveries SET status=?,individual=?,uid=?,summary=?
             WHERE message_id=? AND position=?",
        )
        .bind(&member.status)
        .bind(member.individual)
        .bind(&member.uid)
        .bind(
            member
                .summary
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .bind(message_id)
        .bind(index as i64)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE messages SET status=? WHERE id=?")
            .bind(aggregate.legacy_column())
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(msg)
    }
}

async fn update_member_job(
    connection: &mut SqliteConnection,
    message_id: i64,
    index: usize,
    member: &Delivery,
    status: MemberStatus,
    transfer: Option<&Transfer>,
) -> Result<()> {
    if let Some(uid) = &member.uid {
        sqlx::query(
            "UPDATE group_jobs SET state=?,individual=?,addr=coalesce(addr,?),generation=generation+1
             WHERE uid=? AND message_id=?",
        )
        .bind(status.as_str())
        .bind(member.individual)
        .bind(transfer.map(|item| item.addr.to_string()))
        .bind(uid)
        .bind(message_id)
        .execute(connection)
        .await?;
    } else if status == MemberStatus::Delivered {
        sqlx::query("DELETE FROM room_text_jobs WHERE message_id=? AND position=?")
            .bind(message_id)
            .bind(index as i64)
            .execute(connection)
            .await?;
    }
    Ok(())
}
