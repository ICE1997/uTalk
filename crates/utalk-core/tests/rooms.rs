use std::time::Duration;
use tokio::{
    sync::mpsc::{self, UnboundedReceiver},
    time::timeout,
};
use utalk_core::{rooms::*, *};
use utalk_protocol::{Body, Codec, IpMsg, Presence};

struct ClientNode {
    id: String,
    h: Handle,
    rx: UnboundedReceiver<Event>,
}
impl ClientNode {
    async fn new(name: &str) -> Self {
        let id = new_id();
        let (tx, rx) = mpsc::unbounded_channel();
        let book = Book {
            me: id.clone(),
            ..Default::default()
        };
        let h = rooms::start(Config::local(name.into()), book, move |e| {
            let _ = tx.send(e);
        })
        .await
        .unwrap();
        Self { id, h, rx }
    }
    async fn wait(&mut self, mut accept: impl FnMut(&Event) -> bool) -> Event {
        timeout(Duration::from_secs(4), async {
            loop {
                let e = self.rx.recv().await.unwrap();
                if accept(&e) {
                    return e;
                }
            }
        })
        .await
        .expect("room event timed out")
    }
    async fn version(&mut self, v: u32, state: State) {
        self.wait(|e|matches!(e,Event::Space(u) if matches!(&**u, Update::Roster(s) if s.room.version==v && s.state==state))).await;
    }
    async fn message(&mut self) -> Update {
        let Event::Space(u) = self
            .wait(|e| matches!(e,Event::Space(u) if matches!(&**u,Update::Message{..})))
            .await
        else {
            panic!()
        };
        *u
    }
}
fn edit(id: &str, version: u32, members: Vec<String>) -> Edit {
    Edit::Save {
        id: id.into(),
        version,
        name: "研发群".into(),
        members,
        announcement: "周五例会".into(),
    }
}
fn post(room: &str, version: u32) -> Post {
    Post {
        room: room.into(),
        version,
        id: new_id(),
        text: "中文🙂".into(),
        mentions: vec![],
        reply: None,
    }
}

async fn invited_nodes() -> (ClientNode, ClientNode, ClientNode, String) {
    let (mut a, mut b, mut c) = (
        ClientNode::new("甲").await,
        ClientNode::new("乙").await,
        ClientNode::new("丙").await,
    );
    a.h.set_targets(vec![b.h.addr(), c.h.addr()]).await.unwrap();
    b.h.set_targets(vec![c.h.addr()]).await.unwrap();
    for node in [&mut a, &mut b, &mut c] {
        for _ in 0..2 {
            node.wait(|e| matches!(e,Event::Online{peer} if peer.node.is_some()))
                .await;
        }
    }
    let id = new_id();
    assert!(
        a.h.edit_room(edit(&id, 0, vec![b.id.clone(); 32]))
            .await
            .is_err()
    );
    a.h.edit_room(edit(&id, 0, vec![b.id.clone(), c.id.clone()]))
        .await
        .unwrap();
    b.version(1, State::Invited).await;
    c.version(1, State::Invited).await;
    (a, b, c, id)
}

#[tokio::test]
async fn durable_room_text_uses_one_route_keeps_the_original_id_and_checks_identity() {
    let (mut a, mut b, mut c, id) = invited_nodes().await;
    b.h.edit_room(Edit::Join { id: id.clone() }).await.unwrap();
    b.version(2, State::Active).await;
    c.h.edit_room(Edit::Join { id: id.clone() }).await.unwrap();
    for n in [&mut a, &mut b, &mut c] {
        n.version(3, State::Active).await;
    }
    let mut text = post(&id, 3);
    text.mentions.push(b.id.clone());
    let retry = |addr| TextRetry {
        claim: new_id(),
        author: a.id.clone(),
        owner: a.id.clone(),
        member: b.id.clone(),
        identity: Some(TextIdentity {
            addr,
            fingerprint: None,
        }),
        deadline: None,
    };
    assert!(
        a.h.retry_room_text(text.clone(), retry(c.h.addr()))
            .await
            .is_err()
    );
    let mut expired = retry(b.h.addr());
    expired.deadline = Some(1);
    assert!(a.h.retry_room_text(text.clone(), expired).await.is_err());
    let attempt = retry(b.h.addr());
    let claim = attempt.claim.clone();
    a.h.retry_room_text(text.clone(), attempt).await.unwrap();
    let Event::Space(update) = a
        .wait(|e| matches!(e,Event::Space(u) if matches!(&**u,Update::TextResult(_))))
        .await
    else {
        panic!()
    };
    let Update::TextResult(result) = *update else {
        panic!()
    };
    assert_eq!(result.claim, claim);
    let (addr, packet) = result.route.unwrap();
    assert_eq!(addr, b.h.addr());
    assert!(
        matches!(b.message().await,Update::Message{details,..} if details.id==text.id && details.mentions==text.mentions)
    );
    a.wait(|e| matches!(e,Event::Delivered{addr:a,id} if *a==addr && *id==packet))
        .await;
    assert!(
        timeout(Duration::from_millis(150), c.message())
            .await
            .is_err()
    );
    for n in [a, b, c] {
        n.h.stop().await.unwrap();
    }
}

#[tokio::test]
async fn selected_posts_validate_the_entire_roster_before_sending_and_keep_delivery_routes() {
    let (mut a, mut b, mut c, id) = invited_nodes().await;
    b.h.edit_room(Edit::Join { id: id.clone() }).await.unwrap();
    b.version(2, State::Active).await;
    // Only B has joined. A mixed list cannot partially dispatch to B.
    assert!(
        a.h.post_selected(post(&id, 2), None, vec![b.id.clone(), c.id.clone()])
            .await
            .is_err()
    );
    c.h.edit_room(Edit::Join { id: id.clone() }).await.unwrap();
    for node in [&mut a, &mut b, &mut c] {
        node.version(3, State::Active).await;
    }
    for (version, recipients) in [
        (2, vec![b.id.clone()]),
        (4, vec![b.id.clone()]),
        (3, vec![]),
        (3, vec![b.id.clone(), b.id.clone()]),
        (3, vec![b.id.clone(), a.id.clone()]),
        (3, vec![b.id.clone(), new_id()]),
    ] {
        assert!(
            a.h.post_selected(post(&id, version), None, recipients)
                .await
                .is_err()
        );
    }
    let mut retry = post(&id, 3);
    retry.mentions.push(b.id.clone());
    a.h.post_selected(retry.clone(), None, vec![b.id.clone()])
        .await
        .unwrap();
    let Update::Message {
        details,
        packet,
        seat,
        ..
    } = a.message().await
    else {
        panic!()
    };
    assert_eq!(seat.room.members.len(), 3);
    assert_eq!(details.id, retry.id);
    assert_eq!(details.deliveries.len(), 1);
    assert_eq!(details.deliveries[0].member.id, b.id);
    assert_eq!(details.deliveries[0].route, Some((b.h.addr(), packet)));
    assert!(
        matches!(b.message().await, Update::Message {details,..} if details.id == retry.id && details.mentions == retry.mentions)
    );
    a.wait(|e| matches!(e, Event::Delivered {addr,id} if *addr == b.h.addr() && *id == packet))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("附件.txt");
    std::fs::write(&path, "重试").unwrap();
    let attachment = post(&id, 3);
    a.h.post_selected(attachment.clone(), Some((path, false)), vec![c.id.clone()])
        .await
        .unwrap();
    let Update::Message {
        details,
        file: Some(file),
        ..
    } = a.message().await
    else {
        panic!()
    };
    assert_eq!(details.id, attachment.id);
    assert_eq!(details.deliveries.len(), 1);
    assert_eq!(details.deliveries[0].member.id, c.id);
    assert_eq!(details.deliveries[0].uid.as_ref(), Some(&file.uid));
    assert!(
        matches!(c.message().await, Update::Message {details, file: Some(_), ..} if details.id == attachment.id)
    );
    // The next ordinary post reaches both members and neither has an extra message.
    let full = post(&id, 3);
    a.h.post(full.clone(), None).await.unwrap();
    for node in [&mut b, &mut c] {
        assert!(
            matches!(node.message().await, Update::Message {details,..} if details.id == full.id)
        );
    }
    for h in [a.h, b.h, c.h] {
        h.stop().await.unwrap();
    }
}

#[tokio::test]
async fn three_nodes_membership_receipts_files_and_stale_rosters() {
    let (mut a, mut b, mut c, id) = invited_nodes().await;
    assert!(b.h.post(post(&id, 1), None).await.is_err());
    b.h.edit_room(Edit::Join { id: id.clone() }).await.unwrap();
    b.version(2, State::Active).await;
    c.h.edit_room(Edit::Join { id: id.clone() }).await.unwrap();
    for node in [&mut a, &mut b, &mut c] {
        node.version(3, State::Active).await;
    }
    assert!(c.h.edit_room(edit(&id, 3, vec![])).await.is_err());
    assert!(c.h.post(post(&new_id(), 3), None).await.is_err());
    let mut text = post(&id, 3);
    text.mentions.push(c.id.clone());
    b.h.post(text.clone(), None).await.unwrap();
    let Update::Message { details, .. } = b.message().await else {
        panic!()
    };
    assert_eq!(details.deliveries.len(), 2);
    for receiver in [&mut a, &mut c] {
        let Update::Message {
            details,
            text: body,
            ..
        } = receiver.message().await
        else {
            panic!()
        };
        assert_eq!(details.id, text.id);
        assert_eq!(details.author.id, b.id);
        assert_eq!(details.mentions, text.mentions);
        assert_eq!(body, text.text);
    }
    for _ in 0..2 {
        b.wait(|e|matches!(e,Event::Delivered{addr,id} if details.deliveries.iter().any(|d|d.route==Some((*addr,*id))))).await;
    }
    b.h.recall(
        Some(id.clone()),
        text.id.clone(),
        vec![a.id.clone(), c.id.clone()],
    )
    .await
    .unwrap();
    c.wait(|e|matches!(e,Event::Space(u) if matches!(&**u,Update::Recall{target,author,..} if target==&text.id&&author==&b.id))).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("中文 文件.bin");
    std::fs::write(&path, b"room payload").unwrap();
    a.h.post(post(&id, 3), Some((path, false))).await.unwrap();
    let Update::Message { file: Some(f), .. } = c.message().await else {
        panic!()
    };
    let dest = dir.path().join("recv");
    c.h.accept(f.uid.clone(), dest.clone()).await.unwrap();
    c.wait(
        |e| matches!(e,Event::Transfer{item} if item.uid==f.uid && item.stage==Stage::Completed),
    )
    .await;
    assert_eq!(
        std::fs::read(dest.join("中文 文件.bin")).unwrap(),
        b"room payload"
    );
    // Fill the invitation window; queued and already advertised group uploads
    // must all stop when a member is removed.
    for _ in 0..4 {
        a.h.post(post(&id, 3), Some((dest.join("中文 文件.bin"), true)))
            .await
            .unwrap();
    }
    a.h.edit_room(edit(&id, 3, vec![b.id.clone()]))
        .await
        .unwrap();
    for _ in 0..4 {
        a.wait(|e|matches!(e,Event::Transfer{item} if item.addr==c.h.addr() && item.stage==Stage::Cancelled)).await;
    }
    c.version(4, State::Removed).await;
    b.version(4, State::Active).await;
    assert!(c.h.post(post(&id, 4), None).await.is_err());
    assert!(b.h.post(post(&id, 3), None).await.is_err());
    b.h.post(post(&id, 4), None).await.unwrap();
    let Update::Message { details, .. } = b.message().await else {
        panic!()
    };
    assert_eq!(details.deliveries.len(), 1);
    b.h.edit_room(Edit::Leave { id: id.clone() }).await.unwrap();
    a.version(5, State::Active).await;
    for h in [a.h, b.h, c.h] {
        h.stop().await.unwrap();
    }
}

#[tokio::test]
async fn cannot_invite_legacy_client_and_duplicate_controls_are_idempotent() {
    let mut a = ClientNode::new("甲").await;
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let id = new_id();
    let online = Body::Online {
        kind: Presence::Answer,
        nick: "乙".into(),
        group: "".into(),
    };
    let codec = IpMsg::new("b", "pc").unwrap();
    udp.send_to(&codec.encode(1, &online, Charset::Gbk).unwrap(), a.h.addr())
        .await
        .unwrap();
    a.wait(|e| matches!(e,Event::Online{peer} if peer.node.is_none()))
        .await;
    assert!(
        a.h.edit_room(edit(&new_id(), 0, vec![id.clone()]))
            .await
            .is_err()
    );
    let codec = codec.with_node(Some(id.clone())).unwrap();
    udp.send_to(&codec.encode(2, &online, Charset::Gbk).unwrap(), a.h.addr())
        .await
        .unwrap();
    a.wait(|e| matches!(e,Event::Online{peer} if peer.node.is_some()))
        .await;
    let room = new_id();
    let data=serde_json::json!({"from":id,"to":a.id,"body":{"Roster":{"id":room,"owner":id,"name":"组","announcement":"","version":1,"members":[{"id":id,"nick":"乙","joined":true},{"id":a.id,"nick":"甲","joined":false}]}}}).to_string();
    let wire = codec
        .encode(3, &Body::Space { data, file: None }, Charset::Utf8)
        .unwrap();
    for _ in 0..2 {
        udp.send_to(&wire, a.h.addr()).await.unwrap();
        let mut buf = [0; 1024];
        let n = timeout(Duration::from_secs(1), udp.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(codec.decode(&buf[..n]).unwrap().body, Body::Ack(3));
    }
    a.version(1, State::Invited).await;
    assert!(a.rx.try_recv().is_err());
    a.h.stop().await.unwrap();
}
