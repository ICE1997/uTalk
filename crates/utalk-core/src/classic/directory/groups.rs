use super::*;
use crate::rooms::{Book, Edit, Post, Seat, State, Update, new_id};
use tokio::sync::mpsc::UnboundedReceiver as Rx;

mod mixed;

async fn next_room(events: &mut Rx<Event>) -> Update {
    loop {
        match events.recv().await.unwrap() {
            Event::Space(update) => return *update,
            Event::Incoming { .. } | Event::Outgoing { .. } => {
                panic!("native group leaked into direct conversation")
            }
            _ => (),
        }
    }
}
async fn roster(events: &mut Rx<Event>) -> Seat {
    match next_room(events).await {
        Update::Roster(s) => s,
        _ => panic!("expected roster"),
    }
}
async fn live(events: &mut Rx<Event>) {
    while !matches!(events.recv().await,Some(Event::Online{peer}) if peer.native_chat && peer.native_info.groups)
    {
    }
}
fn post(s: &Seat, text: &str) -> Post {
    Post {
        room: s.room.id.clone(),
        version: s.room.version,
        id: new_id(),
        text: text.into(),
        reply: None,
        mentions: vec![],
    }
}
async fn node(local: Addr, other: Addr, id: String) -> (Handle, Rx<Event>) {
    restore(
        local,
        other,
        Book {
            me: id,
            ..Default::default()
        },
    )
    .await
}
async fn restore(local: Addr, other: Addr, book: Book) -> (Handle, Rx<Event>) {
    cluster_node(local, vec![other], book).await
}
async fn cluster_node(local: Addr, targets: Vec<Addr>, book: Book) -> (Handle, Rx<Event>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let cfg = Config {
        bind: local,
        nwt: true,
        targets,
        nick: format!("用户{}", local.ip()),
        department: "研发".into(),
    };
    let h = start_native_only(cfg, book, Default::default(), move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    assert!(h.nwt_profiles());
    (h, rx)
}
#[tokio::test]
#[ignore = "requires loopback UDP 9011/9012"]
async fn directory_loopback_native_group() {
    tokio::time::timeout(Duration::from_secs(25), roundtrip())
        .await
        .unwrap()
}

async fn room_file(events: &mut Rx<Event>, outgoing: bool, folder: bool) -> Transfer {
    let Update::Message {
        file: Some(item),
        details,
        ..
    } = next_room(events).await
    else {
        panic!("missing group share")
    };
    assert_eq!(item.outgoing, outgoing);
    assert_eq!(item.folder, folder);
    assert!(!item.file.image);
    if outgoing {
        assert_eq!(details.deliveries[0].uid.as_ref(), Some(&item.uid));
    }
    *item
}

// Simulate the persisted result of a previous interrupted group transfer.
// A re-offer always has a new share ID, folder channel and file ID.
async fn checkpoint(
    out: &std::path::Path,
    sender: String,
    relative: &str,
    modified: u64,
    data: &[u8],
) {
    use crate::{
        resume::{Cache, Source},
        transfer::Counter,
    };
    let mut cache = Cache::new(out, Counter::default().with_source(Source::Classic(sender))).await;
    let (file, path) = tempfile::NamedTempFile::new_in(out).unwrap().into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let part = cache
        .prepare(&path, &mut file, relative, data.len() as u64, modified)
        .await
        .unwrap();
    cache
        .part(part)
        .write(&mut file, &data[..32768])
        .await
        .unwrap();
    file.sync_all().await.unwrap();
    drop(file);
    let loss = std::io::ErrorKind::ConnectionReset;
    assert!(cache.finish::<()>(Err(loss.into())).await.is_err());
}

async fn selected_documents(
    owner: &Handle,
    seat: &Seat,
    tx: &mut Rx<Event>,
    first: &mut Rx<Event>,
    member: &str,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("示例.png");
    std::fs::write(
        &path,
        include_bytes!("../../../../../src-tauri/icons/icon.png"),
    )
    .unwrap();
    let parts = || {
        vec![
            rooms::Inline::Text {
                text: "说明".into(),
                mentions: vec![],
            },
            rooms::Inline::Image(path.clone()),
        ]
    };
    let target = || vec![member.to_owned()];
    let mut stale = post(seat, "");
    stale.version -= 1;
    assert!(
        owner
            .post_rich_selected(stale, parts(), target())
            .await
            .is_err()
    );
    assert!(
        owner
            .post_rich_selected(post(seat, ""), parts(), vec![member.to_owned(); 2])
            .await
            .is_err()
    );
    assert!(
        owner
            .post_selected(post(seat, "不可发送"), None, vec![])
            .await
            .is_err()
    );
    let plain = post(seat, "仅补发给第一位成员");
    let rich = post(seat, "");
    owner
        .post_selected(plain.clone(), None, target())
        .await
        .unwrap();
    owner
        .post_rich_selected(rich.clone(), parts(), target())
        .await
        .unwrap();
    for (rx, outgoing) in [(tx, true), (first, false)] {
        for index in 0..3 {
            let Update::Message {
                details,
                text,
                file,
                ..
            } = next_room(rx).await
            else {
                panic!()
            };
            if outgoing {
                assert_eq!(details.deliveries.len(), 1);
                let delivery = &details.deliveries[0];
                assert_eq!(delivery.member.id, member);
                assert_eq!(delivery.uid.as_ref(), file.as_ref().map(|f| &f.uid));
                assert_eq!(delivery.status, if index == 2 { "pending" } else { "sent" });
            }
            if index == 0 {
                assert_eq!(details.id, plain.id);
                assert_eq!(text, plain.text);
            } else {
                assert_eq!(details.document.as_ref(), Some(&rich.id));
                if index == 1 {
                    assert_eq!(text, "说明");
                } else {
                    assert_eq!(file.unwrap().classic_document.as_ref(), Some(&rich.id));
                }
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires three loopback addresses with UDP 9011/9012"]
async fn directory_loopback_independent_group_recipients() {
    tokio::time::timeout(Duration::from_secs(25), async {
        let [a, b, c] = [1, 2, 3].map(|n| Addr::new(Ipv4Addr::new(127, 0, 0, n), PORT));
        let [x, y, z] = [new_id(), new_id(), new_id()];
        let (owner, mut tx) = cluster_node(
            a,
            vec![b, c],
            Book {
                me: x,
                ..Default::default()
            },
        )
        .await;
        let (one, mut first) = node(b, a, y.clone()).await;
        let (two, mut second) = node(c, a, z.clone()).await;
        for h in [&owner, &one, &two] {
            h.discover().await.unwrap();
        }
        let mut online = std::collections::HashSet::new();
        while online.len() < 2 {
            if let Event::Online { peer } = tx.recv().await.unwrap()
                && peer.native_chat
                && peer.native_info.groups
            {
                online.insert(*peer.addr.ip());
            }
        }
        live(&mut first).await;
        live(&mut second).await;
        let id = format!("nwt:{}", new_id());
        owner
            .edit_room(Edit::Save {
                id: id.clone(),
                name: "多人收件".into(),
                version: 0,
                announcement: String::new(),
                members: vec![y.clone(), z.clone()],
            })
            .await
            .unwrap();
        let mut seat = roster(&mut tx).await;
        for (receiver, rx, member) in [(&one, &mut first, &y), (&two, &mut second, &z)] {
            assert_eq!(roster(rx).await.state, State::Invited);
            receiver
                .edit_room(Edit::Join { id: id.clone() })
                .await
                .unwrap();
            while !seat.room.joined(member) {
                seat = roster(&mut tx).await;
            }
        }
        while !roster(&mut first).await.room.joined(&z) {}
        selected_documents(&owner, &seat, &mut tx, &mut first, &y).await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("同一附件.bin");
        std::fs::write(&file, b"test").unwrap();
        owner
            .post(post(&seat, ""), Some((file, false)))
            .await
            .unwrap();
        let Update::Message {
            details,
            file: Some(primary),
            ..
        } = next_room(&mut tx).await
        else {
            panic!()
        };
        assert_eq!(details.deliveries.len(), 2);
        assert_ne!(details.deliveries[0].uid, details.deliveries[1].uid);
        let mut cards = Vec::new();
        for rx in [&mut first, &mut second] {
            loop {
                if let Update::Message { file, .. } = next_room(rx).await {
                    // Only the first member received the preceding text and rich
                    // document. This ordinary file must be next for both peers.
                    let card = file.expect("unexpected group text");
                    assert_eq!(card.file.name, "同一附件.bin");
                    cards.push(card);
                    break;
                }
            }
        }
        assert_ne!(
            cards[0].group_share.as_ref().unwrap().ticket,
            cards[1].group_share.as_ref().unwrap().ticket
        );
        one.cancel(cards[0].uid.clone()).await.unwrap();
        for n in 0..2 {
            if n == 1 {
                two.retry_group(*cards[1].clone()).await.unwrap();
            }
            two.accept(cards[1].uid.clone(), dir.path().to_path_buf())
                .await
                .unwrap();
            loop {
                if let Event::Transfer { item } = second.recv().await.unwrap()
                    && item.stage == Stage::Completed
                {
                    assert_eq!(item.uid, cards[1].uid);
                    assert_eq!(std::fs::read(item.path.unwrap()).unwrap(), b"test");
                    break;
                }
            }
        }
        // Simulate retry from a journal row whose primary member is now offline.
        let mut retry = *primary;
        retry.uid = details
            .deliveries
            .iter()
            .find(|d| d.member.id == z)
            .unwrap()
            .uid
            .clone()
            .unwrap();
        retry.group_share.as_mut().unwrap().member = new_id();
        let mut completions = 0;
        while completions < 2 {
            if let Event::Transfer { item } = tx.recv().await.unwrap()
                && item.uid == retry.uid
                && item.stage == Stage::Completed
            {
                completions += 1;
            }
        }
        assert!(owner.retry_group_as_direct(retry.clone()).await.is_err());
        owner.retry_group(retry.clone()).await.unwrap();
        assert!(owner.retry_group(retry).await.is_err());
        let offered = room_file(&mut second, false, false).await;
        assert_eq!(
            offered.group_share.unwrap().ticket,
            cards[1].group_share.as_ref().unwrap().ticket
        );
        // Use the same room for the explicit member-delivery mode. Both
        // recipients must see a direct offer, never a second group document.
        async fn direct(rx: &mut Rx<Event>) -> Transfer {
            loop {
                match rx.recv().await.unwrap() {
                    Event::Transfer { item } if !item.outgoing && item.stage == Stage::Waiting => {
                        assert!(item.group_share.is_none() && item.classic_document.is_none());
                        return item;
                    }
                    Event::Space(u) if matches!(*u, Update::Message { .. }) => {
                        panic!("unexpected group card")
                    }
                    _ => {}
                }
            }
        }
        let src = dir.path().join("逐人.bin");
        let data = vec![59u8; 80_000];
        std::fs::write(&src, &data).unwrap();
        let part = rooms::Attachment::MemberFile(src);
        assert!(
            owner
                .post_bundle(post(&seat, "混合"), vec![part.clone()])
                .await
                .is_err()
        );
        assert!(
            owner
                .post_bundle(post(&seat, ""), vec![part.clone(), part.clone()])
                .await
                .is_err()
        );
        owner
            .post_bundle(post(&seat, ""), vec![part])
            .await
            .unwrap();
        let Update::Message {
            details,
            file: Some(sent),
            ..
        } = next_room(&mut tx).await
        else {
            panic!()
        };
        assert!(sent.classic_document.is_none());
        assert!(details.deliveries.iter().all(|d| d.individual));
        assert!(sent.group_share.as_ref().unwrap().ticket.is_none());
        let modified = sent.file.modified;
        let mut retry = *sent;
        let uid = |id: &str| {
            details
                .deliveries
                .iter()
                .find(|d| d.member.id == id)
                .unwrap()
                .uid
                .clone()
                .unwrap()
        };
        assert_ne!(uid(&y), uid(&z));
        let other = direct(&mut first).await;
        let original = direct(&mut second).await;
        one.cancel(other.uid).await.unwrap();
        let out = tempfile::tempdir().unwrap();
        two.accept(original.uid, out.path().into()).await.unwrap();
        let mut pending = std::collections::HashSet::from([uid(&y), uid(&z)]);
        while !pending.is_empty() {
            if let Event::Transfer { item } = tx.recv().await.unwrap()
                && matches!(item.stage, Stage::Rejected | Stage::Completed)
                && pending.remove(&item.uid)
            {
                assert_eq!(item.stage == Stage::Rejected, item.uid == uid(&y));
            }
        }
        retry.uid = uid(&y);
        assert!(owner.retry_group(retry.clone()).await.is_err());
        retry.uid = uid(&z);
        retry.group_share.as_mut().unwrap().post = new_id();
        assert!(owner.retry_group(retry.clone()).await.is_err());
        retry.group_share.as_mut().unwrap().post = details.id.clone();
        // Neither the primary member nor any ticket from history routes the retry.
        retry.group_share.as_mut().unwrap().member = y;
        retry.group_share.as_mut().unwrap().ticket = Some(new_id());
        owner.retry_group(retry.clone()).await.unwrap();
        assert!(owner.retry_group(retry).await.is_err());
        let repeated = direct(&mut second).await;
        assert_ne!(original.packet, repeated.packet);
        let out = tempfile::tempdir().unwrap();
        checkpoint(
            out.path(),
            format!("file/{}/{}\0逐人.bin", a.ip(), seat.me),
            "",
            modified,
            &data,
        )
        .await;
        two.accept(repeated.uid.clone(), out.path().into())
            .await
            .unwrap();
        for rx in [&mut tx, &mut second] {
            loop {
                match rx.recv().await.unwrap() {
                    Event::Transfer { item }
                        if item.stage == Stage::Completed
                            && (item.uid == uid(&z) || item.uid == repeated.uid) =>
                    {
                        assert_eq!(item.resumed, 32768 - 4096);
                        if item.outgoing {
                            assert!(item.group_share.unwrap().repeated);
                        } else {
                            assert_eq!(std::fs::read(item.path.unwrap()).unwrap(), data);
                        }
                        break;
                    }
                    Event::Space(u) if matches!(*u, Update::Message { .. }) => {
                        panic!("duplicate group post")
                    }
                    _ => (),
                }
            }
        }
        while let Ok(e) = first.try_recv() {
            assert!(!matches!(e,Event::Transfer { item } if item.stage == Stage::Waiting));
        }
        // Abort an actual shared download deterministically. The size check
        // fails before any data is sent. Restore the fixture before switching.
        let src = dir.path().join("补发.bin");
        std::fs::write(&src, &data).unwrap();
        let mtime = std::fs::metadata(&src).unwrap().modified().unwrap();
        owner
            .post(post(&seat, ""), Some((src.clone(), false)))
            .await
            .unwrap();
        let Update::Message {
            details,
            file: Some(mut share),
            ..
        } = next_room(&mut tx).await
        else {
            panic!()
        };
        let _other = room_file(&mut first, false, false).await;
        let pull = room_file(&mut second, false, false).await;
        share.uid = details
            .deliveries
            .iter()
            .find(|d| d.member.id == z)
            .unwrap()
            .uid
            .clone()
            .unwrap();
        std::fs::write(&src, b"changed").unwrap();
        two.accept(pull.uid, out.path().into()).await.unwrap();
        loop {
            if let Event::Transfer { item } = tx.recv().await.unwrap()
                && item.uid == share.uid
                && item.stage == Stage::Failed
            {
                assert_eq!(
                    item.failure,
                    Some(utalk_domain::TransferFailure::SourceChanged)
                );
                break;
            }
        }
        std::fs::write(&src, &data).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&src)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        owner.retry_group_as_direct(*share.clone()).await.unwrap();
        assert!(owner.retry_group_as_direct(*share.clone()).await.is_err());
        let private = direct(&mut second).await;
        two.accept(private.uid, out.path().into()).await.unwrap();
        for rx in [&mut tx, &mut second] {
            loop {
                if let Event::Transfer { item } = rx.recv().await.unwrap()
                    && item.stage == Stage::Completed
                    && item.file.name == "补发.bin"
                {
                    if item.outgoing {
                        assert_eq!(item.uid, share.uid);
                        assert_eq!(item.classic_document, share.classic_document);
                        let link = item.group_share.unwrap();
                        assert!(link.ticket.is_none() && link.repeated);
                        assert_eq!(link.member, z);
                    } else {
                        assert_eq!(std::fs::read(item.path.unwrap()).unwrap(), data);
                    }
                    break;
                }
            }
        }
        // Stage both recipients before dispatch, then send just one native
        // folder invitation. Stale endpoints must not receive any attachment.
        let root = dir.path().join("目录24");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/测试.bin"), &data).unwrap();
        let checked = crate::CheckedOffer::inspect(&root).await.unwrap();
        let snap = checked.snapshot().clone();
        checked
            .plan_group(&owner, post(&seat, ""), true, true)
            .await
            .unwrap();
        let Update::Message {
            details,
            file: Some(staged),
            ..
        } = next_room(&mut tx).await
        else {
            panic!()
        };
        assert_eq!(details.deliveries.len(), 2);
        assert!(
            details
                .deliveries
                .iter()
                .all(|d| d.individual && d.status == "queued")
        );
        let group = staged.group_share.unwrap();
        let plan = group.plan.unwrap();
        assert_eq!(plan.snapshot, snap);
        assert_eq!(plan.addresses[&z], c);
        let uid = details
            .deliveries
            .iter()
            .find(|d| d.member.id == z)
            .unwrap()
            .uid
            .clone()
            .unwrap();
        let target = |addr| crate::GroupTarget {
            uid: uid.clone(),
            room: seat.room.id.clone(),
            author: seat.me.clone(),
            post: group.post.clone(),
            member: z.clone(),
            addr: Some(addr),
            individual: true,
            repeated: false,
            document: None,
            auto_until: group.auto_until,
        };
        assert!(
            crate::CheckedOffer::inspect(&root)
                .await
                .unwrap()
                .send_group(&owner, target(b))
                .await
                .is_err()
        );
        assert_eq!(
            owner.group_endpoint(&seat.room.id, &z, true).await.unwrap(),
            c
        );
        owner.invite_group(&plan, target(c)).await.unwrap();
        let invitation = direct(&mut second).await;
        assert!(invitation.folder);
        two.accept(invitation.uid, out.path().into()).await.unwrap();
        for rx in [&mut tx, &mut second] {
            loop {
                if let Event::Transfer { item } = rx.recv().await.unwrap()
                    && item.file.name == "目录24"
                    && !matches!(
                        item.stage,
                        Stage::Waiting | Stage::Queued | Stage::Transferring
                    )
                {
                    assert_eq!(item.stage, Stage::Completed, "{:?}", item.detail);
                    if item.outgoing {
                        assert_eq!(item.uid, uid);
                        assert_eq!(item.group_share.unwrap().member, z);
                    } else {
                        assert_eq!(
                            std::fs::read(item.path.unwrap().join("sub/测试.bin")).unwrap(),
                            data
                        );
                    }
                    break;
                }
            }
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(150), direct(&mut first))
                .await
                .is_err()
        );
        // Explicit retries must reach the receiver even if the first
        // document is still in its deduplication window.
        let src = root.join("sub/测试.bin");
        crate::CheckedOffer::inspect(&src)
            .await
            .unwrap()
            .plan_group(&owner, post(&seat, ""), false, false)
            .await
            .unwrap();
        let Update::Message {
            details,
            file: Some(staged),
            ..
        } = next_room(&mut tx).await
        else {
            panic!()
        };
        let uid = details
            .deliveries
            .iter()
            .find(|d| d.member.id == z)
            .unwrap()
            .uid
            .clone()
            .unwrap();
        let mut previous = None;
        for repeated in [false, true] {
            let job = crate::GroupTarget {
                uid: uid.clone(),
                room: seat.room.id.clone(),
                author: seat.me.clone(),
                post: details.id.clone(),
                member: z.clone(),
                addr: Some(c),
                individual: false,
                repeated,
                document: staged.classic_document.clone(),
                auto_until: 0,
            };
            crate::CheckedOffer::inspect(&src)
                .await
                .unwrap()
                .send_group(&owner, job)
                .await
                .unwrap();
            let t = room_file(&mut second, false, false).await;
            let share = t.group_share.unwrap();
            assert_ne!(previous, share.ticket);
            previous = share.ticket;
            two.accept(t.uid, out.path().into()).await.unwrap();
            for rx in [&mut tx, &mut second] {
                loop {
                    if let Event::Transfer { item } = rx.recv().await.unwrap()
                        && item.file.name == "测试.bin"
                        && item.stage == Stage::Completed
                    {
                        if item.outgoing {
                            assert_eq!(item.uid, uid);
                            assert_eq!(item.group_share.unwrap().repeated, repeated);
                        } else {
                            assert_eq!(std::fs::read(item.path.unwrap()).unwrap(), data);
                        }
                        break;
                    }
                }
            }
        }
        owner.cancel(uid).await.unwrap();
        for h in [&one, &two, &owner] {
            h.stop().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires three loopback addresses with UDP 9011/9012"]
async fn directory_loopback_address_change_rechecks_uid_and_limits_profile_updates() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let a = Addr::new(Ipv4Addr::new(127, 0, 0, 90), PORT);
        let b = Addr::new(Ipv4Addr::new(127, 0, 0, 91), PORT);
        let c = Addr::new(Ipv4Addr::new(127, 0, 0, 92), PORT);
        let uid = new_id();
        let (local, mut events) = node(a, b, new_id()).await;
        let (old, mut former) = node(b, a, uid.clone()).await;
        local.discover().await.unwrap();
        live(&mut events).await;
        live(&mut former).await;
        let (new, mut moved) = node(c, a, uid.clone()).await;
        assert!(local.check_native_move(b, c, uid.clone()).await.is_err());
        local
            .set_discovery(vec![c], "总部/研发/新组".into())
            .await
            .unwrap();
        assert!(matches!(events.recv().await, Some(Event::Offline { addr, .. }) if addr == b));
        live(&mut events).await;
        let card = loop {
            if let Some(Event::Online { peer }) = moved.recv().await
                && peer.native_chat
            {
                break peer;
            }
        };
        assert_eq!(card.group, "总部/研发/新组");
        local.check_native_move(b, c, uid.clone()).await.unwrap();
        assert!(local.check_native_move(c, b, uid).await.is_err());
        assert!(local.check_native_move(b, c, new_id()).await.is_err());
        while let Ok(evt) = former.try_recv() {
            assert!(!matches!(evt, Event::Online { peer } if peer.group == "总部/研发/新组"));
        }
        local.stop().await.unwrap();
        old.stop().await.unwrap();
        new.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires two loopback addresses with UDP 9011/9012"]
async fn directory_loopback_retry_missed_discovery() {
    tokio::time::timeout(Duration::from_secs(12), async {
        let a = Addr::new(Ipv4Addr::LOCALHOST, PORT);
        let b = Addr::new(Ipv4Addr::new(127, 0, 0, 2), PORT);
        let lost = UdpSocket::bind((*b.ip(), wire::PORT)).await.unwrap();
        let (first, mut left) = node(a, b, new_id()).await;
        first.discover().await.unwrap();
        let mut packet = [0; wire::SIZE];
        assert_eq!(lost.recv_from(&mut packet).await.unwrap().1.ip(), *a.ip());
        drop(lost);
        // The other endpoint starts after the first probe. No discovery
        // command on this side and no explicit retry on the initiating side.
        let (late, mut right) = node(b, a, new_id()).await;
        live(&mut left).await;
        live(&mut right).await;
        first.stop().await.unwrap();
        late.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires two loopback addresses with UDP 9011/9012"]
async fn directory_loopback_live_card_and_photo() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let a = Addr::new(Ipv4Addr::LOCALHOST, PORT);
        let b = Addr::new(Ipv4Addr::new(127, 0, 0, 2), PORT);
        let x = new_id();
        let (owner, mut left) = node(a, b, x.clone()).await;
        let (user, mut right) = node(b, a, new_id()).await;
        owner.discover().await.unwrap();
        user.discover().await.unwrap();
        live(&mut left).await;
        live(&mut right).await;
        let bytes = include_bytes!("../../../../../src-tauri/icons/icon.png");
        owner
            .update_card(1, "研发 & 测试".into(), Some(bytes.to_vec()))
            .await
            .unwrap();
        loop {
            if let Event::Online { peer } = right.recv().await.unwrap()
                && peer.native_info.custom_avatar
            {
                assert_eq!(peer.native_info.signature, "研发 & 测试");
                assert_eq!(peer.native_info.status, Some(NativeStatus::Busy));
                assert_eq!(user.native_avatar(peer.addr, &x).await.unwrap(), bytes);
                break;
            }
        }
        for invalid in ["研发//一组", "总部/研发/平台/一组", "测试🙂"] {
            assert!(owner.set_discovery(vec![b], invalid.into()).await.is_err());
        }
        for (value, expected) in [
            ("总部 / 研发 / 平台", "总部/研发/平台"),
            ("总部/设计/一组", "总部/设计/一组"),
            ("", ""),
        ] {
            owner.set_discovery(vec![b], value.into()).await.unwrap();
            let Event::Online { peer } = right.recv().await.unwrap() else {
                panic!("department update dropped the active route");
            };
            assert_eq!(peer.group, expected);
            assert!(peer.native_chat && peer.native_info.custom_avatar);
            assert_eq!(peer.native_info.signature, "研发 & 测试");
        }
        owner.update_card(3, String::new(), None).await.unwrap();
        loop {
            if let Event::Online { peer } = right.recv().await.unwrap()
                && peer.native_info.status == Some(NativeStatus::Away)
            {
                assert!(!peer.native_info.custom_avatar && peer.native_info.signature.is_empty());
                assert!(peer.group.is_empty());
                assert!(user.native_avatar(peer.addr, &x).await.is_err());
                break;
            }
        }
        user.stop().await.unwrap();
        owner.stop().await.unwrap();
    })
    .await
    .unwrap();
}
#[tokio::test]
#[ignore = "requires two loopback addresses with UDP 9011/9012"]
async fn directory_loopback_direct_retrieve_both_directions() {
    async fn check_direct(
        h: &Handle,
        tx: &mut Rx<Event>,
        rx: &mut Rx<Event>,
        addr: Addr,
        uid: &str,
    ) {
        h.native_text(addr, uid.into(), "仅供测试".into(), None)
            .await
            .unwrap();
        let doc = loop {
            if let Event::Outgoing {
                document: Some(d), ..
            } = tx.recv().await.unwrap()
            {
                break d;
            }
        };
        loop {
            if let Event::Incoming { document, .. } = rx.recv().await.unwrap() {
                assert_eq!(document.as_ref(), Some(&doc));
                break;
            }
        }
        assert!(h.recall_native(addr, new_id(), doc.clone()).await.is_err());
        h.recall_native(addr, uid.into(), doc.clone())
            .await
            .unwrap();
        for (events, mine) in [(tx, true), (rx, false)] {
            let Update::Recall {
                target,
                room,
                outgoing,
                ..
            } = next_room(events).await
            else {
                panic!("missing direct recall")
            };
            assert!(room.is_none());
            assert_eq!(target, doc);
            assert_eq!(outgoing, mine);
        }
    }
    tokio::time::timeout(Duration::from_secs(15), check_documents())
        .await
        .unwrap();
    async fn check_documents() {
        let a = Addr::new(Ipv4Addr::LOCALHOST, PORT);
        let b = Addr::new(Ipv4Addr::new(127, 0, 0, 2), PORT);
        let (x, y) = (new_id(), new_id());
        let (owner, mut left) = node(a, b, x.clone()).await;
        let (user, mut right) = node(b, a, y.clone()).await;
        owner.discover().await.unwrap();
        user.discover().await.unwrap();
        live(&mut left).await;
        live(&mut right).await;
        owner
            .check_native_move(Addr::new(Ipv4Addr::new(127, 0, 0, 4), PORT), b, y.clone())
            .await
            .unwrap();
        assert!(owner.check_native_move(a, b, new_id()).await.is_err());
        assert!(owner.check_native_move(b, b, y.clone()).await.is_err());
        check_direct(&owner, &mut left, &mut right, b, &y).await;
        check_direct(&user, &mut right, &mut left, a, &x).await;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.png");
        std::fs::write(
            &path,
            include_bytes!("../../../../../src-tauri/icons/icon.png"),
        )
        .unwrap();
        let text = |s: &str| rooms::Inline::Text {
            text: s.into(),
            mentions: vec![],
        };
        let image = || rooms::Inline::Image(path.clone());
        assert!(
            owner
                .native_rich(b, new_id(), vec![image(), text("不能错投")], None)
                .await
                .is_err()
        );
        assert!(
            owner
                .native_rich(
                    b,
                    y.clone(),
                    vec![
                        text("不能部分提交"),
                        image(),
                        rooms::Inline::Image(dir.path().join("missing.png"))
                    ],
                    None
                )
                .await
                .is_err()
        );
        owner
            .native_rich(
                b,
                y.clone(),
                vec![text("上文"), image(), image(), text("下文")],
                None,
            )
            .await
            .unwrap();
        let mut doc = None;
        let mut packet = None;
        for (events, mine) in [(&mut left, true), (&mut right, false)] {
            let mut index = 0;
            let mut ids = std::collections::HashSet::new();
            while index < 4 {
                let (mid, n) = match events.recv().await.unwrap() {
                    Event::Outgoing {
                        id, text, document, ..
                    } if mine => {
                        assert_eq!(text, if index == 0 { "上文" } else { "下文" });
                        (document, id)
                    }
                    Event::Incoming {
                        id,
                        text,
                        document,
                        segment,
                        ..
                    } if !mine => {
                        assert_eq!(index, segment);
                        assert_eq!(text, if index == 0 { "上文" } else { "下文" });
                        (document, id)
                    }
                    Event::Transfer { item } if !item.image_acknowledged => {
                        assert!(index == 1 || index == 2);
                        assert_eq!(item.outgoing, mine);
                        assert!(ids.insert(item.file.id));
                        (item.classic_document, item.packet)
                    }
                    _ => continue,
                };
                let mid = mid.unwrap();
                assert_eq!(&mid, doc.get_or_insert(mid.clone()));
                assert_eq!(n, *packet.get_or_insert(n));
                index += 1;
            }
        }
        let mut ack = 0;
        let mut delivered = false;
        while ack < 2 || !delivered {
            match left.recv().await.unwrap() {
                Event::Delivered { id, .. } if Some(id) == packet => delivered = true,
                Event::Transfer { item } if item.image_acknowledged => ack += 1,
                _ => (),
            }
        }
        let doc = doc.unwrap();
        owner
            .recall_native(b, y.clone(), doc.clone())
            .await
            .unwrap();
        for events in [&mut left, &mut right] {
            let mut stopped = 0;
            loop {
                match events.recv().await.unwrap() {
                    Event::Transfer { item } if item.stage == Stage::Cancelled => stopped += 1,
                    Event::Space(u) => {
                        if let Update::Recall { target, .. } = *u {
                            assert_eq!(target, doc);
                            break;
                        }
                    }
                    _ => (),
                }
            }
            assert_eq!(stopped, 2);
        }
        user.stop().await.unwrap();
        owner.stop().await.unwrap();
    }
}

async fn roundtrip() {
    let a = Addr::new(Ipv4Addr::LOCALHOST, PORT);
    let b = Addr::new(Ipv4Addr::new(127, 0, 0, 2), PORT);
    let x = new_id();
    let y = new_id();
    let (owner, mut left) = node(a, b, x.clone()).await;
    let (user, mut right) = node(b, a, y.clone()).await;
    owner.discover().await.unwrap();
    user.discover().await.unwrap();
    live(&mut left).await;
    live(&mut right).await;
    let id = format!("nwt:{}", new_id());
    let save = |version, members| Edit::Save {
        id: id.clone(),
        version,
        name: "测试 <A & B>".into(),
        announcement: format!("版本 {version}"),
        members,
    };
    owner.edit_room(save(0, vec![y.clone()])).await.unwrap();
    let pending = roster(&mut left).await;
    assert!(!pending.room.joined(&y));
    let invite = roster(&mut right).await;
    assert_eq!(invite.state, State::Invited);
    assert!(user.post(post(&invite, "未加入"), None).await.is_err());
    assert!(owner.post(post(&pending, "仅群主"), None).await.is_err());
    user.edit_room(Edit::Join { id: id.clone() }).await.unwrap();
    let waiting = roster(&mut right).await;
    assert!(!waiting.native.as_ref().unwrap().synced);
    let joined = roster(&mut left).await;
    assert!(joined.room.joined(&y));
    let active = roster(&mut right).await;
    assert!(active.native.as_ref().unwrap().synced);
    assert_eq!(active.room.name, joined.room.name);
    assert!(
        user.edit_room(save(active.room.version, vec![]))
            .await
            .is_err()
    );
    assert!(
        owner
            .edit_room(save(pending.room.version, vec![]))
            .await
            .is_err()
    );
    {
        owner
            .post(post(&joined, "你好 & <原生群>"), None)
            .await
            .unwrap();
        let Update::Message { details, .. } = next_room(&mut left).await else {
            panic!()
        };
        assert_eq!(details.deliveries[0].status, "sent");
        let target = details.id.clone();
        let Update::Message { details, text, .. } = next_room(&mut right).await else {
            panic!()
        };
        assert_eq!(details.author.id, x);
        assert_eq!(text, "你好 & <原生群>");
        assert_eq!(details.id, target);
        owner
            .recall(Some(id.clone()), target.clone(), vec![y.clone()])
            .await
            .unwrap();
        for (events, mine) in [(&mut left, true), (&mut right, false)] {
            assert!(
                matches!(next_room(events).await,Update::Recall{target:doc,room:Some(room),author,outgoing,..} if doc==target&&room==id&&author==x&&mine==outgoing)
            );
        }
    }
    user.post(post(&active, "回信"), None).await.unwrap();
    let _ = next_room(&mut right).await;
    assert!(
        matches!(next_room(&mut left).await,Update::Message{details,..} if details.author.id==y)
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.png");
    let image = include_bytes!("../../../../../src-tauri/icons/icon.png");
    std::fs::write(&path, image).unwrap();
    // File and folder cards stay in their room, even in opposite directions.
    let root = dir.path().join("设计 & 文档");
    std::fs::create_dir_all(root.join("空目录")).unwrap();
    let data = vec![0x5a; 70_000];
    std::fs::write(root.join("记录.bin"), &data).unwrap();
    let tree = crate::Folder::inspect(root.clone()).await.unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    owner
        .post(post(&joined, ""), Some((root.join("记录.bin"), false)))
        .await
        .unwrap();
    let sent = room_file(&mut left, true, false).await;
    let file = room_file(&mut right, false, false).await;
    assert_eq!(file.file.name, "记录.bin");
    assert_eq!(file.file.size, 70_000);
    user.post_folder(post(&active, ""), tree).await.unwrap();
    let tree_sent = room_file(&mut right, true, true).await;
    let folder = room_file(&mut left, false, true).await;
    assert_eq!(folder.file.size, 0);
    assert_eq!(folder.file.name, "设计 & 文档");
    checkpoint(
        &out,
        format!("{id}/{}/{x}\0记录.bin", a.ip()),
        "",
        sent.file.modified,
        &data,
    )
    .await;
    checkpoint(
        &out,
        format!("{id}/folder/{}/{y}\0设计 & 文档\0{}", b.ip(), data.len()),
        "记录.bin",
        sent.file.modified,
        &data,
    )
    .await;
    user.accept(file.uid.clone(), out.clone()).await.unwrap();
    owner.accept(folder.uid.clone(), out.clone()).await.unwrap();
    let repeat = file.clone();
    let repeat_tree = folder.clone();
    for (events, upload, download) in [(&mut left, sent, folder), (&mut right, tree_sent, file)] {
        let mut pending = std::collections::HashSet::from([upload.uid, download.uid]);
        while !pending.is_empty() {
            if let Event::Transfer { item } = events.recv().await.unwrap()
                && pending.contains(&item.uid)
            {
                assert!(
                    matches!(
                        item.stage,
                        Stage::Queued | Stage::Transferring | Stage::Completed
                    ),
                    "{item:?}"
                );
                if item.stage == Stage::Completed {
                    if item.folder {
                        assert_eq!((item.items, item.items_done), (2, 2));
                    }
                    assert_eq!(item.file.size, 70_000);
                    assert_eq!(item.resumed, 32_768 - 4_096);
                    pending.remove(&item.uid);
                }
            }
        }
    }
    assert_eq!(std::fs::read(out.join("记录.bin")).unwrap(), data);
    assert_eq!(
        std::fs::read(out.join("设计 & 文档/记录.bin")).unwrap(),
        data
    );
    assert!(out.join("设计 & 文档/空目录").is_dir());
    // Download again from the original card, including after a journal roundtrip.
    for (receiver, events, offer) in [
        (&user, &mut right, &repeat),
        (&owner, &mut left, &repeat_tree),
    ] {
        let saved = serde_json::to_vec(offer).unwrap();
        receiver
            .retry_group(serde_json::from_slice(&saved).unwrap())
            .await
            .unwrap();
        assert!(receiver.retry_group(offer.clone()).await.is_err());
        receiver
            .accept(offer.uid.clone(), out.clone())
            .await
            .unwrap();
        loop {
            match events.recv().await.unwrap() {
                Event::Transfer { item }
                    if item.uid == offer.uid && item.stage == Stage::Completed =>
                {
                    assert!(item.group_share.as_ref().unwrap().repeated);
                    assert_eq!(item.resumed, 0);
                    let mut dest = item.path.unwrap();
                    if item.folder {
                        dest.push("记录.bin");
                    }
                    assert_eq!(std::fs::read(dest).unwrap(), data);
                    break;
                }
                Event::Space(_) | Event::Incoming { .. } => panic!("repeat created a new message"),
                _ => {}
            }
        }
    }
    owner
        .post_bundle(
            post(&joined, "组合发送"),
            vec![
                rooms::Attachment::Image(path),
                rooms::Attachment::File(root.join("记录.bin")),
            ],
        )
        .await
        .unwrap();
    for rx in [&mut left, &mut right] {
        assert!(
            matches!(next_room(rx).await,Update::Message{text,file:None,..} if text=="组合发送")
        );
    }
    assert!(matches!(
        next_room(&mut left).await,
        Update::Message { file: Some(_), .. }
    ));
    let Update::Message { file: Some(f), .. } = next_room(&mut right).await else {
        panic!()
    };
    assert!(f.file.image);
    let upload = room_file(&mut left, true, false).await;
    let decline = room_file(&mut right, false, false).await;
    user.cancel(decline.uid).await.unwrap();
    owner.cancel(upload.uid).await.unwrap();
    user.accept(f.uid.clone(), dir.path().to_owned())
        .await
        .unwrap();
    loop {
        if let Event::Transfer { item } = right.recv().await.unwrap()
            && item.uid == f.uid
            && item.stage == Stage::Completed
        {
            assert_eq!(std::fs::read(item.path.unwrap()).unwrap(), image);
            break;
        }
    }
    // A single native txt/img/txt document may be withdrawn as a unit.
    let mixed = post(&joined, "");
    let doc = mixed.id.clone();
    let text = |s: &str| rooms::Inline::Text {
        text: s.into(),
        mentions: vec![],
    };
    owner
        .post_rich(
            mixed,
            vec![
                text("上文"),
                rooms::Inline::Image(dir.path().join("test.png")),
                text("下文"),
            ],
        )
        .await
        .unwrap();
    for events in [&mut left, &mut right] {
        for expected in [Some("上文"), None, Some("下文")] {
            let Update::Message {
                text,
                details,
                file,
                ..
            } = next_room(events).await
            else {
                panic!()
            };
            assert_eq!(details.document.as_ref(), Some(&doc));
            if let Some(expected) = expected {
                assert_eq!(text, expected);
            } else {
                assert_eq!(file.unwrap().classic_document.as_ref(), Some(&doc));
            }
        }
    }
    owner
        .recall(Some(id.clone()), doc.clone(), vec![y.clone()])
        .await
        .unwrap();
    for events in [&mut left, &mut right] {
        assert!(matches!(next_room(events).await,Update::Recall{target,..} if target==doc));
    }

    // A recalled attachment must no longer be downloadable from either side.
    for attachment in [
        rooms::Attachment::File(root.join("记录.bin")),
        rooms::Attachment::Image(dir.path().join("test.png")),
        rooms::Attachment::Folder(crate::Folder::inspect(root.clone()).await.unwrap()),
    ] {
        owner
            .post_bundle(post(&joined, ""), vec![attachment])
            .await
            .unwrap();
        let Update::Message {
            file: Some(sent), ..
        } = next_room(&mut left).await
        else {
            panic!()
        };
        let Update::Message {
            file: Some(received),
            ..
        } = next_room(&mut right).await
        else {
            panic!()
        };
        let doc = sent.classic_document.clone().unwrap();
        assert_eq!(received.classic_document.as_ref(), Some(&doc));
        owner
            .recall(Some(id.clone()), doc.clone(), vec![y.clone()])
            .await
            .unwrap();
        for events in [&mut left, &mut right] {
            assert!(matches!(next_room(events).await,Update::Recall{target,..} if target==doc));
        }
        assert!(user.accept(received.uid, out.clone()).await.is_err());
        assert!(owner.retry_group(*sent).await.is_err());
    }

    owner
        .edit_room(save(joined.room.version, vec![y.clone()]))
        .await
        .unwrap();
    let updated = roster(&mut left).await;
    assert_eq!(
        roster(&mut right).await.room.announcement,
        updated.room.announcement
    );
    owner
        .post(post(&updated, ""), Some((root.join("记录.bin"), false)))
        .await
        .unwrap();
    let revoked = room_file(&mut left, true, false).await;
    let stale = room_file(&mut right, false, false).await;
    owner
        .edit_room(save(updated.room.version, vec![]))
        .await
        .unwrap();
    let removed = roster(&mut left).await;
    assert_eq!(roster(&mut right).await.state, State::Removed);
    assert!(user.accept(stale.uid, out).await.is_err());
    assert!(user.retry_group(repeat).await.is_err());
    assert!(owner.cancel(revoked.uid).await.is_err());
    assert!(user.post(post(&active, "已移出"), None).await.is_err());
    owner
        .edit_room(save(removed.room.version, vec![y.clone()]))
        .await
        .unwrap();
    let _ = roster(&mut left).await;
    assert_eq!(roster(&mut right).await.state, State::Invited);
    user.edit_room(Edit::Leave { id: id.clone() })
        .await
        .unwrap();
    assert_eq!(roster(&mut right).await.state, State::Left);
    assert!(roster(&mut left).await.room.member(&y).is_none());
    owner.edit_room(Edit::Leave { id }).await.unwrap();
    assert_eq!(roster(&mut left).await.state, State::Closed);
    owner.stop().await.unwrap();
    user.stop().await.unwrap();
}

// Model a Classic owner that pushes a complete roster without an invite.
// Drive actual ENet sessions, including repeated frames, with no 2425 socket.
#[tokio::test]
#[ignore = "requires loopback UDP 9011/9012"]
async fn directory_loopback_classic_push_and_replay() {
    tokio::time::timeout(Duration::from_secs(15), classic_push())
        .await
        .unwrap();
}
async fn classic_push() {
    use crate::nwt_codec::group;
    use crate::rooms::{Classic, Member, Room};
    let a = Ipv4Addr::LOCALHOST;
    let b = Ipv4Addr::new(127, 0, 0, 2);
    let me = new_id();
    let owner = "b".repeat(32);
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    let mut remote = Worker::start(Settings {
        bind: b,
        device: [b'b'; 32],
        instance: [b'f'; 16],
        port: 0,
        diagnostics: Default::default(),
        name: "群主".into(),
        department: String::new(),
    })
    .await
    .unwrap();
    let announce = UdpSocket::bind((b, wire::PORT)).await.unwrap();
    let (local, mut events) = node(Addr::new(a, PORT), Addr::new(b, PORT), me.clone()).await;
    let mut beacon = wire::encode(wire::Presence::Entry, subnet, &[b'b'; 32], &[b'f'; 16]);
    beacon[280..].fill(0);
    let mut interval = tokio::time::interval(Duration::from_secs(3));
    loop {
        tokio::select! {
            _ = interval.tick() => {
                remote.observe(a, &me, subnet);
                announce.send_to(&beacon, (a, wire::PORT)).await.unwrap();
            }
            _ = live(&mut events) => break,
        }
    }
    let send = |bytes| remote.send(a, &me, None, false, bytes).unwrap();
    let id = format!("nwt:{}", new_id());
    let member = |id: &str| Member {
        id: id.into(),
        nick: id[..4].into(),
        joined: true,
    };
    let mut group = Seat {
        room: Room {
            id: id.clone(),
            version: 1,
            owner: owner.clone(),
            name: "协作".into(),
            announcement: String::new(),
            members: vec![member(&owner), member(&me)],
        },
        state: State::Active,
        me: owner.clone(),
        native: Some(Classic::default()),
    };
    group.native.as_mut().unwrap().user_version = 3;
    let push = group::roster(3003, &group);
    let msg = group::message(
        &id,
        33,
        serde_json::json!({"txt":{"t":"normal","v":"测试 & 群消息"}}),
    );
    let mut wrong = group.clone();
    wrong.room.owner = me.clone();
    send(group::roster(3003, &wrong));
    send(msg.clone());
    send(push.clone());
    send(push.clone());
    send(msg.clone());
    let invite = roster(&mut events).await;
    assert_eq!(invite.state, State::Invited);
    assert!(
        tokio::time::timeout(Duration::from_millis(220), next_room(&mut events))
            .await
            .is_err()
    );
    local
        .edit_room(Edit::Join { id: id.clone() })
        .await
        .unwrap();
    let joined = roster(&mut events).await;
    assert_eq!(joined.state, State::Active);
    assert!(joined.native.unwrap().synced);
    send(msg.clone());
    send(msg.clone());
    assert!(
        matches!(next_room(&mut events).await,Update::Message{details,text,..} if details.author.id==owner && text=="测试 & 群消息")
    );
    // Simulate a lost push while the owner connection stays up. An unchanged
    // refresh must not invalidate a draft or bump the local room revision.
    for changed in [false, true] {
        local.discover().await.unwrap();
        loop {
            if let Ok(NativeEvent {
                payload: Payload::Group(f),
                ..
            }) = remote.next()
                && f.id == id
                && f.code == 3006
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if changed {
            group.native.as_mut().unwrap().info_version = 1;
            group.room.announcement = "补发公告".into();
        }
        remote
            .send(a, &me, None, false, group::roster(3007, &group))
            .unwrap();
        if changed {
            let update = roster(&mut events).await;
            assert_eq!(update.room.version, joined.room.version + 1);
            assert_eq!(update.room.announcement, "补发公告");
            assert!(update.native.unwrap().synced);
        } else {
            assert!(
                tokio::time::timeout(Duration::from_millis(300), next_room(&mut events))
                    .await
                    .is_err()
            );
        }
    }
    let send = |bytes| remote.send(a, &me, None, false, bytes).unwrap();
    group.room.members.pop();
    send(group::roster(3003, &group)); // same version, different members
    group.native.as_mut().unwrap().user_version = 2;
    send(group::roster(3003, &group));
    group.native.as_mut().unwrap().user_version = 4;
    while remote.next().is_ok() {}
    let send = |bytes| remote.send(a, &me, None, false, bytes).unwrap();
    send(group::roster(3002, &group)); // info-only update invalidates our list
    let stale = roster(&mut events).await;
    assert_eq!(stale.state, State::Active);
    assert!(!stale.native.as_ref().unwrap().synced);
    assert!(local.post(post(&stale, "名单未确认"), None).await.is_err());
    // Deliberately ignore the first member query. Only a retry from the
    // joined device can recover, and a negative response must stop it.
    let mut queries = 0;
    while queries < 2 {
        if let Ok(NativeEvent {
            payload: Payload::Group(f),
            ..
        }) = remote.next()
            && f.id == id
            && f.code == 3006
        {
            queries += 1;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let send = |bytes| remote.send(a, &me, None, false, bytes).unwrap();
    send(push.clone());
    send(group::roster(3007, &group));
    assert_eq!(roster(&mut events).await.state, State::Removed);
    send(push);
    send(msg);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), next_room(&mut events))
            .await
            .is_err()
    );
    local.stop().await.unwrap();
}
#[tokio::test]
#[ignore = "requires three loopback addresses with UDP 9011/9012"]
async fn directory_loopback_classic_member_invite() {
    tokio::time::timeout(Duration::from_secs(20), member_invite())
        .await
        .unwrap();
}
// A Classic member asks uTalk, the owner, to invite a third device (3012).
async fn member_invite() {
    use crate::nwt_codec::group;
    use crate::rooms::{Classic, Member, Room};
    let [a, b, c] = [1, 2, 3].map(|n| Ipv4Addr::new(127, 0, 0, n));
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    let [x, z] = [new_id(), new_id()];
    let y = "b".repeat(32);
    let id = format!("nwt:{}", new_id());
    let member = |id: &str| Member {
        id: id.into(),
        nick: id[..4].into(),
        joined: true,
    };
    let mut book = Book {
        me: x.clone(),
        ..Default::default()
    };
    book.seats.insert(
        id.clone(),
        Seat {
            me: x.clone(),
            state: State::Active,
            native: Some(Classic {
                confirmed: true,
                synced: true,
                ..Default::default()
            }),
            room: Room {
                id: id.clone(),
                version: 1,
                owner: x.clone(),
                name: "代邀".into(),
                announcement: String::new(),
                members: vec![member(&x), member(&y)],
            },
        },
    );
    let classic = Worker::start(Settings {
        bind: b,
        device: [b'b'; 32],
        instance: [b'f'; 16],
        port: 0,
        diagnostics: Default::default(),
        name: "经典成员".into(),
        department: String::new(),
    })
    .await
    .unwrap();
    let announce = UdpSocket::bind((b, wire::PORT)).await.unwrap();
    let (owner, mut tx) = cluster_node(
        Addr::new(a, PORT),
        vec![Addr::new(b, PORT), Addr::new(c, PORT)],
        book,
    )
    .await;
    let mut beacon = wire::encode(wire::Presence::Entry, subnet, &[b'b'; 32], &[b'f'; 16]);
    beacon[280..].fill(0);
    let mut interval = tokio::time::interval(Duration::from_secs(3));
    loop {
        tokio::select! {
            _ = interval.tick() => {
                classic.observe(a, &x, subnet);
                announce.send_to(&beacon, (a, wire::PORT)).await.unwrap();
            }
            _ = live(&mut tx) => break,
        }
    }
    let (invitee, mut rx) = node(Addr::new(c, PORT), Addr::new(a, PORT), z.clone()).await;
    owner.discover().await.unwrap();
    invitee.discover().await.unwrap();
    while !matches!(tx.recv().await.unwrap(), Event::Online { peer } if *peer.addr.ip() == c && peer.native_info.groups)
    {
    }
    live(&mut rx).await;
    // The owner and duplicates are ignored. No reply goes back to the member.
    classic
        .send(
            a,
            &x,
            None,
            false,
            group::other_invite(&id, &[member(&z), member(&x), member(&z)]),
        )
        .unwrap();
    classic
        .send(
            a,
            &x,
            None,
            false,
            group::other_invite(&id, &[member(&z), member(&x)]),
        )
        .unwrap();
    let mut seat = roster(&mut tx).await;
    while seat.room.member(&z).is_none() {
        seat = roster(&mut tx).await;
    }
    assert_eq!(seat.room.members.len(), 3);
    assert!(!seat.room.joined(&z));
    let invited = roster(&mut rx).await;
    assert_eq!(
        (invited.state, invited.room.owner.as_str()),
        (State::Invited, x.as_str())
    );
    invitee
        .edit_room(Edit::Join { id: id.clone() })
        .await
        .unwrap();
    while !seat.room.joined(&z) {
        seat = roster(&mut tx).await;
    }
    owner.stop().await.unwrap();
    invitee.stop().await.unwrap();
}
#[tokio::test]
#[ignore = "requires loopback UDP 9011/9012"]
async fn directory_loopback_restart_resync_and_exit() {
    tokio::time::timeout(Duration::from_secs(15), resync())
        .await
        .unwrap()
}
async fn resync() {
    use crate::rooms::{Classic, Member, Room};
    let a = Addr::new(Ipv4Addr::LOCALHOST, PORT);
    let b = Addr::new(Ipv4Addr::new(127, 0, 0, 2), PORT);
    let x = "a".repeat(32);
    let y = "b".repeat(32);
    let ids = [format!("nwt:{}", new_id()), format!("nwt:{}", new_id())];
    let snapshot = |me: &str| {
        let mut book = Book {
            me: me.into(),
            ..Default::default()
        };
        for id in &ids {
            let room = Room {
                id: id.clone(),
                owner: x.clone(),
                version: 3,
                name: "同名群".into(),
                members: vec![
                    Member {
                        id: x.clone(),
                        nick: "群主".into(),
                        joined: true,
                    },
                    Member {
                        id: y.clone(),
                        nick: "用户".into(),
                        joined: true,
                    },
                ],
                announcement: if me == x {
                    "更新".into()
                } else {
                    "旧公告".into()
                },
            };
            let n = Classic {
                confirmed: true,
                synced: true,
                info_version: if me == x { 5 } else { 3 },
                user_version: 2,
                ..Default::default()
            };
            book.seats.insert(
                id.clone(),
                Seat {
                    me: me.into(),
                    room,
                    native: Some(n),
                    state: State::Active,
                },
            );
        }
        book
    };
    let old = snapshot(&y);
    let (user, mut right) = restore(b, a, snapshot(&y)).await;
    assert!(
        user.post(post(&old.seats[&ids[0]], "未经同步"), None)
            .await
            .is_err()
    );
    let (owner, mut left) = restore(a, b, snapshot(&x)).await;
    owner.discover().await.unwrap();
    user.discover().await.unwrap();
    live(&mut right).await;
    live(&mut left).await;
    let mut seen = HashSet::new();
    while seen.len() < 2 {
        let s = roster(&mut right).await;
        if s.native.unwrap().synced {
            assert_eq!(s.room.announcement, "更新");
            seen.insert(s.room.id);
        }
    }
    user.edit_room(Edit::Leave { id: ids[0].clone() })
        .await
        .unwrap();
    assert_eq!(roster(&mut right).await.state, State::Left);
    let after = roster(&mut left).await;
    assert_eq!(after.room.id, ids[0]);
    assert!(!after.room.joined(&y));
    owner
        .edit_room(Edit::Leave { id: ids[1].clone() })
        .await
        .unwrap();
    let closed = roster(&mut right).await;
    assert_eq!(closed.room.id, ids[1]);
    assert_eq!(closed.state, State::Closed);
    owner.stop().await.unwrap();
    user.stop().await.unwrap();
}
#[tokio::test]
#[ignore = "requires loopback UDP 9011/9012"]
async fn native_folder_direct_accept_reject_and_cancel() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let a = Addr::new(Ipv4Addr::LOCALHOST, PORT);
        let b = Addr::new(Ipv4Addr::new(127, 0, 0, 2), PORT);
        let (owner, mut left) = node(a, b, new_id()).await;
        let (user, mut right) = node(b, a, new_id()).await;
        owner.discover().await.unwrap();
        user.discover().await.unwrap();
        live(&mut right).await;
        let peer = loop {
            if let Some(Event::Online { peer }) = left.recv().await
                && peer.native_info.folder_port.is_some()
            {
                break peer;
            }
        };
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("样本 & 说明");
        let out = tmp.path().join("out");
        std::fs::create_dir_all(root.join("one/空目录")).unwrap();
        std::fs::write(root.join("one/零字节"), []).unwrap();
        std::fs::write(root.join("one/数据.txt"), vec![17; 70000]).unwrap();
        let tree = Folder::inspect(root).await.unwrap();
        for result in [Stage::Rejected, Stage::Cancelled, Stage::Completed] {
            let queued = if result == Stage::Completed {
                let checked = crate::CheckedOffer::inspect(&tree.root).await.unwrap();
                let uid = checked.uid();
                checked.submit(&owner, &peer).await.unwrap();
                Some(uid)
            } else {
                owner.offer_folder_for(&peer, tree.clone()).await.unwrap();
                None
            };
            let sent = folder_event(&mut left, Stage::Waiting).await;
            if let Some(uid) = queued {
                assert_eq!(sent.uid, uid);
            }
            let r = folder_event(&mut right, Stage::Waiting).await;
            assert!(r.folder && r.file.size == 70000 && !out.exists());
            match result {
                Stage::Rejected => user.cancel(r.uid).await.unwrap(),
                Stage::Cancelled => owner.cancel(sent.uid).await.unwrap(),
                _ => user.accept(r.uid, out.clone()).await.unwrap(),
            }
            folder_event(&mut right, result).await;
            folder_event(&mut left, result).await;
        }
        let dst = out.join("样本 & 说明/one");
        assert!(dst.join("空目录").is_dir());
        assert!(dst.join("零字节").is_file());
        assert_eq!(
            std::fs::read(dst.join("数据.txt")).unwrap(),
            vec![17; 70000]
        );
        owner.stop().await.unwrap();
        user.stop().await.unwrap();
    })
    .await
    .unwrap();
}
async fn folder_event(rx: &mut Rx<Event>, expected: Stage) -> Transfer {
    while let Some(event) = rx.recv().await {
        if let Event::Transfer { item } = event {
            assert_ne!(item.stage, Stage::Failed, "{item:?}");
            if item.stage == expected {
                return item;
            }
        }
    }
    panic!("transfer channel closed")
}

#[tokio::test]
#[ignore = "requires isolated loopback UDP 9011/9012"]
async fn directory_loopback_durable_room_text() {
    use crate::rooms::{Classic, Member, Room, TextIdentity, TextRetry};
    tokio::time::timeout(Duration::from_secs(18),async {
        let [a,b]=[93,94].map(|v|Addr::new(Ipv4Addr::new(127,0,0,v),PORT));
        let x="a".repeat(32);
        let y="b".repeat(32);
        let id=format!("nwt:{}",new_id());
        let snapshot=|me:&str|{
            let c=Classic{
                confirmed:true, synced:true, info_version:2, user_version:2,
                ..Default::default()
            };
            let seat=Seat{
                native:Some(c),me:me.into(),state:State::Active,
                room:Room{id:id.clone(),owner:x.clone(),version:2,name:"离线验证".into(),
                    announcement:String::new(),members:[&x,&y].into_iter().map(|s|Member{
                        id:s.clone(),nick:s[..5].into(),joined:true,
                    }).collect()
                }
            };
            Book{me:me.into(),seats:HashMap::from([(id.clone(),seat)])}
        };
        let (owner,mut left)=restore(a,b,snapshot(&x)).await;
        let text=post(&snapshot(&x).seats[&id],"离线后仅发一次");
        owner.post_room_text(text.clone(),true).await.unwrap();
        let Update::Text(plan)=next_room(&mut left).await else {panic!()};
        assert!(plan.automatic);
        assert_eq!(plan.details.deliveries[0].status,"offline");
        let (user,mut right)=restore(b,a,snapshot(&y)).await;
        user.discover().await.unwrap();
        owner.discover().await.unwrap();
        live(&mut left).await;
        loop {
            if matches!(next_room(&mut right).await,Update::Roster(s) if s.native.as_ref().is_some_and(|c|c.synced)){break}
        }
        let retry=|addr|TextRetry{claim:new_id(),author:x.clone(),owner:x.clone(),member:y.clone(),
            identity:Some(TextIdentity{addr,fingerprint:None}),deadline:None};
        assert!(owner.retry_room_text(text.clone(),retry(a)).await.is_err());
        let attempt=retry(b);
        let claim=attempt.claim.clone();
        owner.retry_room_text(text.clone(),attempt).await.unwrap();
        assert!(matches!(next_room(&mut left).await, Update::TextResult(r) if r.claim==claim && r.route.is_none()));
        assert!(matches!(next_room(&mut right).await, Update::Message{details,text:body,..} if details.id==text.id && body==text.text));
        owner.stop().await.unwrap();
        user.stop().await.unwrap();
    }).await.unwrap();
}
