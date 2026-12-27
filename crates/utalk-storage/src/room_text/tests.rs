use crate::{
    Error, History, Message, Result,
    journal::{Journal, Notice},
    new_id,
};
use std::collections::HashMap;
use utalk_domain::{
    Classic, Event, Peer, Seat,
    rooms::{
        Delivery, Details, Member, Room, State, TextIdentity, TextPlan, TextResult, TextRetry,
        Update,
    },
};

fn member(name: &str) -> Member {
    Member {
        id: new_id(),
        nick: name.into(),
        joined: true,
    }
}

fn seat(native: bool) -> Seat {
    let me = member("本机");
    let classic = Classic {
        synced: true,
        ..Default::default()
    };
    Seat {
        me: me.id.clone(),
        state: State::Active,
        native: native.then_some(classic),
        room: Room {
            id: if native {
                format!("nwt:{}", new_id())
            } else {
                new_id()
            },
            owner: me.id.clone(),
            version: 1,
            name: "测试".into(),
            announcement: String::new(),
            members: vec![me, member("甲"), member("乙"), member("丙")],
        },
    }
}

async fn post(j: &mut Journal, s: &Seat, automatic: bool) -> Result<Message> {
    j.push(Event::Space(Box::new(Update::Roster(s.clone()))))
        .await?;
    let mut deliveries = vec![];
    for (i, m) in s.room.members.iter().skip(1).enumerate() {
        deliveries.push(Delivery {
            member: m.clone(),
            status: if i == 0 && s.native.is_some() {
                "sent"
            } else {
                "offline"
            }
            .into(),
            individual: false,
            uid: None,
            summary: None,
            route: None,
        });
    }
    let plan = TextPlan {
        seat: s.clone(),
        packet: 4,
        text: "测试".into(),
        automatic,
        identities: HashMap::new(),
        details: Box::new(Details {
            id: new_id(),
            author: s.room.members[0].clone(),
            document: None,
            reply: None,
            mentions: vec![s.room.members[2].id.clone()],
            deliveries,
        }),
    };
    let Some(Notice::Message { message, .. }) = j
        .push(Event::Space(Box::new(Update::Text(Box::new(plan)))))
        .await?
    else {
        panic!("missing local message")
    };
    Ok(message)
}

fn result(retry: TextRetry, packet: Option<u64>) -> TextResult {
    let addr = "127.0.0.1:2425".parse().unwrap();
    TextResult {
        claim: retry.claim,
        identity: TextIdentity {
            addr,
            fingerprint: None,
        },
        route: packet.map(|p| (addr, p)),
    }
}

#[tokio::test]
async fn pending_keys_merge_orphan_direct_and_retryable_group_tasks() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pending.db");
    let db = History::open(&path).await?;
    let mut j = Journal::new(db.clone(), None);
    let s = seat(true);
    let message = post(&mut j, &s, false).await?;
    let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    p.nwt_uid = Some("a".repeat(32));
    let direct = crate::journal::peer_key(&p)?;
    db.queue_mcp_text(&direct, &p, "MCP", &new_id(), 60).await?;
    let mut keys = [s.key(), direct.clone()];
    keys.sort();
    assert_eq!(db.queued_thread_keys().await?, keys);

    let jobs = db.room_text_tasks(None, None, false).await?;
    assert_eq!(jobs.len(), 2);
    db.claim_room_text(&jobs[0], false).await?.unwrap();
    assert_eq!(db.queued_thread_keys().await?, keys);
    db.cancel_room_text(&s.key(), message.id, std::slice::from_ref(&jobs[1].member))
        .await?
        .unwrap();
    assert_eq!(db.queued_thread_keys().await?, [direct]);

    // Restart drops the MCP request but surfaces the uncertain room claim.
    drop(j);
    db.close().await;
    let db = History::open(&path).await?;
    assert_eq!(db.queued_thread_keys().await?, [s.key()]);
    db.redact(&s.key(), &s.me, &message.details.unwrap().id, true)
        .await?;
    assert!(db.queued_thread_keys().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn classic_preserves_receipts_and_excludes_expired_recalled_and_removed_members() -> Result<()>
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let db = History::open(&path).await?;
    let mut j = Journal::new(db.clone(), None);
    let mut s = seat(true);
    let key = s.key();
    let message = post(&mut j, &s, true).await?;
    let tasks = db.room_text_tasks(None, None, true).await?;
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].member, s.room.members[2].id);
    assert_eq!(tasks[0].auto_until, message.at + 86_400_000);
    let archive = db.backup().await?;
    assert!(matches!(
        db.restore(&archive).await,
        Err(Error::PendingTexts)
    ));
    drop(j);
    db.close().await;
    let db = History::open(&path).await?;
    let mut j = Journal::new(db.clone(), None);
    let (a, b) = tokio::join!(
        db.claim_room_text(&tasks[0], false),
        db.claim_room_text(&tasks[0], true)
    );
    let (a, b) = (a?, b?);
    assert_ne!(a.is_some(), b.is_some());
    let (p, r) = a.or(b).unwrap();
    let d = message.details.unwrap();
    assert_eq!(p.id, d.id);
    assert_eq!(p.mentions, d.mentions);
    assert_eq!(p.text, message.text);
    assert!(
        db.cancel_room_text(&key, message.id, std::slice::from_ref(&r.member))
            .await?
            .is_none()
    );
    let submitted = result(r, None);
    let event = Event::Space(Box::new(Update::TextResult(submitted.clone())));
    let Some(Notice::Revised { message: m, .. }) = j.push(event).await? else {
        panic!()
    };
    assert_eq!(m.id, message.id);
    assert_eq!(m.details.unwrap().deliveries[1].status, "sent");
    assert!(db.text_result(submitted).await?.is_none());
    assert!(db.claim_room_text(&tasks[0], false).await?.is_none());
    let last = s.room.members.pop().unwrap();
    db.roster(&s).await?;
    s.room.members.push(last);
    db.roster(&s).await?;
    assert!(db.claim_room_text(&tasks[1], true).await?.is_none());
    assert!(db.room_text_tasks(None, None, false).await?.is_empty());
    let message = post(&mut j, &s, true).await?;
    let pending = db.room_text_tasks(None, None, true).await?;
    sqlx::query("UPDATE room_text_jobs SET auto_until=1")
        .execute(&db.0)
        .await?;
    assert!(db.claim_room_text(&pending[0], true).await?.is_none());
    let (_, r) = db.claim_room_text(&pending[0], false).await?.unwrap();
    let d = message.details.unwrap();
    assert_eq!(db.redact(&key, &s.me, &d.id, true).await?.len(), 1);
    assert!(db.text_result(result(r, None)).await?.is_none());
    assert!(db.claim_room_text(&pending[1], false).await?.is_none());
    db.restore(&archive).await?;
    assert!(db.room_text_tasks(None, None, false).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn uncertain_attempts_require_review_and_retries_keep_their_receipt_route() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let db = History::open(&path).await?;
    let mut j = Journal::new(db.clone(), None);
    let s = seat(false);
    let key = s.key();
    let message = post(&mut j, &s, true).await?;
    assert_eq!(message.status.as_deref(), Some("timeout"));
    let pending = db.room_text_tasks(None, None, true).await?;
    let (_, abandoned) = db.claim_room_text(&pending[0], true).await?.unwrap();
    let (_, pending_ack) = db.claim_room_text(&pending[1], true).await?.unwrap();
    j.push(Event::Space(Box::new(Update::TextResult(result(
        pending_ack,
        Some(8),
    )))))
    .await?;
    drop(j);
    db.close().await;
    let db = History::open(&path).await?;
    assert!(
        db.room_text_failed(&abandoned.claim, false)
            .await?
            .is_none()
    );
    assert_eq!(db.room_text_tasks(None, None, true).await?.len(), 1);
    let all = db.room_text_tasks(None, None, false).await?;
    assert_eq!(
        all.iter().map(|t| t.status.as_str()).collect::<Vec<_>>(),
        ["failed", "failed", "offline"]
    );
    assert!(db.claim_room_text(&all[0], true).await?.is_none());
    let mut j = Journal::new(db.clone(), None);
    let (_, r) = db.claim_room_text(&all[1], false).await?.unwrap();
    let ack = result(r, Some(10));
    let addr = ack.identity.addr;
    j.push(Event::Space(Box::new(Update::TextResult(ack))))
        .await?;
    let Some(Notice::Revised {
        message: updated, ..
    }) = j.push(Event::Delivered { addr, id: 10 }).await?
    else {
        panic!()
    };
    assert_eq!(updated.id, message.id);
    assert_eq!(updated.details.unwrap().deliveries[1].status, "delivered");
    assert_eq!(db.page(&key, None, "").await?.messages.len(), 1);
    assert!(
        db.cancel_room_text(
            "room:wrong",
            message.id,
            std::slice::from_ref(&all[2].member)
        )
        .await?
        .is_none()
    );
    let (_, n) = db
        .cancel_room_text(
            &key,
            message.id,
            &all.iter().map(|t| t.member.clone()).collect::<Vec<_>>(),
        )
        .await?
        .unwrap();
    assert_eq!(n, 2);
    assert!(db.room_text_tasks(None, None, false).await?.is_empty());
    let later = post(&mut j, &s, false).await?;
    drop(j);
    db.close().await;
    let db = History::open(&path).await?;
    assert!(
        db.room_text_query(None, Some(&key), false, Some(message.id))
            .await?
            .is_empty()
    );
    assert_eq!(
        db.room_text_query(None, Some(&key), false, Some(later.id))
            .await?
            .len(),
        3
    );
    let statuses = db.get_message(&key, message.id).await?.details.unwrap();
    assert_eq!(
        statuses
            .deliveries
            .iter()
            .map(|d| d.status.as_str())
            .collect::<Vec<_>>(),
        ["cancelled", "delivered", "cancelled"]
    );
    assert_eq!(db.room_text_tasks(None, None, false).await?.len(), 3);
    assert!(db.room_text_tasks(None, None, true).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn native_mentions_use_the_roster_identity_across_reopen_and_deduplicate() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let db = History::open(&path).await?;
    let s = seat(true);
    let key = s.key();
    let mut j = Journal::new(db.clone(), None);
    db.roster(&s).await?;
    let details = Box::new(Details {
        id: new_id(),
        author: s.room.members[1].clone(),
        mentions: vec![s.me.clone()],
        document: None,
        reply: None,
        deliveries: vec![],
    });
    let event = Event::Space(Box::new(Update::Message {
        seat: s,
        packet: 12,
        text: "@本机".into(),
        details,
        file: None,
    }));
    j.push(event.clone()).await?;
    drop(j);
    db.close().await;
    let db = History::open(&path).await?;
    let mut j = Journal::new(db.clone(), None);
    assert!(j.push(event).await?.is_none());
    let threads = db.threads().await?;
    assert_eq!(threads[0].key, key);
    assert!(threads[0].mentioned);
    assert_eq!(threads[0].unread, 1);
    Ok(())
}
