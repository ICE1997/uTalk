//! Persistent dispatch for Classic group attachments. Source paths and the
//! expected recipient address stay in SQLite, never in retry IPC arguments.
use super::{Error, History, Message, Result};
pub use crate::rooms::MemberStatus;
use sqlx::Row;
use std::net::SocketAddrV4;
use utalk_domain::rooms::Details;
use utalk_domain::{FileSnapshot, GroupTarget, Transfer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Initial,
    Online,
    Manual,
    Batch,
    Direct,
}

pub struct Job {
    pub target: GroupTarget,
    pub source: FileSnapshot,
    row: i64,
    previous: MemberStatus,
    generation: i64,
}

// A recipient UID survives retries. Only this particular dispatch may
// publish a failure, even if another claim is active when it returns.
pub struct Claim {
    uid: String,
    row: i64,
    generation: i64,
}
impl Job {
    pub fn previous(&self) -> MemberStatus {
        self.previous
    }
}
pub(super) async fn record(
    tx: &mut sqlx::SqliteConnection,
    id: i64,
    t: &Transfer,
    d: &Details,
) -> Result<()> {
    let Some(link) = t.group_share.as_deref() else {
        return Ok(());
    };
    let Some(plan) = link.plan.as_deref() else {
        return Ok(());
    };
    if !link.durable || !t.outgoing || link.post != d.id {
        return Err(Error::Missing);
    }
    let source = serde_json::to_string(&plan.snapshot)?;
    sqlx::query("INSERT INTO group_sources(message_id,source,auto_until_ms) VALUES(?,?,?)")
        .bind(id)
        .bind(source)
        .bind(link.auto_until.saturating_mul(1000))
        .execute(&mut *tx)
        .await?;
    for (i, delivery) in d.deliveries.iter().enumerate() {
        let addr = if let Some(addr) = plan.addresses.get(&delivery.member.id) {
            Some(addr.to_string())
        } else {
            // Pin the last unambiguous native address when the user is offline.
            // A displaced row (`offline:<uid>`) has no address left to pin.
            let matches: Vec<String> = sqlx::query_scalar(
                "SELECT addr FROM nwt_contacts WHERE nwt_uid=? AND addr NOT LIKE 'offline:%' LIMIT 2",
            )
                    .bind(&delivery.member.id)
                    .fetch_all(&mut *tx)
                    .await?;
            if matches.len() == 1 {
                matches.into_iter().next()
            } else {
                None
            }
        };
        sqlx::query("INSERT INTO group_jobs(uid,message_id,position,member,addr,state,individual) VALUES(?,?,?,?,?,?,?)")
            .bind(delivery.uid.as_ref().ok_or(Error::Missing)?).bind(id).bind(i as i64).bind(&delivery.member.id)
            .bind(addr).bind(&delivery.status).bind(delivery.individual).execute(&mut *tx).await?;
    }
    Ok(())
}

// A crash in the gap between committing a claim and journaling the invitation
// leaves delivery uncertain. Such a task must not silently send on startup.
pub(super) async fn recover(tx: &mut sqlx::SqliteConnection) -> Result<()> {
    sqlx::query(
        "UPDATE message_deliveries SET status='failed' WHERE (message_id,position) IN
         (SELECT message_id,position FROM group_jobs WHERE state IN ('queued','claimed','pending'))",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE group_jobs SET state='failed' WHERE state IN ('queued','claimed','pending')",
    )
    .execute(tx)
    .await?;
    Ok(())
}
impl History {
    /// The primary attachment and the selected member task must belong to the
    /// very same unrecalled local message. Auto queries can only select jobs
    /// that the sender explicitly authorized, within the original deadline.
    pub async fn group_jobs(
        &self,
        trigger: Trigger,
        card: Option<&str>,
        recipient: Option<&str>,
        member: Option<&str>,
    ) -> Result<Vec<Job>> {
        self.scoped_group_jobs(trigger, card, recipient, member, None)
            .await
    }

    /// A member may belong to many rooms. Each room worker should load only
    /// its own authorized retries, in the original journal order.
    pub async fn group_jobs_for_room(&self, key: &str, member: Option<&str>) -> Result<Vec<Job>> {
        self.scoped_group_jobs(Trigger::Online, None, None, member, Some(key))
            .await
    }

    async fn scoped_group_jobs(
        &self,
        trigger: Trigger,
        card: Option<&str>,
        recipient: Option<&str>,
        member: Option<&str>,
        key: Option<&str>,
    ) -> Result<Vec<Job>> {
        let scope = match trigger {
            Trigger::Initial => "j.state='queued'",
            Trigger::Online => {
                "j.state IN ('offline','interrupted') AND j.individual=1 AND s.auto_until_ms>unixepoch()*1000"
            }
            Trigger::Manual => "j.state IN ('failed','offline','interrupted','delivered')",
            Trigger::Batch => "j.state IN ('failed','offline','interrupted')",
            Trigger::Direct => "j.state IN ('failed','interrupted') AND j.individual=0",
        };
        if trigger != Trigger::Online && card.is_none()
            || matches!(trigger, Trigger::Manual | Trigger::Direct) && recipient.is_none()
        {
            return Err(Error::Missing);
        }
        let query = format!(
            "SELECT j.*,s.source,s.auto_until_ms/1000 AS auto_until,m.thread,x.details,a.data
            FROM group_jobs j JOIN group_sources s ON j.message_id=s.message_id
            JOIN messages m ON m.id=j.message_id JOIN message_context_json x ON x.id=m.id
            JOIN attachment_json a ON a.message_id=m.id
            WHERE m.outgoing=1 AND x.recalled=0 AND m.thread LIKE 'room:nwt:%'
            AND (?1 IS NULL OR a.uid=?1) AND (?2 IS NULL OR j.uid=?2)
            AND (?3 IS NULL OR j.member=?3) AND (?4 IS NULL OR m.thread=?4)
            AND {scope} ORDER BY j.message_id,j.position"
        );
        let rows = sqlx::query(&query)
            .bind(card)
            .bind(recipient)
            .bind(member)
            .bind(key)
            .fetch_all(&self.0)
            .await?;
        let mut jobs = vec![];
        for row in rows {
            let transfer: Transfer = serde_json::from_str(row.try_get("data")?)?;
            let details: Details = serde_json::from_str(row.try_get("details")?)?;
            let link = transfer.group_share.ok_or(Error::Missing)?;
            let key: String = row.try_get("thread")?;
            let uid: String = row.try_get("uid")?;
            let member: String = row.try_get("member")?;
            let position: i64 = row.try_get("position")?;
            let source: FileSnapshot = serde_json::from_str(row.try_get("source")?)?;
            if !transfer.outgoing
                || !link.durable
                || format!("room:{}", link.room) != key
                || details.id != link.post
                || transfer.path.as_ref() != Some(&source.path)
                || transfer.folder != source.items.is_some()
                || !details
                    .deliveries
                    .get(position as usize)
                    .is_some_and(|delivery| {
                        delivery.uid.as_ref() == Some(&uid) && delivery.member.id == member
                    })
            {
                return Err(Error::Missing);
            }
            // Older versions could pin a displaced `offline:<uid>` row; such a
            // job is unpinned rather than failing every job listed with it.
            let addr = row
                .try_get::<Option<String>, _>("addr")?
                .and_then(|v| v.parse::<SocketAddrV4>().ok());
            // 这里只接收 scoped_group_jobs 的各个触发条件允许认领的状态。
            let previous = match row.try_get::<&str, _>("state")? {
                "queued" => MemberStatus::Queued,
                "failed" => MemberStatus::Failed,
                "offline" => MemberStatus::Offline,
                "interrupted" => MemberStatus::Interrupted,
                "delivered" => MemberStatus::Delivered,
                _ => return Err(Error::Missing),
            };
            let target = GroupTarget {
                uid,
                member,
                room: link.room,
                post: details.id,
                author: details.author.id,
                addr,
                individual: trigger == Trigger::Direct || row.try_get("individual")?,
                repeated: !matches!(previous, MemberStatus::Offline | MemberStatus::Queued),
                document: transfer.classic_document,
                auto_until: row.try_get("auto_until")?,
            };
            jobs.push(Job {
                target,
                source,
                previous,
                row: row.try_get("message_id")?,
                generation: row.try_get("generation")?,
            })
        }
        Ok(jobs)
    }

    pub async fn claim_group(&self, job: &Job, trigger: Trigger) -> Result<Option<Claim>> {
        let generation = sqlx::query_scalar(
            "UPDATE group_jobs SET state='claimed', generation=generation+1
            WHERE uid=? AND message_id=? AND member=? AND state=? AND generation=?
            AND EXISTS (SELECT 1 FROM message_context x WHERE x.id=group_jobs.message_id AND x.recalled=0)
            AND (?=0 OR (individual=1 AND state IN ('offline','interrupted') AND message_id IN
                (SELECT message_id FROM group_sources WHERE auto_until_ms>unixepoch()*1000)))
            RETURNING generation",
        )
        .bind(&job.target.uid)
        .bind(job.row)
        .bind(&job.target.member)
        .bind(job.previous.as_str())
        .bind(job.generation)
        .bind(trigger == Trigger::Online)
        .fetch_optional(&self.0)
        .await?;
        Ok(generation.map(|generation| Claim {
            uid: job.target.uid.clone(),
            row: job.row,
            generation,
        }))
    }

    /// 仅这次认领的持有者能结算任务。重试后同一 UID 的旧回执不得覆盖新一代状态。
    pub async fn finish_group_claim(
        &self,
        claim: &Claim,
        status: MemberStatus,
    ) -> Result<Option<(String, Message)>> {
        let attachment_stage = match status {
            MemberStatus::Cancelled => "cancelled",
            MemberStatus::Failed
            | MemberStatus::Changed
            | MemberStatus::Offline
            | MemberStatus::Interrupted
            | MemberStatus::Delivered => "failed",
            _ => return Err(Error::Missing),
        };
        let uid = &claim.uid;
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let Some((id, pos, key)) = sqlx::query_as::<_, (i64, i64, String)>(
            "SELECT j.message_id,j.position,m.thread FROM group_jobs j
             JOIN messages m ON j.message_id=m.id JOIN message_context x ON x.id=m.id
             WHERE j.uid=? AND j.message_id=? AND j.generation=? AND j.state='claimed' AND x.recalled=0",
        )
        .bind(uid)
        .bind(claim.row)
        .bind(claim.generation)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };
        sqlx::query("UPDATE group_jobs SET state=? WHERE uid=?")
            .bind(status.as_str())
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE message_deliveries SET status=? WHERE message_id=? AND position=?
             AND message_id IN (SELECT id FROM message_context WHERE recalled=0)",
        )
        .bind(status.as_str())
        .bind(id)
        .bind(pos)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE attachments SET stage=? WHERE uid=? AND stage='queued'")
            .bind(attachment_stage)
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE messages SET status='timeout' WHERE id=? AND status='pending' AND NOT EXISTS
             (SELECT 1 FROM group_jobs WHERE message_id=? AND state IN ('queued','pending','claimed'))",
        )
        .bind(id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let msg = self.get_message(&key, id).await?;
        Ok(Some((key, msg)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Job, MemberStatus, Trigger};
    use crate::{
        Error, FileFilter, FileStatus, History, Result,
        journal::{Journal, Notice},
        new_id,
    };
    use std::net::SocketAddrV4;
    use utalk_domain::{
        Classic, Event, GroupPlan, Seat, Stage, Transfer,
        rooms::{Delivery, Details, Member, Room, State, Update},
    };

    #[tokio::test]
    async fn durable_group_dispatch_survives_reopen_and_revokes_stale_claims() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat.db");
        let tree = dir.path().join("folder");
        let source = crate::snapshot(tree.clone(), 3, Some(1));
        let db = History::open(&path).await?;
        let mut journal = Journal::new(db.clone(), None);
        let me = Member {
            id: db.book().await?.me,
            nick: "me".into(),
            joined: true,
        };
        let others: Vec<_> = (0..8)
            .map(|i| Member {
                id: new_id(),
                nick: format!("friend{i}"),
                joined: true,
            })
            .collect();
        let mut seat = Seat {
            me: me.id.clone(),
            state: State::Active,
            native: Some(Classic::default()),
            room: Room {
                id: format!("nwt:{}", new_id()),
                owner: me.id.clone(),
                name: "dev".into(),
                announcement: String::new(),
                version: 1,
                members: std::iter::once(me.clone()).chain(others.clone()).collect(),
            },
        };
        seat.native.as_mut().unwrap().synced = true;
        let key = seat.key();
        let uid = |i: usize| format!("task-{i}");
        let card = uid(0);
        let post = new_id();
        let addr = "127.0.0.1:2425".parse::<SocketAddrV4>().unwrap();
        let mut t: Transfer = serde_json::from_value(serde_json::json!({
            "uid":card,"addr":addr,"packet":3,"file":{"id":0,"name":"folder","size":3,"modified":0,"image":false},
            "stage":"queued","done":0,"outgoing":true,"folder":true,"path":tree,
            "group_share":{"room":seat.room.id,"member":others[0].id,"post":post,"durable":true,"auto_until":4102444800_i64}
        }))?;
        t.group_share.as_mut().unwrap().plan = Some(Box::new(GroupPlan {
            tree: None,
            snapshot: source.clone(),
            addresses: others
                .iter()
                .take(6)
                .map(|p| (p.id.clone(), addr))
                .collect(),
        }));
        journal
            .push(Event::Space(Box::new(Update::Roster(seat.clone()))))
            .await?;
        // Member 6's last address went to another device: only a displaced
        // row remains, which must not be pinned as an address.
        sqlx::query("INSERT INTO nwt_contacts(addr,peer_json) VALUES(?,json_object('nwt_uid',?))")
            .bind(format!("offline:{}", others[6].id))
            .bind(&others[6].id)
            .execute(&db.0)
            .await?;
        let details = Details {
            id: post,
            author: me,
            document: None,
            reply: None,
            mentions: vec![],
            deliveries: others
                .iter()
                .enumerate()
                .map(|(i, m)| Delivery {
                    member: m.clone(),
                    summary: None,
                    route: None,
                    individual: true,
                    uid: Some(uid(i)),
                    status: if i < 6 { "queued" } else { "offline" }.into(),
                })
                .collect(),
        };
        let n = journal
            .push(Event::Space(Box::new(Update::Message {
                seat: seat.clone(),
                packet: 3,
                text: "[文件夹] folder".into(),
                details: Box::new(details),
                file: Some(Box::new(t.clone())),
            })))
            .await?;
        let Some(Notice::Message { message, .. }) = n else {
            panic!()
        };
        let row = message.id;
        let page = |status| FileFilter {
            status,
            key: Some(key.clone()),
            ..Default::default()
        };
        let pinned: Option<String> = sqlx::query_scalar("SELECT addr FROM group_jobs WHERE uid=?")
            .bind(uid(6))
            .fetch_one(&db.0)
            .await?;
        assert_eq!(pinned, None);
        let active = db.file_page(page(FileStatus::Active)).await?;
        assert_eq!(active[0].details.as_ref().unwrap().deliveries.len(), 8);
        assert_eq!(db.file_page(page(FileStatus::Offline)).await?.len(), 1);
        let archive = db.backup().await?;
        assert!(matches!(
            db.restore(&archive).await,
            Err(Error::PendingGroup)
        ));
        let jobs = db
            .group_jobs(Trigger::Initial, Some(&card), None, None)
            .await?;
        assert_eq!(jobs.len(), 6);
        assert_eq!(jobs[0].source, source);
        assert_eq!(jobs[0].target.addr, Some(addr));
        assert!(
            db.group_jobs(Trigger::Manual, Some("wrong"), Some(&uid(6)), None)
                .await?
                .is_empty()
        );
        assert!(
            db.group_jobs(Trigger::Direct, Some(&card), Some(&uid(6)), None)
                .await?
                .is_empty()
        );
        for (i, stage) in [
            Stage::Completed,
            Stage::Rejected,
            Stage::Cancelled,
            Stage::Cancelled,
        ]
        .into_iter()
        .enumerate()
        {
            let j = &jobs[i];
            assert!(db.claim_group(j, Trigger::Initial).await?.is_some());
            assert!(db.claim_group(j, Trigger::Initial).await?.is_none());
            let mut item = t.clone();
            item.uid = uid(i);
            let link = item.group_share.as_mut().unwrap();
            link.plan = None;
            link.member = others[i].id.clone();
            item.stage = Stage::Waiting;
            journal.push(Event::Transfer { item: item.clone() }).await?;
            item.stage = stage;
            item.done = 2;
            item.elapsed_ms = 12;
            item.interrupted = i == 3;
            journal.push(Event::Transfer { item }).await?;
        }
        assert!(db.claim_group(&jobs[4], Trigger::Initial).await?.is_some());
        // Simulate a crash with one claim of unknown outcome and one unsent job.
        drop(journal);
        drop(db);
        let db = History::open(&path).await?;
        // Older versions pinned displaced rows; one must not fail the list.
        sqlx::query("UPDATE group_jobs SET addr='offline:legacy' WHERE uid=?")
            .bind(uid(7))
            .execute(&db.0)
            .await?;
        // Recipient zero succeeded. The remaining recipients still determine
        // which recovery filters must include this one local card.
        assert!(db.file_page(page(FileStatus::Completed)).await?.is_empty());
        assert!(db.file_page(page(FileStatus::Active)).await?.is_empty());
        for status in [
            FileStatus::Interrupted,
            FileStatus::Rejected,
            FileStatus::Failed,
            FileStatus::Cancelled,
            FileStatus::Offline,
        ] {
            let rows = db.file_page(page(status)).await?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, row);
        }
        let states = |jobs: Vec<Job>| jobs.into_iter().map(|j| j.target.uid).collect::<Vec<_>>();
        let batch = db
            .group_jobs(Trigger::Batch, Some(&card), None, None)
            .await?;
        assert!(batch[3..].iter().all(|j| j.target.addr.is_none()));
        assert_eq!(states(batch), [uid(3), uid(4), uid(5), uid(6), uid(7)]);
        let online = db.group_jobs(Trigger::Online, None, None, None).await?;
        assert_eq!(online.len(), 3);
        assert_eq!(
            states(db.group_jobs_for_room(&key, Some(&others[3].id)).await?),
            [uid(3)]
        );
        assert_eq!(db.group_jobs_for_room(&key, None).await?.len(), 3);
        assert!(
            db.group_jobs_for_room("room:nwt:other", None)
                .await?
                .is_empty()
        );
        assert!(online[0].target.repeated);
        assert!(!online[1].target.repeated);
        // Both passes verified the same snapshot before either had claimed it.
        let manual = db
            .group_jobs(Trigger::Manual, Some(&card), Some(&uid(3)), None)
            .await?
            .pop()
            .unwrap();
        let (a, b) = tokio::join!(
            db.claim_group(&online[0], Trigger::Online),
            db.claim_group(&manual, Trigger::Manual)
        );
        let (a, b) = (a?, b?);
        assert_ne!(a.is_some(), b.is_some());
        let previous = a.or(b).unwrap();
        // The next interruption returns the job to the same state, but
        // neither the old snapshot nor a delayed failure can take it over.
        assert!(
            db.finish_group_claim(&previous, MemberStatus::Interrupted)
                .await?
                .is_some()
        );
        assert!(db.claim_group(&online[0], Trigger::Online).await?.is_none());
        let retry = db
            .group_jobs(Trigger::Online, None, None, Some(&others[3].id))
            .await?
            .pop()
            .unwrap();
        let claim = db.claim_group(&retry, Trigger::Online).await?.unwrap();
        assert!(
            db.finish_group_claim(&previous, MemberStatus::Failed)
                .await?
                .is_none()
        );
        assert!(
            db.finish_group_claim(&claim, MemberStatus::Changed)
                .await?
                .is_some()
        );
        assert!(db.claim_group(&online[0], Trigger::Online).await?.is_none());
        let cancel = &online[1];
        let claim = db.claim_group(cancel, Trigger::Manual).await?.unwrap();
        db.finish_group_claim(&claim, MemberStatus::Cancelled)
            .await?;
        assert!(db.claim_group(cancel, Trigger::Online).await?.is_none());
        // 重连时收到的临时空名册没有撤销资格，完整同步后才以新名册为准。
        let mut stale = seat.clone();
        stale.native.as_mut().unwrap().synced = false;
        stale.room.members.clear();
        db.roster(&stale).await?;
        assert!(
            db.group_jobs_for_room(&key, None)
                .await?
                .iter()
                .any(|job| job.target.uid == online[2].target.uid)
        );

        seat.room.members.pop();
        db.roster(&seat).await?;
        assert!(db.claim_group(&online[2], Trigger::Online).await?.is_none());
        seat.room.members.push(others[7].clone());
        db.roster(&seat).await?;
        assert!(
            db.group_jobs(Trigger::Online, None, None, None)
                .await?
                .is_empty()
        );
        let details = db.get_message(&key, row).await?.details.unwrap();
        assert_eq!(details.deliveries[3].summary.as_ref().unwrap().done, 2);
        assert_eq!(
            details
                .deliveries
                .iter()
                .map(|d| d.status.as_str())
                .collect::<Vec<_>>(),
            [
                "delivered",
                "rejected",
                "cancelled",
                "changed",
                "failed",
                "failed",
                "cancelled",
                "cancelled"
            ]
        );
        sqlx::query("UPDATE group_jobs SET state='offline' WHERE uid='task-4'")
            .execute(&db.0)
            .await?;
        let expired = db
            .group_jobs(Trigger::Online, None, None, Some(&others[4].id))
            .await?
            .pop()
            .unwrap();
        sqlx::query("UPDATE group_sources SET auto_until_ms=1000")
            .execute(&db.0)
            .await?;
        assert!(db.claim_group(&expired, Trigger::Online).await?.is_none());
        assert!(
            db.group_jobs(Trigger::Online, None, None, None)
                .await?
                .is_empty()
        );
        let claim = db.claim_group(&expired, Trigger::Manual).await?.unwrap();
        db.finish_group_claim(&claim, MemberStatus::Cancelled)
            .await?;
        // A normal group card remains manual even with an unexpired deadline.
        // A recall invalidates both a selected retry and an outstanding claim.
        let mut ordinary = *details;
        ordinary.id = new_id();
        ordinary.deliveries.truncate(3);
        for (i, d) in ordinary.deliveries.iter_mut().enumerate() {
            d.individual = false;
            d.uid = Some(format!("ordinary-{i}"));
            d.status = ["delivered", "offline", "interrupted"][i].into();
        }
        t.uid = "ordinary-0".into();
        t.classic_document = Some(ordinary.id.clone());
        t.group_share.as_mut().unwrap().post = ordinary.id.clone();
        let mut journal = Journal::new(db.clone(), None);
        journal
            .push(Event::Space(Box::new(Update::Message {
                seat,
                packet: 4,
                text: "[文件夹] folder".into(),
                details: Box::new(ordinary.clone()),
                file: Some(Box::new(t)),
            })))
            .await?;
        let batch = || db.group_jobs(Trigger::Batch, Some("ordinary-0"), None, None);
        let pending = batch().await?;
        assert_eq!(states(batch().await?), ["ordinary-1", "ordinary-2"]);
        assert!(
            db.group_jobs(Trigger::Online, None, None, None)
                .await?
                .is_empty()
        );
        assert!(
            db.claim_group(&pending[0], Trigger::Online)
                .await?
                .is_none()
        );
        let claim = db.claim_group(&pending[0], Trigger::Manual).await?.unwrap();
        assert_eq!(
            db.redact(&key, &ordinary.author.id, &ordinary.id, true)
                .await?
                .len(),
            1
        );
        assert!(
            db.claim_group(&pending[1], Trigger::Manual)
                .await?
                .is_none()
        );
        assert!(
            db.finish_group_claim(&claim, MemberStatus::Failed)
                .await?
                .is_none()
        );
        assert!(batch().await?.is_empty());
        db.restore(&archive).await?;
        for status in [
            FileStatus::Active,
            FileStatus::Waiting,
            FileStatus::Offline,
            FileStatus::Interrupted,
        ] {
            assert!(db.file_page(page(status)).await?.is_empty());
        }
        assert_eq!(db.file_page(page(FileStatus::Cancelled)).await?.len(), 1);
        assert!(
            db.group_jobs(Trigger::Online, None, None, None)
                .await?
                .is_empty()
        );
        assert!(
            db.get_message(&key, row)
                .await?
                .transfer
                .unwrap()
                .group_share
                .is_none()
        );
        Ok(())
    }
}
