//! Two full uTalk clients and one Classic-style endpoint on isolated loopback.
use super::*;
use crate::secure::{self, Identity};

struct Node {
    handle: Handle,
    events: Rx<Event>,
    uid: String,
    fingerprint: Option<String>,
}

impl Node {
    async fn start(bind: Addr, targets: [Addr; 2], identity: Option<Identity>) -> Self {
        let (tx, events) = mpsc::unbounded_channel();
        let emit = move |event| {
            let _ = tx.send(event);
        };
        let uid = new_id();
        let book = Book {
            me: uid.clone(),
            ..Default::default()
        };
        let cfg = Config {
            bind,
            targets: targets.into(),
            nwt: true,
            nick: format!("成员{}", bind.ip().octets()[3]),
            department: "研发".into(),
        };
        let fingerprint = identity.as_ref().map(Identity::fingerprint);
        let handle = match identity {
            Some(key) => secure::start(cfg, book, key, Default::default(), emit).await,
            None => crate::start_classic_fixture(cfg, book, emit).await,
        }
        .unwrap();
        assert!(handle.nwt_profiles());
        Self {
            handle,
            events,
            uid,
            fingerprint,
        }
    }

    async fn discover_members(&mut self, others: [&Node; 2]) -> [Peer; 2] {
        let mut ready = [None, None];
        while ready.iter().any(Option::is_none) {
            let Event::Online { peer } = self.events.recv().await.unwrap() else {
                continue;
            };
            let index = others
                .iter()
                .position(|o| o.handle.addr() == peer.addr)
                .unwrap();
            let other = others[index];
            // Even a short-lived 9011 placeholder would create a duplicate contact.
            if self.fingerprint.is_some() && other.fingerprint.is_some() {
                assert!(!peer.discovery_only && !peer.native_chat);
                assert_eq!(peer.node.as_ref(), Some(&other.uid));
                assert_eq!(peer.fingerprint, other.fingerprint);
                assert!(peer.nwt_uid.is_none() && peer.native_file_port.is_none());
            }
            if let Some(uid) = peer.classic_group_uid() {
                assert_eq!(uid, other.uid);
                assert!(!peer.changed);
                ready[index] = Some(peer);
            }
        }
        ready.map(Option::unwrap)
    }

    async fn joined(&mut self, id: &str) -> Seat {
        loop {
            let s = roster(&mut self.events).await;
            assert_eq!(s.room.id, id);
            if s.state == State::Active
                && s.native.as_ref().is_some_and(|c| c.synced)
                && s.room.members.len() == 3
                && s.room.members.iter().all(|m| m.joined)
            {
                assert_eq!(s.me, self.uid);
                return s;
            }
        }
    }

    async fn say(&mut self, seat: &Seat, others: [&mut Node; 2]) {
        let mention = seat.room.member(&others[0].uid).unwrap();
        let mut message = post(seat, &format!("@{} 收到", mention.nick));
        message.mentions.push(mention.id.clone());
        self.handle
            .post_room_text(message.clone(), false)
            .await
            .unwrap();
        let Update::Text(plan) = next_room(&mut self.events).await else {
            panic!("missing outgoing room text")
        };
        assert_eq!(plan.details.deliveries.len(), 2);
        for other in others {
            let d = plan
                .details
                .deliveries
                .iter()
                .find(|d| d.member.id == other.uid)
                .unwrap();
            assert_eq!(d.status, "sent");
            let route = &plan.identities[&other.uid];
            assert_eq!(route.addr, other.handle.addr());
            if self.fingerprint.is_some() {
                assert_eq!(route.fingerprint, other.fingerprint);
            }
            let Update::Message {
                seat: received,
                text,
                details,
                file: None,
                ..
            } = next_room(&mut other.events).await
            else {
                panic!("missing received room text")
            };
            assert_eq!(received.room.id, seat.room.id);
            assert_eq!(details.author.id, self.uid);
            assert_eq!(details.id, message.id);
            assert_eq!(details.mentions, message.mentions);
            assert_eq!(text, message.text);
        }
    }

    async fn share(&mut self, seat: &Seat, receivers: [&mut Node; 2], image: bool) {
        let dir = tempfile::tempdir().unwrap();
        let (name, data): (&str, &[u8]) = if image {
            (
                "群图片.png",
                include_bytes!("../../../../../../src-tauri/icons/icon.png"),
            )
        } else {
            ("群文件.bin", b"mixed room payload")
        };
        let file = dir.path().join(name);
        std::fs::write(&file, data).unwrap();
        self.handle
            .post(post(seat, ""), Some((file, image)))
            .await
            .unwrap();
        let Update::Message {
            details,
            file: Some(_),
            ..
        } = next_room(&mut self.events).await
        else {
            panic!("missing outgoing group attachment")
        };
        assert_eq!(details.deliveries.len(), 2);
        assert!(
            details
                .deliveries
                .iter()
                .all(|d| d.status == "pending" && d.uid.is_some())
        );
        assert_ne!(details.deliveries[0].uid, details.deliveries[1].uid);
        for receiver in receivers {
            let Update::Message {
                details,
                file: Some(item),
                ..
            } = next_room(&mut receiver.events).await
            else {
                panic!("missing received group attachment")
            };
            assert_eq!(details.author.id, self.uid);
            assert_eq!(item.file.image, image);
            if !image {
                assert_eq!(item.group_share.as_ref().unwrap().member, self.uid);
            }
            let out = dir.path().join(&receiver.uid);
            receiver.handle.accept(item.uid.clone(), out).await.unwrap();
            loop {
                if let Event::Transfer { item: done } = receiver.events.recv().await.unwrap()
                    && done.uid == item.uid
                    && done.stage == Stage::Completed
                {
                    assert_eq!(std::fs::read(done.path.unwrap()).unwrap(), data);
                    break;
                }
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires three loopback addresses with UDP 9011/9012 and UDP/TCP 2425"]
async fn directory_loopback_mixed_clients() {
    tokio::time::timeout(Duration::from_secs(25), async {
        let [x, y, z] = [101, 102, 103].map(|i| Addr::new(Ipv4Addr::new(127, 0, 0, i), PORT));
        let mut a = Node::start(x, [y, z], Some(Identity::generate().unwrap())).await;
        let mut b = Node::start(y, [x, z], Some(Identity::generate().unwrap())).await;
        let mut c = Node::start(z, [x, y], None).await;
        for node in [&a, &b, &c] {
            node.handle.discover().await.unwrap();
        }
        let [peer_b, classic] = a.discover_members([&b, &c]).await;
        b.discover_members([&a, &c]).await;
        c.discover_members([&a, &b]).await;
        assert!(classic.native_chat && classic.fingerprint.is_none());
        assert!(peer_b.native_info.group_port.is_some());
        assert!(peer_b.native_info.group_folder_port.is_some());

        let id = format!("nwt:{}", new_id());
        a.handle
            .edit_room(Edit::Save {
                id: id.clone(),
                version: 0,
                name: "混合群".into(),
                announcement: String::new(),
                members: vec![b.uid.clone(), c.uid.clone()],
            })
            .await
            .unwrap();
        for guest in [&mut b, &mut c] {
            let invite = roster(&mut guest.events).await;
            assert_eq!(invite.state, State::Invited);
            assert_eq!(invite.room.owner, a.uid);
            guest
                .handle
                .edit_room(Edit::Join { id: id.clone() })
                .await
                .unwrap();
        }
        let owner = a.joined(&id).await;
        let second = b.joined(&id).await;
        let third = c.joined(&id).await;
        a.say(&owner, [&mut b, &mut c]).await;
        b.say(&second, [&mut c, &mut a]).await;
        c.say(&third, [&mut a, &mut b]).await;

        a.share(&owner, [&mut b, &mut c], true).await;
        b.share(&second, [&mut a, &mut c], false).await;

        // Group connectivity must not turn an encrypted contact into a Classic DM.
        assert!(
            a.handle
                .native_text(y, b.uid.clone(), "禁止降级".into(), None)
                .await
                .is_err()
        );
        assert!(
            a.handle
                .expecting(None)
                .send(y, "禁止降级".into())
                .await
                .is_err()
        );
        let receipt = a
            .handle
            .tracked_text_for(&peer_b, "加密单聊".into(), None)
            .await
            .unwrap();
        loop {
            match b.events.recv().await.unwrap() {
                Event::Incoming {
                    addr,
                    document,
                    text,
                    ..
                } => {
                    assert_eq!(addr, x);
                    assert!(document.is_none());
                    assert_eq!(text, "加密单聊");
                    break;
                }
                Event::Space(_) => panic!("direct message routed to group"),
                _ => {}
            }
        }
        receipt.await.unwrap();
        for n in [a, b, c] {
            n.handle.stop().await.unwrap();
        }
    })
    .await
    .expect("mixed group roundtrip timed out");
}
