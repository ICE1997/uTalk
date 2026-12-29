use super::{Move, Relocation, Verdict, movable};
use crate::{
    Change, Error, History, Profile, Result, journal::Journal, journal::Notice, outbox::Entry,
};
use utalk_domain::{Event, Peer};

const UID: &str = "0123456789abcdef0123456789abcdef";

fn card(addr: &str, nick: &str) -> Peer {
    let mut p = Peer::nwt_device(addr.parse().unwrap());
    p.nwt_uid = Some(UID.into());
    p.native_chat = true;
    p.native_profile = true;
    p.nwt_thread = true;
    p.nick = nick.into();
    p
}

struct Fixture {
    db: History,
    journal: Journal,
    old: Peer,
    a: String,
    last: i64,
    _dir: tempfile::TempDir,
}

/// One message at 192.0.2.7, then the device leaves.
async fn fixture() -> Result<Fixture> {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("auto.db")).await?;
    let mut journal = Journal::new(db.clone(), None);
    let old = card("192.0.2.7:2425", "李川");
    let Some(Notice::Online { key: a, .. }) =
        journal.push(Event::Online { peer: old.clone() }).await?
    else {
        panic!("online")
    };
    let Some(Notice::Message { message, .. }) = journal
        .push(Event::Incoming {
            addr: old.addr,
            id: 1,
            text: "旧地址".into(),
            document: None,
            segment: 0,
        })
        .await?
    else {
        panic!("message")
    };
    Ok(Fixture {
        db,
        journal,
        old,
        a,
        last: message.id,
        _dir: dir,
    })
}

impl Fixture {
    async fn leave(&mut self) -> Result<()> {
        self.journal
            .push(Event::Offline {
                addr: self.old.addr,
                last_seen: 1,
            })
            .await?;
        Ok(())
    }

    async fn arrive(&mut self, nick: &str) -> Result<(Peer, String)> {
        self.arrive_at("192.0.2.8:2425", nick).await
    }

    async fn arrive_at(&mut self, addr: &str, nick: &str) -> Result<(Peer, String)> {
        let peer = card(addr, nick);
        let Some(Notice::Online { key, peer }) = self.journal.push(Event::Online { peer }).await?
        else {
            panic!("online")
        };
        Ok((peer, key))
    }

    async fn label(&self, key: &str, peer: &Peer, alias: &str) -> Result<()> {
        self.db
            .save_profile(Profile {
                key: key.into(),
                peer: peer.clone(),
                alias: alias.into(),
                category: String::new(),
                favorite: false,
                pinned: false,
            })
            .await?;
        Ok(())
    }
}

#[test]
fn verdict_follows_each_rule() {
    let base = Move {
        old: "192.0.2.7:2425".parse().unwrap(),
        from: format!("nwt:192.0.2.7:2425:{UID}"),
        last: Some(1),
        renamed: false,
        labels_conflict: false,
        busy: false,
    };
    assert_eq!(base.verdict(true), Verdict::Merge);
    // The old address is still online, or the new peer is not the sole owner.
    assert_eq!(base.verdict(false), Verdict::Manual);
    let renamed = Move {
        renamed: true,
        ..base.clone()
    };
    assert_eq!(renamed.verdict(true), Verdict::Manual);
    let labels = Move {
        labels_conflict: true,
        ..base.clone()
    };
    assert_eq!(labels.verdict(true), Verdict::Manual);
    let busy = Move {
        busy: true,
        ..base.clone()
    };
    assert_eq!(busy.verdict(true), Verdict::Wait);
    assert_eq!(busy.verdict(false), Verdict::Manual);
    assert_eq!(
        Move {
            renamed: true,
            ..busy
        }
        .verdict(true),
        Verdict::Manual
    );
}

#[test]
fn only_finished_plain_classic_handshakes_qualify() {
    let peer = card("192.0.2.8:2425", "李川");
    assert!(movable(&peer));
    for change in [
        |p: &mut Peer| p.fingerprint = Some("f".repeat(64)),
        |p: &mut Peer| p.node = Some("e".repeat(32)),
        |p: &mut Peer| p.changed = true,
        |p: &mut Peer| p.native_chat = false,
        |p: &mut Peer| p.native_profile = false,
        |p: &mut Peer| p.nwt_uid = Some("x".repeat(32)),
        |p: &mut Peer| p.nwt_uid = None,
    ] {
        let mut p = peer.clone();
        change(&mut p);
        assert!(!movable(&p), "{p:?}");
    }
}

#[tokio::test]
async fn candidates_report_name_labels_and_unfinished_work() -> Result<()> {
    let mut f = fixture().await?;
    f.leave().await?;
    let (current, b) = f.arrive("李川").await?;
    let moves = f.db.native_moves(&current).await?;
    assert_eq!(moves.len(), 1);
    let m = &moves[0];
    assert_eq!((m.old, &m.from, m.last), (f.old.addr, &f.a, Some(f.last)));
    assert_eq!(m.verdict(true), Verdict::Merge);

    let renamed = card("192.0.2.8:2425", "李工");
    assert!(f.db.native_moves(&renamed).await?[0].renamed);

    f.label(&f.a, &f.old, "旧备注").await?;
    assert!(!f.db.native_moves(&current).await?[0].labels_conflict);
    f.label(&b, &current, "旧备注").await?;
    assert!(!f.db.native_moves(&current).await?[0].labels_conflict);
    f.label(&b, &current, "新备注").await?;
    assert!(f.db.native_moves(&current).await?[0].labels_conflict);
    f.label(&b, &current, "").await?;

    f.db.enqueue_text(&f.a, &f.old, "待发").await?;
    assert!(!f.db.native_moves(&current).await?[0].busy);
    sqlx::query("UPDATE outbox SET state='sending' WHERE thread=?")
        .bind(&f.a)
        .execute(&f.db.0)
        .await?;
    assert_eq!(
        f.db.native_moves(&current).await?[0].verdict(true),
        Verdict::Wait
    );

    let mut secure = current.clone();
    secure.fingerprint = Some("f".repeat(64));
    assert!(f.db.native_moves(&secure).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn pending_receipts_wait_for_the_old_address() -> Result<()> {
    let mut f = fixture().await?;
    f.journal
        .push(Event::Outgoing {
            addr: f.old.addr,
            id: 2,
            text: "未回执".into(),
            document: None,
            batch_item: None,
        })
        .await?;
    f.leave().await?;
    let (current, _) = f.arrive("李川").await?;
    let m = f.db.native_moves(&current).await?.remove(0);
    assert!(m.busy);
    assert!(matches!(
        f.db.merge_native(f.old.addr, current.addr, UID, m.last, false)
            .await,
        Err(Error::Active)
    ));
    Ok(())
}

#[tokio::test]
async fn queued_rows_follow_the_device_to_the_new_address() -> Result<()> {
    let mut f = fixture().await?;
    f.db.enqueue_text(&f.a, &f.old, "第一条").await?;
    f.db.schedule_composition(
        &f.a,
        &f.old,
        &[Entry::Text {
            text: "引用".into(),
            reply: Some(f.last),
        }],
    )
    .await?;
    f.db.queue_mcp_text(&f.a, &f.old, "MCP", &"b".repeat(32), 60)
        .await?;
    f.db.change(&f.a, Change::Mute { value: true }).await?;
    f.leave().await?;
    let (current, b) = f.arrive("李川").await?;
    let before = f.db.queued_texts(&f.a).await?;
    assert_eq!(before.len(), 3);

    let merged =
        f.db.merge_native(f.old.addr, current.addr, UID, Some(f.last), false)
            .await?;
    assert_eq!((merged.from.as_str(), merged.to.as_str()), (&*f.a, &*b));
    assert_eq!(merged.queued, 2);
    assert!(merged.muted);
    assert!(f.db.queued_texts(&f.a).await?.is_empty());
    let after = f.db.queued_texts(&b).await?;
    assert_eq!(
        after
            .iter()
            .map(|q| (q.id, q.body.as_str()))
            .collect::<Vec<_>>(),
        before
            .iter()
            .filter(|q| !q.mcp)
            .map(|q| (q.id, q.body.as_str()))
            .collect::<Vec<_>>()
    );
    assert_eq!(after[1].reply, Some(f.last));
    let identities: Vec<String> =
        sqlx::query_scalar("SELECT identity FROM outbox WHERE thread=? ORDER BY id")
            .bind(&b)
            .fetch_all(&f.db.0)
            .await?;
    assert_eq!(
        identities,
        [
            format!("classic:192.0.2.8:2425:{UID}"),
            format!("content:classic:192.0.2.8:2425:{UID}")
        ]
    );
    // The new address claims them as its own.
    assert!(f.db.has_pending(&b).await?);
    assert!(
        f.db.next_pending(&b, &current, (false, false))
            .await?
            .is_some()
    );

    // Merging again, or a manual merge racing the automatic one, finds nothing.
    assert!(f.db.native_moves(&current).await?.is_empty());
    assert!(matches!(
        f.db.merge_native(f.old.addr, current.addr, UID, Some(f.last), false)
            .await,
        Err(Error::Relocation)
    ));
    assert_eq!(f.db.queued_texts(&b).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn rows_on_the_wire_block_the_merge() -> Result<()> {
    let mut f = fixture().await?;
    f.db.enqueue_text(&f.a, &f.old, "发送中").await?;
    sqlx::query("UPDATE outbox SET state='sending'")
        .execute(&f.db.0)
        .await?;
    f.leave().await?;
    let (current, b) = f.arrive("李川").await?;
    assert!(matches!(
        f.db.merge_native(f.old.addr, current.addr, UID, Some(f.last), false)
            .await,
        Err(Error::PendingTexts)
    ));
    assert_eq!(f.db.queued_texts(&f.a).await?.len(), 1);
    assert!(f.db.queued_texts(&b).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn chained_moves_stay_with_the_history_until_it_is_cleared() -> Result<()> {
    let mut f = fixture().await?;
    f.leave().await?;
    let (b_peer, b) = f.arrive("李川").await?;
    f.db.merge_native(f.old.addr, b_peer.addr, UID, Some(f.last), false)
        .await?;
    let first = f.db.relocations(&b).await?;
    let sent: i64 = sqlx::query_scalar("SELECT sent_at FROM messages WHERE id=?")
        .bind(f.last)
        .fetch_one(&f.db.0)
        .await?;
    assert_eq!(first.len(), 1);
    assert_eq!(
        (first[0].from.as_str(), first[0].to.as_str()),
        ("192.0.2.7", "192.0.2.8")
    );
    assert!(first[0].at >= sent, "after every merged message");

    f.journal
        .push(Event::Offline {
            addr: b_peer.addr,
            last_seen: 2,
        })
        .await?;
    let (c_peer, c) = f.arrive_at("192.0.2.9:2425", "李川").await?;
    f.db.merge_native(b_peer.addr, c_peer.addr, UID, Some(f.last), false)
        .await?;
    let moves = f.db.relocations(&c).await?;
    assert_eq!(moves.len(), 2);
    assert_eq!(moves[0], first[0]);
    assert_eq!(
        (moves[1].from.as_str(), moves[1].to.as_str()),
        ("192.0.2.8", "192.0.2.9")
    );
    assert!(moves[1].at >= moves[0].at);
    assert!(f.db.relocations(&b).await?.is_empty());
    assert!(f.db.relocations(&f.a).await?.is_empty());
    // Messages and unread counts do not see them.
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE thread=?")
        .bind(&c)
        .fetch_one(&f.db.0)
        .await?;
    assert_eq!(count, 1);

    f.db.change(&c, Change::Clear { through: f.last }).await?;
    assert_eq!(f.db.relocations(&c).await?, Vec::<Relocation>::new());
    Ok(())
}

#[tokio::test]
async fn retention_drops_old_moves() -> Result<()> {
    let mut f = fixture().await?;
    f.leave().await?;
    let (current, b) = f.arrive("李川").await?;
    f.db.merge_native(f.old.addr, current.addr, UID, Some(f.last), false)
        .await?;
    let at = f.db.relocations(&b).await?[0].at;
    f.db.expire_before(at).await?;
    assert_eq!(f.db.relocations(&b).await?.len(), 1);
    f.db.expire_before(at + 1).await?;
    assert!(f.db.relocations(&b).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn shakes_are_kept_follow_a_move_and_go_with_the_history() -> Result<()> {
    let mut f = fixture().await?;
    // Received through the journal, sent from the desktop.
    f.journal.push(Event::Shake { addr: f.old.addr }).await?;
    f.db.add_shake(&f.a, &f.old, true).await?;
    let kept = f.db.shakes(&f.a).await?;
    assert_eq!(
        kept.iter().map(|s| s.mine).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(kept[0].at <= kept[1].at);
    // Not messages: no unread, no extra rows.
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE thread=?")
        .bind(&f.a)
        .fetch_one(&f.db.0)
        .await?;
    assert_eq!(count, 1);

    f.leave().await?;
    let (b_peer, b) = f.arrive("李川").await?;
    f.db.merge_native(f.old.addr, b_peer.addr, UID, Some(f.last), false)
        .await?;
    assert_eq!(f.db.shakes(&b).await?, kept);
    assert!(f.db.shakes(&f.a).await?.is_empty());

    f.db.change(&b, Change::Clear { through: f.last }).await?;
    assert!(f.db.shakes(&b).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_shake_opens_a_thread_without_history_and_expires() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("shake.db")).await?;
    let peer = card("192.0.2.7:2425", "李川");
    let key = crate::journal::peer_key(&peer)?;
    let shake = db.add_shake(&key, &peer, true).await?;
    assert_eq!(db.shakes(&key).await?, std::slice::from_ref(&shake));
    db.expire_before(shake.at + 1).await?;
    assert!(db.shakes(&key).await?.is_empty());
    Ok(())
}
