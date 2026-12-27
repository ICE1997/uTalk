//! Integration boundary between a live socket and the SQLite journal.
#![cfg(feature = "history")]

use std::time::Duration;
use tokio::{sync::mpsc, time::timeout};
use utalk_core::{Config, Event, start};
use utalk_storage::{
    History,
    journal::{ECHO_KEY, Journal, Notice},
};

#[tokio::test]
async fn actual_udp_round_trip_persists_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.sqlite3"))
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (other_tx, mut other_rx) = mpsc::unbounded_channel();
    let b = start(Config::local("乙".into()), move |e| {
        let _ = other_tx.send(e);
    })
    .await
    .unwrap();
    let mut config = Config::local("甲".into());
    config.targets.push(b.addr());
    let a = start(config, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    let mut j = Journal::new(db.clone(), Some(b.addr()));
    timeout(Duration::from_secs(4), async {
        a.discover().await.unwrap();
        let entry = rx.recv().await.unwrap();
        assert!(matches!(
            j.push(entry).await.unwrap(),
            Some(Notice::Online { .. })
        ));
        a.send(b.addr(), "你好，SQLite 😀".into()).await.unwrap();
        while let Some(e) = other_rx.recv().await {
            if let Event::Incoming { addr, text, .. } = e {
                b.send(addr, text).await.unwrap();
                break;
            }
        }
        for _ in 0..3 {
            j.push(rx.recv().await.unwrap()).await.unwrap();
        }
    })
    .await
    .unwrap();
    a.stop().await.unwrap();
    b.stop().await.unwrap();
    j.finish().await.unwrap();
    let messages = db.page(ECHO_KEY, None, "").await.unwrap().messages;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].status.as_deref(), Some("delivered"));
    assert_eq!(messages[1].text, "你好，SQLite 😀");
    assert!(messages[1].status.is_none());
    db.close().await;
}
