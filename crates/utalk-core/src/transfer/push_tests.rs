//! 内网通 主动发送 (1010/1014 OP 2) without sockets: which waiting cards a
//! push marks, and when uTalk refuses to push.
use super::completion_tests::engine;
use crate::{Addr, Error, Event, Peer, Stage, Transfer, nwt_codec as codec};
use std::net::Ipv4Addr;
use tokio::sync::mpsc;

const DEVICE: &str = "cccccccccccccccccccccccccccccccc";

fn offer(task: u64, digest: Option<[u8; 16]>) -> codec::Offer {
    codec::Offer {
        task,
        fid: task + 1000,
        name: format!("文件-{task}.txt"),
        size: 10,
        digest,
    }
}

fn pushed(rx: &mut mpsc::UnboundedReceiver<Event>) -> Option<Transfer> {
    match rx.try_recv() {
        Ok(Event::Transfer { item }) => Some(item),
        Ok(_) => pushed(rx),
        Err(_) => None,
    }
}

#[test]
fn a_push_marks_only_a_waiting_direct_file_when_allowed() {
    let mut engine = engine();
    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.emit = Box::new(move |event| tx.send(event).unwrap());
    let addr = Addr::new(Ipv4Addr::LOCALHOST, 2425);
    let file = engine.native_item(addr, DEVICE.into(), 9, offer(41, None));
    let image = engine.native_item(addr, DEVICE.into(), 9, offer(42, Some([7; 16])));
    while pushed(&mut rx).is_some() {}

    // Off: 3.4.3055 would accept anyway, uTalk leaves the card waiting.
    engine.pool.limits.active_send = false;
    engine.native_pushed(addr, 41);
    assert!(pushed(&mut rx).is_none());
    assert!(!engine.pool.active[&file.uid].item.pushed);

    engine.pool.limits.active_send = true;
    // Another task, another sender address or an inline image: nothing.
    engine.native_pushed(addr, 40);
    engine.native_pushed(Addr::new(Ipv4Addr::new(127, 0, 0, 2), 2425), 41);
    engine.native_pushed(addr, 42);
    assert!(pushed(&mut rx).is_none());
    assert!(!engine.pool.active[&image.uid].item.pushed);

    engine.native_pushed(addr, 41);
    let item = pushed(&mut rx).unwrap();
    assert_eq!(item.uid, file.uid);
    assert!(item.pushed && !item.outgoing && item.stage == Stage::Waiting);
    // A repeated push does not emit again.
    engine.native_pushed(addr, 41);
    assert!(pushed(&mut rx).is_none());
}

#[test]
fn a_push_marks_only_a_waiting_card() {
    let mut engine = engine();
    let (tx, mut rx) = mpsc::unbounded_channel();
    engine.emit = Box::new(move |event| tx.send(event).unwrap());
    engine.pool.limits.active_send = true;
    let addr = Addr::new(Ipv4Addr::LOCALHOST, 2425);
    let card = engine.native_item(addr, DEVICE.into(), 9, offer(43, None));
    while pushed(&mut rx).is_some() {}
    let active = engine.pool.active.get_mut(&card.uid).unwrap();
    active.item.stage = Stage::Transferring;
    engine.mark_pushed(&card.uid);
    assert!(pushed(&mut rx).is_none());
    engine.pool.active.get_mut(&card.uid).unwrap().item.stage = Stage::Waiting;
    engine.mark_pushed(&card.uid);
    assert!(pushed(&mut rx).unwrap().pushed);
}

#[test]
fn push_needs_a_pending_outgoing_file_and_a_peer_that_allows_it() {
    let mut engine = engine();
    let addr = Addr::new(Ipv4Addr::LOCALHOST, 2425);
    assert!(matches!(
        engine.push_native("missing"),
        Err(Error::Inactive)
    ));
    let incoming = engine.native_item(addr, DEVICE.into(), 9, offer(44, None));
    assert!(matches!(
        engine.push_native(&incoming.uid),
        Err(Error::Inactive)
    ));

    let outgoing = engine.native_item(addr, DEVICE.into(), 9, offer(45, None));
    engine
        .pool
        .active
        .get_mut(&outgoing.uid)
        .unwrap()
        .item
        .outgoing = true;
    let mut peer = Peer::nwt_device(addr);
    peer.native_chat = true;
    engine
        .peers
        .observe(peer.clone(), tokio::time::Instant::now());
    assert!(matches!(
        engine.push_native(&outgoing.uid),
        Err(Error::Room("对方未允许主动发送"))
    ));

    // Inline images travel in 1004 and have no file task to push.
    let image = engine.native_item(addr, DEVICE.into(), 9, offer(46, Some([7; 16])));
    engine
        .pool
        .active
        .get_mut(&image.uid)
        .unwrap()
        .item
        .outgoing = true;
    peer.native_info.active_send = true;
    engine.peers.observe(peer, tokio::time::Instant::now());
    assert!(matches!(
        engine.push_native(&image.uid),
        Err(Error::Inactive)
    ));
    // Allowed, but there is no ENet worker to carry 1010 in this test.
    assert!(engine.push_native(&outgoing.uid).is_err());
    assert!(!engine.pool.active[&outgoing.uid].item.pushed);
    // A card reloaded without the flag asks again: answer without resending.
    engine
        .pool
        .active
        .get_mut(&outgoing.uid)
        .unwrap()
        .item
        .pushed = true;
    assert!(engine.push_native(&outgoing.uid).is_ok());
}
