use super::*;
use crate::Folder;
use crate::{
    classic::folders as tree,
    resume::{Cache, Source},
    transfer::{Counter, secure_reverse::Pull},
};
use std::fs;
use std::time::UNIX_EPOCH;
use tokio::fs::File;
use utalk_protocol::FileMeta;

#[tokio::test]
async fn resume_secure_file_checks_the_remote_prefix() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = Addr::new(Ipv4Addr::LOCALHOST, listener.local_addr().unwrap().port());
    let peer = Identity::generate().unwrap();
    let local = Identity::generate().unwrap();
    let key = peer.fingerprint();
    let original: Vec<_> = (0..92001).map(|i| (i % 251) as u8).collect();
    let meta = FileMeta {
        id: 1,
        name: "abc".into(),
        size: original.len() as u64,
        modified: 42,
        image: false,
    };
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("abc");
    const FIRST: usize = 32768;
    for changed in [true, false] {
        let out = tempfile::tempdir().unwrap();
        let mut bytes = original.clone();
        if changed {
            bytes[0] ^= 1
        }
        fs::write(&path, bytes).unwrap();
        for attempt in 0..2 {
            let counter = Counter::default().with_source(Source::Secure(key.clone()));
            let server = async {
                let (socket, _) = listener.accept().await.unwrap();
                let (mut link, raw) = accept(socket, peer.clone()).await.unwrap();
                let offset = u64::from_be_bytes(raw.try_into().unwrap());
                if attempt == 0 {
                    assert_eq!(offset, 0);
                    let Link::Secure(ch) = &mut link else {
                        panic!()
                    };
                    ch.send(&original[..FIRST]).await.unwrap();
                    return;
                }
                assert_eq!(offset, FIRST as u64);
                let sent = streams::upload(
                    File::open(&path).await.unwrap(),
                    link,
                    offset,
                    meta.size,
                    Counter::default(),
                )
                .await;
                if !changed {
                    sent.unwrap()
                }
            };
            let recv = streams::download(
                *addr.ip(),
                addr,
                |n| Ok(n.to_be_bytes().to_vec()),
                out.path(),
                &meta,
                counter.clone(),
                Some(Pull {
                    identity: local.clone(),
                    key: key.clone(),
                    fallback: None,
                }),
            );
            let ((), result) = tokio::join!(server, recv);
            if attempt == 0 {
                assert!(result.is_err());
                assert_eq!(counter.retained(), FIRST as u64);
                assert!(!out.path().join("abc").exists());
            } else if changed {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
                assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
            } else {
                assert_eq!(counter.resumed(), FIRST as u64);
                assert_eq!(counter.done(), meta.size);
                assert_eq!(fs::read(result.unwrap()).unwrap(), original);
                assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
            }
        }
    }
}

#[tokio::test]
async fn resume_folder_skips_verified_entries_and_seeks_the_partial_file() {
    for secure in [true, false] {
        let input = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let data: Vec<_> = (0..77003).map(|i| (i % 251) as u8).collect();
        fs::write(input.path().join("first"), &data[..9000]).unwrap();
        fs::write(input.path().join("second"), &data).unwrap();
        let folder = Folder::inspect(input.path().to_owned()).await.unwrap();
        let total = folder.size();
        let count = || {
            Counter::default().with_source(if secure {
                Source::Secure("peer".into())
            } else {
                Source::Classic("peer".into())
            })
        };
        let mut cache = Cache::new(out.path(), count()).await;
        let staged = tempfile::tempdir_in(out.path()).unwrap();
        for e in folder.entries.iter() {
            let path = staged.path().join(&e.path);
            let mut file = File::create_new(&path).await.unwrap();
            let id = cache
                .prepare(
                    &path,
                    &mut file,
                    &e.path,
                    e.size,
                    e.modified.duration_since(UNIX_EPOCH).unwrap().as_secs(),
                )
                .await
                .unwrap();
            cache
                .part(id)
                .write(&mut file, &data[..e.size.min(23119) as usize])
                .await
                .unwrap();
            file.flush().await.unwrap();
        }
        assert!(
            cache
                .finish::<()>(Err(io::ErrorKind::UnexpectedEof.into()))
                .await
                .is_err()
        );
        drop(staged);
        let server = Identity::generate().unwrap();
        let key = server.fingerprint();
        let client = Identity::generate().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let sent = Counter::default();
        let received = count();
        let upload = async {
            let socket = listener.accept().await.unwrap().0;
            let link = if secure {
                accept(socket, server).await.unwrap().0
            } else {
                Link::Legacy(socket)
            };
            tree::upload(link, "new-task".into(), folder, sent.clone())
                .await
                .unwrap();
        };
        let download = async {
            let socket = TcpStream::connect(addr).await.unwrap();
            let link = if secure {
                Link::Secure(
                    Channel::request(socket, &client, &key, b"folder")
                        .await
                        .unwrap(),
                )
            } else {
                Link::Legacy(socket)
            };
            let tree::Download(staging, link) =
                tree::download(link, None, "new-task", out.path(), total, received.clone())
                    .await
                    .unwrap();
            tree::finish(link).await.unwrap();
            assert_eq!(
                fs::read(staging.path().join("first")).unwrap(),
                &data[..9000]
            );
            assert_eq!(fs::read(staging.path().join("second")).unwrap(), data);
        };
        timeout(WAIT, async {
            tokio::join!(upload, download);
        })
        .await
        .unwrap();
        for c in [sent, received] {
            assert_eq!(c.done(), total);
            assert_eq!(c.resumed(), 9000 + 23119 - if secure { 0 } else { 8192 });
        }
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    }
}

// macOS reports a peer that stopped answering ARP as EHOSTDOWN (raw 64,
// kind Uncategorized). The checkpoint must survive it like a reset.
#[tokio::test]
async fn host_down_keeps_the_checkpoint() {
    #[cfg(target_os = "macos")]
    let lost = || io::Error::from_raw_os_error(64);
    #[cfg(not(target_os = "macos"))]
    let lost = || io::Error::from(io::ErrorKind::NetworkDown);
    // A full disk fails the download, not the data saved so far.
    for (error, kept) in [
        (lost(), true),
        (io::ErrorKind::StorageFull.into(), true),
        (io::ErrorKind::InvalidData.into(), false),
    ] {
        let out = tempfile::tempdir().unwrap();
        let count = Counter::default().with_source(Source::Secure("peer".into()));
        let mut cache = Cache::new(out.path(), count).await;
        let path = out.path().join("partial");
        let mut file = File::create_new(&path).await.unwrap();
        let id = cache
            .prepare(&path, &mut file, "", 4096, 1_700_000_000)
            .await
            .unwrap();
        cache.part(id).write(&mut file, &[7; 1000]).await.unwrap();
        file.flush().await.unwrap();
        assert!(cache.finish::<()>(Err(error)).await.is_err());
        let checkpoints = fs::read_dir(out.path())
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                crate::resume::checkpoint_name(name.to_str().unwrap()).is_some()
            })
            .count();
        assert_eq!(checkpoints, usize::from(kept));
    }
}

#[tokio::test]
async fn stale_and_corrupt_checkpoints_are_removed() {
    use sha2::{Digest, Sha256};
    let out = tempfile::tempdir().unwrap();
    let name =
        |id: &str, digest: char| format!(".utalk-{id}-{}.part", digest.to_string().repeat(64));
    let stale = out.path().join(name(&"a".repeat(32), 'b'));
    let fresh = out.path().join(name(&"c".repeat(32), 'd'));
    for path in [&stale, &fresh] {
        fs::write(path, [1; 64]).unwrap();
    }
    let week = std::time::Duration::from_secs(8 * 24 * 3600);
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - week)
        .unwrap();
    // Named for the download below, but its contents do not match the name.
    let key = ["secure", "peer", "", "4096", "1700000000"].join("\0");
    let id = hex::encode(&Sha256::digest(key.as_bytes())[..16]);
    let corrupt = out.path().join(name(&id, 'e'));
    fs::write(&corrupt, [2; 100]).unwrap();

    let count = Counter::default().with_source(Source::Secure("peer".into()));
    let mut cache = Cache::new(out.path(), count).await;
    assert!(!stale.exists() && fresh.exists() && corrupt.exists());
    let path = out.path().join("partial");
    let mut file = File::create_new(&path).await.unwrap();
    cache
        .prepare(&path, &mut file, "", 4096, 1_700_000_000)
        .await
        .unwrap();
    assert!(!corrupt.exists());
    assert_eq!(file.metadata().await.unwrap().len(), 0);
}
