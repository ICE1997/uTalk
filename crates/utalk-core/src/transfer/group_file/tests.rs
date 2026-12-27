use super::{GroupFiles, Source};
use crate::nwt_streams::{self, IMAGE_BYTES};
use std::{cell::Cell, collections::HashSet, fs, path::Path, time::Instant};

fn fixture(path: &Path, size: usize) -> Vec<u8> {
    let mut data = (0..size).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    data[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    fs::write(path, &data).unwrap();
    data
}

#[tokio::test]
async fn one_image_snapshot_survives_overwrite_and_is_scoped_to_one_submission() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.png");
    let bytes = fixture(&path, 3 * 32768 + 7);
    IMAGE_BYTES
        .scope(Cell::new(0), async {
            let mut group = GroupFiles::new(true, true);
            let picture = group.prepare(path.clone(), true).await.unwrap();
            let duplicate = group.prepare(path.clone(), true).await.unwrap();
            let mut ids = HashSet::new();
            for _ in 0..30 {
                assert!(ids.insert(picture.for_member().uid));
            }
            assert_eq!(IMAGE_BYTES.with(Cell::get), bytes.len() as u64);
            assert_eq!(
                picture.image_digest().unwrap(),
                duplicate.image_digest().unwrap()
            );
            let timestamp = fs::metadata(&path).unwrap().modified().unwrap();
            let mut replacement = bytes.clone();
            replacement[8] ^= 1;
            fs::write(&path, &replacement).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(timestamp)
                .unwrap();
            let mut retry = GroupFiles::new(true, true);
            let later = retry.prepare(path, true).await.unwrap();
            assert_ne!(
                later.image_digest().unwrap(),
                picture.image_digest().unwrap()
            );
            let member = picture.for_member();
            member
                .file
                .verify(member.meta.size, Some(member.meta.modified))
                .await
                .unwrap();
            let mut sent = vec![0; bytes.len()];
            member.file.read_at(0, &mut sent).await.unwrap();
            assert_eq!(sent, bytes);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_file_reads_from_independent_resume_offsets_and_checks_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.bin");
    let bytes = fixture(&path, 128 * 1024);
    let mut group = GroupFiles::new(false, false);
    let source = group.prepare(path.clone(), false).await.unwrap();
    let a = source.for_member();
    let b = source.for_member();
    let left = tokio::spawn(async move {
        let mut buf = vec![0; 65536];
        for (index, chunk) in buf.chunks_mut(1024).enumerate() {
            a.file.read_at((index * 1024) as u64, chunk).await.unwrap();
            tokio::task::yield_now().await;
        }
        buf
    });
    let mut other = vec![0; 65536];
    for (index, chunk) in other.chunks_mut(1024).enumerate() {
        b.file
            .read_at((65536 + index * 1024) as u64, chunk)
            .await
            .unwrap();
        tokio::task::yield_now().await;
    }
    assert_eq!(other, bytes[65536..]);
    assert_eq!(left.await.unwrap(), bytes[..65536]);
    fs::write(path, b"new revision").unwrap();
    assert!(b.file.verify(b.meta.size, None).await.is_err());
}

#[tokio::test]
async fn invalid_source_never_prepares_an_invitation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken.png");
    fs::write(&path, b"not an image").unwrap();
    let mut group = GroupFiles::new(true, true);
    assert!(group.prepare(path.clone(), true).await.is_err());
    fixture(&path, 8096);
    assert!(group.prepare(path, true).await.is_ok());
}

// . .\scripts\env.ps1
// cargo test --release --locked -p utalk-core --lib group_image_preparation_benchmark -- --ignored --nocapture
#[tokio::test]
#[ignore = "isolated 5 MiB image fan-out, measures digest reads and elapsed time"]
async fn group_image_preparation_benchmark() {
    const SIZE: usize = 5 * 1024 * 1024;
    const MEMBERS: usize = 30;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.png");
    fixture(&path, SIZE);
    IMAGE_BYTES
        .scope(Cell::new(0), async {
            let mut legacy = Vec::with_capacity(MEMBERS);
            let start = Instant::now();
            for _ in 0..MEMBERS {
                let mut source = Source::open(path.clone(), true).await.unwrap();
                let digest = nwt_streams::image_digest(&mut source.file, source.meta.size)
                    .await
                    .unwrap();
                legacy.push((source, digest));
            }
            let old_time = start.elapsed();
            let old_bytes = IMAGE_BYTES.with(|v| v.replace(0));

            let start = Instant::now();
            let mut group = GroupFiles::new(true, false);
            let prepared = group.prepare(path, true).await.unwrap();
            let recipients: Vec<_> = (0..MEMBERS).map(|_| prepared.for_member()).collect();
            let new_time = start.elapsed();
            let new_bytes = IMAGE_BYTES.with(Cell::get);

            assert_eq!(recipients.len(), MEMBERS);
            let expected = prepared.image_digest().unwrap();
            assert!(legacy.iter().all(|(_, digest)| *digest == expected));
            assert_eq!(old_bytes, (SIZE * MEMBERS) as u64);
            assert_eq!(new_bytes, SIZE as u64);
            println!(
                "image_prepare members={MEMBERS} digest_bytes_before={old_bytes} \
                 digest_bytes_after={new_bytes} before_us={} after_us={}",
                old_time.as_micros(),
                new_time.as_micros()
            );
        })
        .await;
}
