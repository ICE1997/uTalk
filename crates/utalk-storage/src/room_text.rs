//! Room text is a single historical message. Grants, sequence guards and
//! identity pins are local only, and never reconstructed from a backup.
use super::{Error, History, Message, Result, message, new_id};
use serde::Serialize;
use sqlx::Row;
use std::collections::HashMap;
use utalk_domain::{
    Peer, Seat,
    rooms::{Details, Post, State, TextIdentity, TextResult, TextRetry},
};

#[cfg(test)]
mod tests;

pub(crate) struct Authorization {
    pub owner: String,
    pub automatic: bool,
    pub identities: HashMap<String, TextIdentity>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "RoomTextTask"))]
pub struct Task {
    pub key: String,
    pub id: i64,
    pub member: String,
    pub nick: String,
    pub room: String,
    pub text: String,
    pub at: i64,
    pub status: String,
    pub auto_until: i64,
    #[serde(skip)]
    generation: i64,
}

// Keep the pending-thread filter and the per-message retry dialog in sync.
// Automatic retries additionally require an unexpired grant below.
pub(super) const REVIEWABLE_JOBS: &str = "
    FROM room_text_jobs j JOIN messages m ON m.id=j.message_id
    JOIN message_context x ON x.id=m.id JOIN conversations c ON c.thread=m.thread
    JOIN message_deliveries d ON d.message_id=j.message_id AND d.position=j.position
    WHERE j.claim IS NULL AND x.recalled=0 AND m.outgoing=1
        AND d.status IN ('offline','failed')";

pub(super) async fn record(
    tx: &mut sqlx::SqliteConnection,
    id: i64,
    at: i64,
    key: &str,
    details: &Details,
    mut grant: Authorization,
) -> Result<()> {
    for (position, d) in details.deliveries.iter().enumerate() {
        if !matches!(d.status.as_str(), "pending" | "failed" | "offline") {
            continue;
        }
        let mut identity = grant.identities.remove(&d.member.id);
        let mut auto_until = if d.status == "offline" && grant.automatic {
            at + 86_400_000
        } else {
            0
        };
        if identity.is_none() {
            // Pin the last unambiguous address (including any established
            // fingerprint). Multiple historical endpoints require manual review.
            let candidates: Vec<String> = sqlx::query_scalar(if key.starts_with("room:nwt:") {
                "SELECT peer_json FROM nwt_contacts WHERE nwt_uid=?1 AND addr NOT LIKE 'offline:%'
                 UNION ALL
                 SELECT DISTINCT peer_json FROM conversations WHERE node=?1
                 LIMIT 2"
            } else {
                "SELECT DISTINCT peer_json FROM conversations WHERE node=? LIMIT 2"
            })
            .bind(&d.member.id)
            .fetch_all(&mut *tx)
            .await?;
            if let [json] = candidates.as_slice() {
                let p: Peer = serde_json::from_str(json)?;
                identity = Some(TextIdentity {
                    addr: p.addr,
                    fingerprint: p.fingerprint,
                });
            } else if !candidates.is_empty() {
                auto_until = 0;
            }
        }
        sqlx::query(
            "INSERT INTO room_text_jobs(message_id,position,member,owner,identity,auto_until)
            VALUES(?,?,?,?,?,?)",
        )
        .bind(id)
        .bind(position as i64)
        .bind(&d.member.id)
        .bind(&grant.owner)
        .bind(identity.map(|v| serde_json::to_string(&v)).transpose()?)
        .bind(auto_until)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

// A process exit after claiming but before writing a result is ambiguous.
// A new presence notification must never turn that ambiguity into a resend.
pub(super) async fn recover(tx: &mut sqlx::SqliteConnection) -> Result<()> {
    let abandoned: Vec<(i64,i64)> = sqlx::query_as(
        "UPDATE room_text_jobs SET claim=NULL,auto_until=0 WHERE claim IS NOT NULL RETURNING message_id,position"
    ).fetch_all(&mut *tx).await?;
    for (id, pos) in abandoned {
        set_state(tx, id, pos, "failed").await?;
    }
    Ok(())
}

pub(super) async fn revoke(tx: &mut sqlx::SqliteConnection, seat: &Seat) -> Result<()> {
    if seat.state == State::Active && seat.native.as_ref().is_some_and(|c| !c.synced) {
        return Ok(());
    }
    let active = seat.state == State::Active && seat.room.joined(&seat.me);
    let allowed: Vec<&str> = seat
        .room
        .members
        .iter()
        .filter(|m| active && m.joined && m.id != seat.me)
        .map(|m| m.id.as_str())
        .collect();
    let revoked: Vec<(i64,i64)> = sqlx::query_as(
        "DELETE FROM room_text_jobs WHERE message_id IN (SELECT id FROM messages WHERE thread=?)
         AND (owner<>? OR member NOT IN (SELECT value FROM json_each(?))) RETURNING message_id,position"
    ).bind(seat.key()).bind(&seat.room.owner).bind(serde_json::to_string(&allowed)?).fetch_all(&mut *tx).await?;
    for (id, pos) in revoked {
        set_state(tx, id, pos, "cancelled").await?;
    }
    Ok(())
}

async fn set_state(tx: &mut sqlx::SqliteConnection, id: i64, pos: i64, state: &str) -> Result<()> {
    sqlx::query(
        "UPDATE message_deliveries SET status=? WHERE message_id=? AND position=?
         AND message_id IN (SELECT id FROM message_context WHERE recalled=0)",
    )
    .bind(state)
    .bind(id)
    .bind(pos)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE messages SET status=coalesce((SELECT CASE
            WHEN max(status='pending') THEN 'pending'
            WHEN min(status='delivered') THEN 'delivered'
            WHEN min(status IN ('sent','delivered')) THEN 'sent'
            ELSE 'timeout' END FROM message_deliveries WHERE message_id=messages.id),status)
         WHERE id=? AND outgoing=1",
    )
    .bind(id)
    .execute(tx)
    .await?;
    Ok(())
}

impl History {
    pub async fn room_text_submitting(&self, id: i64) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM room_text_jobs WHERE message_id=? AND claim IS NOT NULL)",
        )
        .bind(id)
        .fetch_one(&self.0)
        .await?)
    }

    /// Successful local recall can precede its journal notification.
    pub async fn stop_room_text(&self, key: &str, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM room_text_jobs WHERE message_id IN (SELECT id FROM messages WHERE thread=? AND id=?)")
            .bind(key).bind(id).execute(&self.0).await?;
        Ok(())
    }
    /// A member filter is used only for automatic dispatch. A room filter
    /// permits a second pass when a Classic roster finishes synchronizing.
    pub async fn room_text_tasks(
        &self,
        member: Option<&str>,
        key: Option<&str>,
        auto: bool,
    ) -> Result<Vec<Task>> {
        self.room_text_query(member, key, auto, None).await
    }

    pub async fn room_text_query(
        &self,
        member: Option<&str>,
        key: Option<&str>,
        auto: bool,
        id: Option<i64>,
    ) -> Result<Vec<Task>> {
        let mut query = sqlx::QueryBuilder::new(
            "SELECT m.id,m.thread,m.body,m.sent_at,j.member,j.auto_until,j.generation,
            c.nick AS room,
            d.nick AS nick, d.status AS delivery",
        );
        query.push(REVIEWABLE_JOBS);
        if let Some(id) = id {
            query.push(" AND j.message_id=").push_bind(id);
        }
        if let Some(key) = key {
            query.push(" AND m.thread=").push_bind(key);
        }
        if let Some(member) = member {
            query.push(" AND j.member=").push_bind(member);
        }
        if auto {
            query.push(" AND d.status='offline' AND j.auto_until>unixepoch()*1000");
        }
        let rows = query
            .push(" ORDER BY m.id,j.position")
            .build()
            .fetch_all(&self.0)
            .await?;
        rows.into_iter()
            .map(|r| {
                Ok(Task {
                    key: r.try_get("thread")?,
                    id: r.try_get("id")?,
                    member: r.try_get("member")?,
                    nick: r.try_get("nick")?,
                    room: r.try_get("room")?,
                    text: r.try_get("body")?,
                    at: r.try_get("sent_at")?,
                    status: r.try_get("delivery")?,
                    auto_until: r.try_get("auto_until")?,
                    generation: r.try_get("generation")?,
                })
            })
            .collect()
    }

    pub async fn claim_room_text(
        &self,
        task: &Task,
        auto: bool,
    ) -> Result<Option<(Post, TextRetry)>> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let claim = new_id();
        let Some(r) = sqlx::query(
            "UPDATE room_text_jobs SET claim=?,generation=generation+1
            WHERE message_id=? AND member=? AND generation=? AND claim IS NULL
            AND (?=0 OR auto_until>unixepoch()*1000) RETURNING owner,position,identity,auto_until",
        )
        .bind(&claim)
        .bind(task.id)
        .bind(&task.member)
        .bind(task.generation)
        .bind(auto)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };
        let Some(m) = sqlx::query(
            "SELECT m.*,r.data AS seat FROM message_details m
            JOIN rooms r ON r.id=substr(m.thread,6)
            WHERE m.id=? AND m.thread=? AND m.recalled=0 AND m.outgoing=1 AND m.data IS NULL
            AND (json_extract(m.details,'$.reply') IS NULL OR m.target IS NOT NULL)",
        )
        .bind(task.id)
        .bind(&task.key)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };
        let seat: Seat = serde_json::from_str(m.try_get("seat")?)?;
        let msg = message(&m)?;
        let d = msg.details.ok_or(Error::Missing)?;
        let owner: String = r.try_get("owner")?;
        let pos: i64 = r.try_get("position")?;
        if seat.state != State::Active
            || seat.me != d.author.id
            || seat.room.owner != owner
            || seat.native.as_ref().is_some_and(|n| !n.synced)
            || !seat.room.joined(&seat.me)
            || !seat.room.joined(&task.member)
            || !d.deliveries.get(pos as usize).is_some_and(|v| {
                v.member.id == task.member
                    && v.status == task.status
                    && (v.status == "offline" || (!auto && v.status == "failed"))
            })
        {
            return Ok(None);
        }
        let post = Post {
            room: seat.room.id,
            version: seat.room.version,
            id: d.id,
            text: msg.text,
            reply: d.reply,
            mentions: d.mentions,
        };
        let retry = TextRetry {
            claim,
            member: task.member.clone(),
            author: d.author.id,
            owner,
            identity: r
                .try_get::<Option<&str>, _>("identity")?
                .map(serde_json::from_str)
                .transpose()?,
            deadline: auto.then_some(r.try_get("auto_until")?),
        };
        tx.commit().await?;
        Ok(Some((post, retry)))
    }

    /// A failed preflight never handed bytes to the transport. All other
    /// failures require a person to review the previous outcome.
    pub async fn room_text_failed(
        &self,
        claim: &str,
        uncertain: bool,
    ) -> Result<Option<(String, Message)>> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let Some((id,pos))=sqlx::query_as::<_,(i64,i64)>("UPDATE room_text_jobs SET claim=NULL,
            auto_until=CASE WHEN ? THEN 0 ELSE auto_until END WHERE claim=? RETURNING message_id,position")
            .bind(uncertain).bind(claim).fetch_optional(&mut *tx).await? else{return Ok(None)};
        if uncertain {
            set_state(&mut tx, id, pos, "failed").await?;
        }
        let key: String = sqlx::query_scalar("SELECT thread FROM messages WHERE id=?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        let message = self.get_message(&key, id).await?;
        Ok(Some((key, message)))
    }

    pub(super) async fn text_result(
        &self,
        result: TextResult,
    ) -> Result<Option<(String, Message, usize)>> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let Some((id, pos)) = sqlx::query_as::<_, (i64, i64)>(
            "UPDATE room_text_jobs SET claim=NULL,
            auto_until=0,identity=? WHERE claim=? RETURNING message_id,position",
        )
        .bind(serde_json::to_string(&result.identity)?)
        .bind(result.claim)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };
        let key: String = sqlx::query_scalar("SELECT thread FROM messages WHERE id=?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if result.route.is_none() {
            sqlx::query("DELETE FROM room_text_jobs WHERE message_id=? AND position=?")
                .bind(id)
                .bind(pos)
                .execute(&mut *tx)
                .await?;
        }
        set_state(
            &mut tx,
            id,
            pos,
            if result.route.is_some() {
                "pending"
            } else {
                "sent"
            },
        )
        .await?;
        tx.commit().await?;
        let message = self.get_message(&key, id).await?;
        Ok(Some((key, message, pos as usize)))
    }

    pub async fn cancel_room_text(
        &self,
        key: &str,
        id: i64,
        members: &[String],
    ) -> Result<Option<(Message, usize)>> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let positions:Vec<i64>=sqlx::query_scalar("DELETE FROM room_text_jobs WHERE message_id=? AND claim IS NULL
            AND member IN (SELECT value FROM json_each(?))
            AND EXISTS(SELECT 1 FROM messages m JOIN message_deliveries d ON d.message_id=m.id
                WHERE m.id=room_text_jobs.message_id AND m.thread=? AND d.position=room_text_jobs.position
                AND d.status IN ('offline','failed'))
            RETURNING position").bind(id).bind(serde_json::to_string(members)?).bind(key).fetch_all(&mut *tx).await?;
        if positions.is_empty() {
            return Ok(None);
        }
        for &pos in &positions {
            set_state(&mut tx, id, pos, "cancelled").await?;
        }
        tx.commit().await?;
        Ok(Some((self.get_message(key, id).await?, positions.len())))
    }
}
