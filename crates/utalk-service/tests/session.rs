//! Session lifetime: start order, drain on close and idempotent close.
#![cfg(feature = "history")]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::timeout;
use utalk_core::{
    Config, Event, Handle,
    rooms::{Book, new_id},
    secure::{self, Identity, Policy},
};
use utalk_service::{
    Events, Session, Sink,
    session::{Options, Transport},
};
use utalk_storage::{History, journal::Notice};

struct Quiet;
impl Events for Quiet {
    fn policy(&self) -> Policy {
        Policy::default()
    }
    fn notice(&self, _: Notice) {}
    fn changed(&self, _: &str) {}
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<String>>>);
impl Recorder {
    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn push(&self, call: String) {
        self.0.lock().unwrap().push(call);
    }
}
impl Sink for Recorder {
    fn started(&mut self, _: &Handle) {
        self.push("started".into());
    }
    fn observe(&mut self, notice: &Notice) {
        if let Notice::Online { key, .. } = notice {
            self.push(format!("online {key}"));
        }
    }
    async fn publish(&mut self, _: &Notice) {
        self.push("publish".into());
    }
    fn stopped(&mut self) {
        self.push("stopped".into());
    }
}

fn book() -> Book {
    Book {
        me: new_id(),
        ..Default::default()
    }
}

type Received = tokio::sync::mpsc::UnboundedReceiver<Event>;
async fn peer(name: &str) -> (Handle, Received) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let node = secure::start(
        Config::local(name.into()),
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
        move |e| {
            let _ = tx.send(e);
        },
    )
    .await
    .unwrap();
    (node, rx)
}

async fn session(db: &History, target: &Handle, sink: Recorder) -> Session {
    let mut config = Config::local("会话测试".into());
    config.targets.push(target.addr());
    let options = Options {
        config,
        transport: Transport::Secure(Identity::generate().unwrap()),
        book: book(),
        policy: Policy::default(),
        bot: String::new(),
        echo: None,
        publish_card: false,
        handoffs: Default::default(),
    };
    Session::start(options, db.clone(), Quiet, sink)
        .await
        .unwrap()
}

#[tokio::test]
async fn events_emitted_before_close_are_journaled_and_close_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.sqlite3"))
        .await
        .unwrap();
    let (other, mut events) = peer("对端").await;
    let sink = Recorder::default();
    let mut session = session(&db, &other, sink.clone()).await;
    let addr = session.node().addr();
    timeout(Duration::from_secs(8), async {
        while !matches!(events.recv().await, Some(Event::Online { peer }) if peer.addr == addr) {}
        other.send(addr, "关闭前的消息".into()).await.unwrap();
        // The receiver acknowledges after its engine emitted the message,
        // possibly before the writer has journaled it.
        while !matches!(events.recv().await, Some(Event::Delivered { .. })) {}
    })
    .await
    .unwrap();
    session.close().await.unwrap();
    session.close().await.unwrap();
    other.stop().await.unwrap();

    let calls = sink.calls();
    assert_eq!(calls.first().map(String::as_str), Some("started"));
    assert_eq!(calls.last().map(String::as_str), Some("stopped"));
    let key = calls
        .iter()
        .find_map(|c| c.strip_prefix("online "))
        .expect("the peer came online")
        .to_owned();
    let messages = db.page(&key, None, "").await.unwrap().messages;
    assert!(messages.iter().any(|m| m.text == "关闭前的消息"));
    assert_eq!(session.backlog().0, 0);
    db.close().await;
}

#[tokio::test]
async fn a_failed_start_stops_the_echo_engine() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.sqlite3"))
        .await
        .unwrap();
    let (echo, _events) = peer("回声").await;
    let (ready, origin) = tokio::sync::oneshot::channel();
    let options = Options {
        config: Config::local("会话测试".into()),
        // A native-only session needs a native configuration and refuses this one.
        transport: Transport::NativeOnly,
        book: book(),
        policy: Policy::default(),
        bot: String::new(),
        echo: Some(utalk_service::session::Echo {
            handle: echo.clone(),
            ready,
        }),
        publish_card: false,
        handoffs: Default::default(),
    };
    assert!(
        Session::start(options, db.clone(), Quiet, ())
            .await
            .is_err()
    );
    // The echo never learns an address, and it was stopped.
    assert!(origin.await.is_err());
    assert!(echo.discover().await.is_err());
    db.close().await;
}
