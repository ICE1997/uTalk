//! Local echo uses real sockets and a separate identity, with no LAN broadcast.
use crate::rooms;
use std::net::SocketAddrV4;
use tokio::sync::mpsc;
use utalk_core::{
    Config, Event, Handle, Stage,
    rooms::{self as room_core, Book, Edit, State as Membership, Update},
    secure::{self, Identity, Policy},
};

pub(super) async fn loopback(
    book: &Book,
    identity: Identity,
) -> Result<(Handle, tokio::sync::oneshot::Sender<SocketAddrV4>), utalk_core::Error> {
    let tmp = tempfile::tempdir()?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (origin, ready) = tokio::sync::oneshot::channel();
    let mut robot = Book {
        me: rooms::BOT.into(),
        ..Default::default()
    };
    for (id, seat) in &book.seats {
        if seat.state == Membership::Active && seat.room.joined(rooms::BOT) {
            let mut s = seat.clone();
            s.me = rooms::BOT.into();
            robot.seats.insert(id.clone(), s);
        }
    }
    let bot = secure::start(
        Config::local("回声助手".into()),
        robot,
        identity,
        Policy::default(),
        move |event| {
            let _ = tx.send(event);
        },
    )
    .await?;
    let handle = bot.clone();
    tokio::spawn(async move {
        let Ok(allowed) = ready.await else { return };
        let mut peer = None;
        let mut group_files = std::collections::HashMap::new();
        while let Some(event) = rx.recv().await {
            match event {
                Event::Online { peer: p } if p.addr == allowed => peer = Some(p),
                Event::Space(update) => match *update {
                    Update::Roster(s) if s.state == Membership::Invited => {
                        let _ = handle.edit_room(Edit::Join { id: s.room.id }).await;
                    }
                    Update::Message {
                        seat,
                        text,
                        details,
                        file,
                        ..
                    } if details.author.id != rooms::BOT => {
                        if let Some(f) = file {
                            group_files.insert(f.uid.clone(), (seat.room.id, seat.room.version));
                            let _ = handle.accept(f.uid.clone(), tmp.path().join(&f.uid)).await;
                        } else {
                            let post = room_core::Post {
                                room: seat.room.id,
                                version: seat.room.version,
                                id: room_core::new_id(),
                                text,
                                reply: details.reply,
                                mentions: vec![],
                            };
                            let _ = handle.post(post, None).await;
                        }
                    }
                    _ => {}
                },
                Event::Reply {
                    addr,
                    text,
                    quote,
                    outgoing: false,
                    ..
                } if addr == allowed => {
                    if let Some(p) = &peer {
                        let _ = handle
                            .reply(addr, p.user.clone(), p.host.clone(), text, quote)
                            .await;
                    }
                }
                Event::Incoming { addr, text, .. } if addr == allowed => {
                    let _ = handle.send(addr, text).await;
                }
                Event::Transfer { item } if item.addr == allowed && !item.outgoing => {
                    match item.stage {
                        Stage::Waiting => {
                            let dir = tmp.path().join(&item.uid);
                            let _ = handle.accept(item.uid, dir).await;
                        }
                        Stage::Completed => {
                            if let Some((room, version)) = group_files.remove(&item.uid) {
                                if let Some(path) = item.path {
                                    let post = room_core::Post {
                                        room,
                                        version,
                                        id: room_core::new_id(),
                                        text: String::new(),
                                        reply: None,
                                        mentions: vec![],
                                    };
                                    let _ = handle.post(post, Some((path, item.file.image))).await;
                                }
                            } else if item.folder {
                                if let (Some(p), Some(path)) = (&peer, item.path)
                                    && let Ok(tree) = utalk_core::Folder::inspect(path).await
                                {
                                    let _ = handle.offer_folder_for(p, tree).await;
                                }
                            } else if let (Some(p), Some(path)) = (&peer, item.path) {
                                let _ = handle
                                    .offer(
                                        allowed,
                                        p.user.clone(),
                                        p.host.clone(),
                                        path,
                                        item.file.image,
                                    )
                                    .await;
                            }
                        }
                        _ => {}
                    }
                }
                Event::Transfer { item }
                    if item.outgoing
                        && !matches!(
                            item.stage,
                            Stage::Queued | Stage::Waiting | Stage::Transferring
                        ) =>
                {
                    if let Some(path) = item.path {
                        let _ = tokio::fs::remove_file(path).await;
                    }
                }
                _ => {}
            }
        }
    });
    Ok((bot, origin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Duration, timeout};

    #[tokio::test]
    async fn echo_round_trip_uses_real_files_and_waits_for_confirmation() {
        timeout(Duration::from_secs(10), async {
            let (bot, origin) = loopback(&Book::default(), Identity::generate().unwrap())
                .await
                .unwrap();
            let mut cfg = Config::local("测试".into());
            cfg.targets.push(bot.addr());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let node = secure::start(
                cfg,
                Book {
                    me: room_core::new_id(),
                    ..Default::default()
                },
                Identity::generate().unwrap(),
                Policy::default(),
                move |e| {
                    let _ = tx.send(e);
                },
            )
            .await
            .unwrap();
            origin.send(node.addr()).unwrap();
            node.discover().await.unwrap();
            let Event::Online { peer } = rx.recv().await.unwrap() else {
                panic!()
            };
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("图片.png");
            let bytes = include_bytes!("../icons/icon.png");
            std::fs::write(&source, bytes).unwrap();
            node.offer(
                bot.addr(),
                peer.user.clone(),
                peer.host.clone(),
                source,
                true,
            )
            .await
            .unwrap();
            let dest = dir.path().join("download");
            let mut accepted = false;
            loop {
                let Event::Transfer { item } = rx.recv().await.unwrap() else {
                    continue;
                };
                if item.outgoing {
                    continue;
                }
                assert!(item.file.image);
                match item.stage {
                    Stage::Waiting => {
                        assert!(!dest.exists());
                        node.accept(item.uid, dest.clone()).await.unwrap();
                        accepted = true;
                    }
                    Stage::Completed => {
                        assert!(accepted);
                        assert_eq!(std::fs::read(item.path.unwrap()).unwrap(), bytes);
                        break;
                    }
                    Stage::Queued | Stage::Transferring => {}
                    other => panic!("{other:?}"),
                }
            }
            let tree = dir.path().join("项目");
            std::fs::create_dir_all(tree.join("空目录")).unwrap();
            std::fs::write(tree.join("sample.png"), bytes).unwrap();
            node.offer_folder_for(&peer, utalk_core::Folder::inspect(tree).await.unwrap())
                .await
                .unwrap();
            let inbox = dir.path().join("inbox");
            loop {
                let Event::Transfer { item } = rx.recv().await.unwrap() else {
                    continue;
                };
                if !item.folder || item.outgoing {
                    continue;
                }
                match item.stage {
                    Stage::Waiting => {
                        assert!(!inbox.exists());
                        node.accept(item.uid, inbox.clone()).await.unwrap();
                    }
                    Stage::Completed => {
                        let saved = item.path.unwrap();
                        assert!(saved.join("空目录").is_dir());
                        assert_eq!(std::fs::read(saved.join("sample.png")).unwrap(), bytes);
                        break;
                    }
                    Stage::Queued | Stage::Transferring => {}
                    other => panic!("{other:?}"),
                }
            }
            node.stop().await.unwrap();
            bot.stop().await.unwrap();
        })
        .await
        .unwrap()
    }
}
