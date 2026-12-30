use super::*;
use crate::tests::{call, config, secret};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use utalk_core::{
    Config, Event,
    rooms::{self, Book, Post, Seat, Update},
};
use utalk_storage::journal::Journal;

async fn node(seat: &Seat, index: usize) -> (Handle, UnboundedReceiver<Event>) {
    let mut s = seat.clone();
    s.me = s.room.members[index].id.clone();
    let cfg = Config::local(s.room.members[index].nick.clone());
    let (tx, rx) = mpsc::unbounded_channel();
    let book = Book {
        me: s.me.clone(),
        seats: HashMap::from([(s.room.id.clone(), s)]),
    };
    let h = rooms::start(cfg, book, move |event| {
        let _ = tx.send(event);
    })
    .await
    .unwrap();
    (h, rx)
}
async fn received(rx: &mut UnboundedReceiver<Event>) -> (String, Box<rooms::Details>) {
    while let Some(event) = rx.recv().await {
        if let Event::Space(u) = event
            && let Update::Message { text, details, .. } = *u
        {
            return (text, details);
        }
    }
    panic!("no group post")
}
async fn observe(
    b: &Bridge,
    journal: &mut Journal,
    rx: &mut UnboundedReceiver<Event>,
    until: impl Fn(&Notice) -> bool,
) {
    while let Some(event) = rx.recv().await {
        if let Some(notice) = journal.push(event).await.unwrap() {
            b.observe(&notice);
            if until(&notice) {
                return;
            }
        }
    }
    panic!("missing notice")
}
#[tokio::test]
async fn group_send_cites_the_original_and_retries_only_the_offline_member() {
    tokio::time::timeout(Duration::from_secs(15), exercise_group())
        .await
        .unwrap();
}

async fn exercise_group() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.db")).await.unwrap();
    let b = Bridge::load(
        dir.path(),
        db.clone(),
        std::env::current_exe().unwrap(),
        || Some((0, Policy::default())),
    );
    b.toggle(true).await.unwrap();
    let seat = crate::tests::room(&b).await;
    let (a, mut ra) = node(&seat, 0).await;
    b.bind_handle(a.clone());
    let (first, mut rb) = node(&seat, 1).await;
    let mut journal = Journal::new(db.clone(), None);
    a.set_targets(vec![first.addr()]).await.unwrap();
    observe(&b, &mut journal, &mut ra, |n| {
        matches!(n, Notice::Online { .. })
    })
    .await;
    while !matches!(rb.recv().await.unwrap(), Event::Online { .. }) {}
    let original = Post {
        room: seat.room.id.clone(),
        id: identifier(),
        version: 1,
        text: "如何安排".into(),
        reply: None,
        mentions: vec![],
    };
    first.post(original.clone(), None).await.unwrap();
    received(&mut rb).await;
    observe(&b, &mut journal, &mut ra, |n| {
        matches!(n, Notice::Message { .. })
    })
    .await;
    let shared = dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    let root = Root::new(shared.clone()).unwrap();
    let rights = Rights {
        can_group: true,
        can_members: true,
        can_attach: true,
        roots: vec![root.clone()],
        ..Default::default()
    };
    let grant = b
        .authorize(None, "AI".into(), vec![seat.key()], 7, false, rights)
        .await
        .unwrap();
    let token = secret(&config(&grant));
    let reference = call(&b, &token, "search_messages", json!({"query":"安排"}))
        .await
        .unwrap()["items"][0]["reference"]
        .clone();
    let group = call(&b, &token, "list_group_members", json!({}))
        .await
        .unwrap()["items"][0]["conversation_id"]
        .clone();
    let members = call(
        &b,
        &token,
        "list_group_members",
        json!({"conversation_id":group}),
    )
    .await
    .unwrap();
    assert_eq!(members["items"].as_array().unwrap().len(), 2);
    assert!(!members.to_string().contains(&seat.room.members[1].id));
    let mention = &members["items"][0]["member_id"];
    let result = call(
        &b,
        &token,
        "send_reply",
        json!({"reference":reference,"mentions":[mention],"text":"提议"}),
    )
    .await
    .unwrap();
    let id = result["send_id"].as_str().unwrap().to_owned();
    assert_eq!(b.desktop_drafts().unwrap()[0]["member_count"], 2);

    let (body, details) = received(&mut rb).await;
    assert_eq!(body, "@乙 提议");
    assert_eq!(details.mentions, [seat.room.members[1].id.clone()]);
    assert_eq!(details.reply.unwrap().id, original.id);
    observe(&b, &mut journal, &mut ra, |n| {
        matches!(n, Notice::Revised { .. })
    })
    .await;
    let status = call(&b, &token, "get_send_status", json!({"send_id":id}))
        .await
        .unwrap();
    assert_eq!(status["status"], "partial", "{status}");
    let deliveries = &status["deliveries"];
    assert_eq!(deliveries[0]["status"], "delivered");
    assert_eq!(deliveries[1]["status"], "offline");
    let retry = deliveries[1]["member_id"].as_str().unwrap().to_string();
    let retry_args = json!({"send_id":id,"members":[retry]});
    // A timeout before transport admission or a changed access generation
    // must leave the earlier receipt and the eligible member intact.
    let gate = b.store.changes.lock().await;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(25),
            call(&b, &token, "retry_send", retry_args.clone())
        )
        .await
        .is_err()
    );
    let waiting = call(&b, &token, "retry_send", retry_args.clone());
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut waiting)
            .await
            .is_err()
    );
    b.bind_handle(a.clone());
    drop(gate);
    assert_eq!(waiting.await.unwrap_err(), DENIED);
    assert_eq!(
        b.desktop_drafts().unwrap()[0]["deliveries"][1]["retryable"],
        true
    );
    assert_eq!(
        call(&b, &token, "get_send_status", json!({"send_id":id}))
            .await
            .unwrap(),
        status
    );
    assert!(
        call(
            &b,
            &token,
            "retry_send",
            json!({"send_id":id,"members":[mention]})
        )
        .await
        .is_err()
    );
    let (late, mut rc) = node(&seat, 2).await;
    a.set_targets(vec![first.addr(), late.addr()])
        .await
        .unwrap();
    observe(
        &b,
        &mut journal,
        &mut ra,
        |n| matches!(n,Notice::Online{peer,..} if peer.addr==late.addr()),
    )
    .await;
    while !matches!(rc.recv().await.unwrap(), Event::Online { .. }) {}
    call(&b, &token, "retry_send", retry_args).await.unwrap();
    assert_eq!(received(&mut rc).await.0, body);
    observe(&b, &mut journal, &mut ra, |n| {
        matches!(n, Notice::Revised { .. })
    })
    .await;
    assert_eq!(b.desktop_drafts().unwrap()[0]["status"], "delivered");
    assert!(
        tokio::time::timeout(Duration::from_millis(140), received(&mut rb))
            .await
            .is_err()
    );
    let list = call(&b, &token, "list_sends", json!({})).await.unwrap();
    assert!(list["items"][0].get("deliveries").is_none());
    // Simulate a lost caption receipt after a completed file transfer.
    // Its source can move without preventing the desktop from retrying
    // just the text. The recipient must see exactly one text, no offer.
    std::fs::write(shared.join("proof.bin"), b"fixture").unwrap();
    let mixed = stage(&b,&token,"send_attachment",
            json!({"conversation_id":group,"kind":"file","path":"proof.bin","root_id":root.id,"text":"说明"}))
            .await.unwrap();
    let mixed_id = mixed["send_id"].as_str().unwrap().to_owned();
    {
        let mut l = b.store.live.lock().unwrap();
        let d = l.find_draft(&mixed_id).unwrap();
        let simulate = d
            .progress
            .begin(d.group.as_ref(), true, true, None)
            .unwrap();
        d.progress.complete(&simulate.body_id, false);
        d.progress.complete(&simulate.file_id, true);
        d.progress.busy = false;
        d.status = d.progress.status();
        d.attempt = 1;
        assert_eq!(d.status, Status::Partial);
    }
    std::fs::rename(shared.join("proof.bin"), shared.join("moved.bin")).unwrap();
    call(
        &b,
        &token,
        "retry_send",
        json!({"send_id":mixed_id,"members":[mention]}),
    )
    .await
    .unwrap();
    let (body, details) = received(&mut rb).await;
    assert_eq!(body, "说明");
    assert!(details.deliveries.is_empty());
    assert!(
        tokio::time::timeout(Duration::from_millis(140), received(&mut rb))
            .await
            .is_err()
    );
    // Exercise the reverse outcome. A failed attachment must not cause
    // the already delivered caption to be posted a second time.
    let attachment = stage(&b, &token, "send_attachment",
            json!({"conversation_id":group,"kind":"file","path":"moved.bin","root_id":root.id,"text":"无需再次发送"}))
            .await.unwrap();
    let file_id = attachment["send_id"].as_str().unwrap().to_owned();
    {
        let mut l = b.store.live.lock().unwrap();
        let d = l.find_draft(&file_id).unwrap();
        let batch = d
            .progress
            .begin(d.group.as_ref(), true, true, None)
            .unwrap();
        d.progress.complete(&batch.body_id, true);
        d.progress.complete(&batch.file_id, false);
        d.progress.busy = false;
        d.status = d.progress.status();
        d.attempt = 1;
        assert_eq!(d.status, Status::Partial);
    }
    call(
        &b,
        &token,
        "retry_send",
        json!({"send_id":file_id,"members":[mention]}),
    )
    .await
    .unwrap();
    let (body, _) = received(&mut rb).await;
    assert!(body.contains("moved.bin"), "{body}");
    assert!(
        tokio::time::timeout(Duration::from_millis(140), received(&mut rb))
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(140), received(&mut rc))
            .await
            .is_err()
    );
    // The group-job failure callback must update the sender even without
    // a desktop window or an AppHandle (the MCP stdio execution path).
    let mut revised = loop {
        let event = ra.recv().await.unwrap();
        if let Some(Notice::Message { message, .. }) = journal.push(event).await.unwrap()
            && message.transfer.is_some()
        {
            break message;
        }
    };
    let delivery = revised
        .details
        .as_mut()
        .unwrap()
        .deliveries
        .iter_mut()
        .find(|d| d.member.id == seat.room.members[1].id)
        .unwrap();
    delivery.status = "changed".into();
    let row = revised.id;
    b.store.retry_notice(Notice::Revised {
        key: seat.key(),
        message: revised,
    });
    let result = call(&b, &token, "get_send_status", json!({"send_id":file_id}))
        .await
        .unwrap();
    assert_eq!(result["deliveries"][0]["status"], "changed", "{result}");
    assert_eq!(result["kind"], "file");
    let reference = format!("utalk:{}:{row}", group.as_str().unwrap());
    assert_eq!(result["message_reference"], reference, "{result}");
    assert_eq!(result["transfer"]["reference"], reference, "{result}");
    assert!(result["transfer"]["recipients"].is_object(), "{result}");
    // Dropping a request after transport admission must not leave a busy
    // record or allow a second attempt when the original outcome is unknown.
    {
        let mut l = b.store.live.lock().unwrap();
        let d = l.find_draft(&file_id).unwrap();
        d.progress
            .begin(
                d.group.as_ref(),
                false,
                true,
                Some(std::slice::from_ref(&retry)),
            )
            .unwrap();
        d.status = Status::Sending;
    }
    drop(InFlight {
        owner: &b.store,
        id: &file_id,
        armed: true,
    });
    {
        let mut l = b.store.live.lock().unwrap();
        let d = l.find_draft(&file_id).unwrap();
        assert!(!d.progress.active());
        assert!(d.progress.stale);
        assert_eq!(d.status, Status::Failed);
    }
    assert!(
        call(
            &b,
            &token,
            "retry_send",
            json!({"send_id":file_id,"members":[retry]})
        )
        .await
        .is_err()
    );
    let mut changed = seat.clone();
    changed.room.version += 1;
    changed.room.members.pop();
    b.observe(&Notice::Room { seat: changed });
    let hidden = call(&b, &token, "get_send_status", json!({"send_id":id}))
        .await
        .unwrap();
    assert!(hidden.get("deliveries").is_none());
    for h in [a, first, late] {
        h.stop().await.unwrap();
    }
    b.shutdown();
    db.close().await;
}

#[tokio::test]
async fn membership_visibility_is_separate_and_staged_sends_cannot_follow_a_roster_change() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.db")).await.unwrap();
    let b = Bridge::load(
        dir.path(),
        db.clone(),
        std::env::current_exe().unwrap(),
        || Some((0, Policy::default())),
    );
    b.toggle(true).await.unwrap();
    let mut seat = crate::tests::room(&b).await;
    let rights = Rights {
        can_group: true,
        ..Default::default()
    };
    let token = secret(&config(
        &b.authorize(None, "只发".into(), vec![seat.key()], 7, false, rights)
            .await
            .unwrap(),
    ));
    let id = call(&b, &token, "list_group_members", json!({}))
        .await
        .unwrap()["items"][0]["conversation_id"]
        .clone();
    assert!(
        call(
            &b,
            &token,
            "list_group_members",
            json!({"conversation_id":id})
        )
        .await
        .is_err()
    );
    assert!(
        call(
            &b,
            &token,
            "send_group_message",
            json!({"conversation_id":id,"text":"a","mentions":[identifier()]})
        )
        .await
        .is_err()
    );
    assert!(
        call(
            &b,
            &token,
            "send_message",
            json!({"conversation_id":id,"text":"a"})
        )
        .await
        .is_err()
    );
    let mut ids = vec![];
    for text in ["一", "二", "三"] {
        let d = stage(
            &b,
            &token,
            "send_group_message",
            json!({"conversation_id":id,"text":text}),
        )
        .await
        .unwrap();
        assert!(d.get("deliveries").is_none());
        ids.push(d["send_id"].as_str().unwrap().to_owned());
    }
    assert!(
        call(
            &b,
            &token,
            "retry_send",
            json!({"send_id":ids[0],"members":[identifier()]})
        )
        .await
        .is_err()
    );
    seat.room.version += 1;
    seat.room.members.pop();
    b.observe(&Notice::Room { seat });
    let drafts = b.desktop_drafts().unwrap();
    assert_eq!(drafts[0]["status"], "cancelled");
    assert_eq!(drafts[1]["status"], "cancelled");
    assert_eq!(drafts[2]["status"], "cancelled");
    b.shutdown();
    db.close().await;
}
