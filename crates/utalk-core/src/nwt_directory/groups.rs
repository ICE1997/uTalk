use super::*;
use crate::rooms::{Book, Edit, Post, Seat, State, Update, new_id};
use tokio::sync::mpsc::UnboundedReceiver as Rx;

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
    let (tx, rx) = mpsc::unbounded_channel();
    let cfg = Config {
        bind: local,
        nwt: true,
        targets: vec![other],
        nick: format!("用户{}", local.ip()),
        department: "研发".into(),
    };
    let h = start_native_only(
        cfg,
        Book {
            me: id,
            ..Default::default()
        },
        Default::default(),
        move |e| {
            let _ = tx.send(e);
        },
    )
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
        let Update::Message { details, text, .. } = next_room(&mut right).await else {
            panic!()
        };
        assert_eq!(details.author.id, x);
        assert_eq!(text, "你好 & <原生群>");
    }
    user.post(post(&active, "回信"), None).await.unwrap();
    let _ = next_room(&mut right).await;
    assert!(
        matches!(next_room(&mut left).await,Update::Message{details,..} if details.author.id==y)
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.png");
    let image = include_bytes!("../../../../src-tauri/icons/icon.png");
    std::fs::write(&path, image).unwrap();
    assert!(
        owner
            .post(post(&joined, ""), Some((path.clone(), false)))
            .await
            .is_err()
    );
    owner
        .post(post(&joined, ""), Some((path, true)))
        .await
        .unwrap();
    assert!(matches!(
        next_room(&mut left).await,
        Update::Message { file: Some(_), .. }
    ));
    let Update::Message { file: Some(f), .. } = next_room(&mut right).await else {
        panic!()
    };
    assert!(f.file.image);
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
        .edit_room(save(updated.room.version, vec![]))
        .await
        .unwrap();
    let removed = roster(&mut left).await;
    assert_eq!(roster(&mut right).await.state, State::Removed);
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
