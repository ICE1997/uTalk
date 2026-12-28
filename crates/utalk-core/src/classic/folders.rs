//! Classic family 2. The same bounded record codec runs inside an authenticated
//! channel between uTalk peers. The latter never opens a plaintext listener.
use crate::{
    folders::{self, Folder, Names, invalid},
    ipmsg::streams::Counter,
    resume,
    secure::Link,
};
use std::{
    io,
    path::Path,
    time::{Duration, UNIX_EPOCH},
};
use tempfile::TempDir;
use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};
pub(crate) use utalk_protocol::nwt::stream::folder::Hello;
use utalk_protocol::nwt::stream::folder::{
    self as wire, ACK, DATA, END, ENTRY, HELLO, Kind, LIST, MAX_FRAME, Op, REPLY,
};

const IDLE: Duration = Duration::from_secs(30);
const BLOCK: usize = 32768;

fn checked<T>(r: utalk_protocol::nwt::stream::Result<T>) -> io::Result<T> {
    r.map_err(|_| invalid())
}
async fn send(link: &mut Link, b: &[u8]) -> io::Result<()> {
    timeout(IDLE, async {
        match link {
            Link::Legacy(t) => t.write_all(b).await,
            Link::Secure(t) => t.send(b).await,
        }
    })
    .await?
}
async fn read(link: &mut Link, kind: Kind, min: usize, max: usize) -> io::Result<Vec<u8>> {
    timeout(IDLE, async {
        let b = match link {
            Link::Legacy(t) => {
                let len = t.read_u32().await? as usize;
                if !(min..=max).contains(&len) {
                    return Err(invalid());
                }
                let mut b = vec![0; len];
                b[..4].copy_from_slice(&(len as u32).to_be_bytes());
                t.read_exact(&mut b[4..]).await?;
                b
            }
            Link::Secure(t) => t.read(max).await?,
        };
        checked(wire::check(&b, kind, min, max))?;
        Ok(b)
    })
    .await?
}

/// Parse an opening record and bound it by what a selection may hold.
pub(crate) fn hello(b: &[u8]) -> io::Result<Hello> {
    let hello = checked(Hello::parse(b))?;
    if !(1..=folders::LIMIT).contains(&hello.entries) || hello.total == 0 {
        return Err(invalid());
    }
    Ok(hello)
}

pub(crate) async fn upload(
    mut link: Link,
    task: String,
    folder: Folder,
    count: Counter,
) -> io::Result<()> {
    count.set_items(folder.items());
    let hello = Hello {
        task,
        entries: folder.items(),
        total: folder.size(),
    };
    send(&mut link, &hello.encode()).await?;
    if checked(wire::reply_task(
        &read(&mut link, Kind::Reply, REPLY, REPLY).await?,
    ))? != hello.task
    {
        return Err(invalid());
    }
    let mut index = 0;
    for batch in folder.entries.chunks(48) {
        let rows: Vec<_> = batch
            .iter()
            .enumerate()
            .map(|(i, e)| wire::Entry {
                path: e.path.clone(),
                directory: e.directory,
                index: index + i as u32,
                size: e.size,
                modified: e
                    .modified
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            })
            .collect();
        send(&mut link, &wire::list(&rows)).await?;
        let len = LIST + batch.len() * wire::ROW;
        let reply = read(&mut link, Kind::Request, len, len).await?;
        let requests = checked(wire::parse_request(&reply, batch.len()))?;
        for (e, row) in batch.iter().zip(requests) {
            count.ready().await;
            let offset = row.offset;
            let skip = u32::from(row.skip);
            let secure = matches!(&link, Link::Secure(_));
            if row.index != index
                || offset > e.size
                || (skip == 0 && offset == e.size)
                || (skip == 1 && offset != e.size && (secure || offset != 0))
            {
                return Err(invalid());
            }
            if e.size > 0 {
                let file = crate::transfer::Upload::from(folder.open(index as usize).await?);
                resume::prove_prefix(&file, &mut link, offset).await?;
                count.reused(if skip == 1 { e.size } else { offset });
                if skip == 0 {
                    send(&mut link, &wire::data(index, Op::Start, 1)).await?;
                    let mut left = e.size - offset;
                    while left > 0 {
                        count.ready().await;
                        let n = left.min(BLOCK as u64) as usize;
                        let mut b = wire::data(index, Op::Bytes, n);
                        timeout(IDLE, file.read_at(e.size - left, &mut b[DATA..])).await??;
                        count.pace(n).await;
                        send(&mut link, &b).await?;
                        left -= n as u64;
                        count.advance(n as u64);
                    }
                }
            }
            if skip == 1 {
                send(&mut link, &wire::data(index, Op::Skip, 1)).await?;
            }
            let mut previous = 0;
            loop {
                let ack = checked(wire::parse_ack(
                    &read(&mut link, Kind::Ack, ACK, ACK).await?,
                ))?;
                if ack.index != index || ack.done > e.size || ack.skip != skip {
                    return Err(invalid());
                }
                if ack.done == e.size || (skip == 1 && ack.done == 0) {
                    break;
                }
                if ack.done <= previous {
                    return Err(invalid());
                }
                previous = ack.done;
            }
            count.finish_item();
            index += 1;
        }
    }
    send(&mut link, &wire::end()).await?;
    read(&mut link, Kind::Finish, END, END).await?;
    Ok(())
}

pub(crate) struct Download(pub TempDir, pub Link);
pub(crate) async fn finish(mut link: Link) -> io::Result<()> {
    send(&mut link, &wire::finish()).await
}

async fn receive_entry(
    link: &mut Link,
    target: Option<(File, &mut resume::Part)>,
    index: u32,
    bytes: u64,
    count: &Counter,
) -> io::Result<()> {
    let offset = target.as_ref().map_or(0, |(_, p)| p.offset());
    let flag = u32::from(bytes == offset);
    if let Some((_, part)) = &target
        && let Link::Secure(ch) = link
    {
        part.verify(ch).await?;
    }
    count.reused(offset);
    let marker = checked(wire::parse_data(
        &read(link, Kind::Data, DATA + 1, DATA + 1).await?,
    ))?;
    if marker.index != index || marker.op != 2 - flag || marker.len != 1 {
        return Err(invalid());
    }
    if let Some((mut f, part)) = target {
        let mut left = bytes - offset;
        let receive = async {
            while left > 0 {
                count.ready().await;
                let data = read(link, Kind::Data, DATA + 1, DATA + BLOCK).await?;
                let header = checked(wire::parse_data(&data))?;
                let n = header.len as u64;
                if header.index != index
                    || header.op != Op::Bytes as u32
                    || n != data.len() as u64 - DATA as u64
                    || n > left
                {
                    return Err(invalid());
                }
                count.pace(n as usize).await;
                timeout(IDLE, part.write(&mut f, &data[DATA..])).await??;
                count.advance(n);
                left -= n;
            }
            Ok::<_, io::Error>(())
        }
        .await;
        // Tokio can still have a write in flight when the next network read fails.
        f.flush().await?;
        receive?;
        f.sync_all().await?;
    }
    let ack = wire::Ack {
        index,
        done: bytes,
        skip: flag,
    };
    send(link, &wire::ack(ack)).await
}

pub(crate) async fn download(
    mut link: Link,
    hello: Option<Hello>,
    task: &str,
    dir: &Path,
    total: u64,
    count: Counter,
) -> io::Result<Download> {
    let hello = match hello {
        Some(h) => h,
        None => self::hello(&read(&mut link, Kind::Hello, HELLO, HELLO).await?)?,
    };
    if hello.task != task || hello.total != total {
        return Err(invalid());
    }
    fs::create_dir_all(dir).await?;
    let staging = tempfile::Builder::new().prefix(".utalk-").tempdir_in(dir)?;
    send(&mut link, &wire::reply(task)).await?;
    count.set_items(hello.entries);
    let mut cache = resume::Cache::new(dir, count.clone()).await;
    let work = async {
        let mut names = Names::default();
        let mut index = 0;
        let mut remaining = total;
        while index < hello.entries {
            let list = read(&mut link, Kind::List, LIST + ENTRY, MAX_FRAME).await?;
            let rows = checked(wire::parse_list(&list, index, hello.entries - index))?;
            let mut requests = Vec::with_capacity(rows.len());
            let mut batch = vec![];
            for row in &rows {
                remaining = remaining.checked_sub(row.size).ok_or_else(invalid)?;
                let path = staging.path().join(names.add(&row.path, row.directory)?);
                let mut offset = 0;
                let target = if row.directory {
                    fs::create_dir_all(path).await?;
                    None
                } else {
                    fs::create_dir_all(path.parent().ok_or_else(invalid)?).await?;
                    let mut file = File::create_new(&path).await?;
                    let part = cache
                        .prepare(&path, &mut file, &row.path, row.size, row.modified)
                        .await?;
                    offset = cache.part(part).offset();
                    Some((file, part))
                };
                batch.push((target, row.index, row.size));
                requests.push(wire::Request {
                    index: row.index,
                    offset,
                    skip: row.size == offset,
                });
            }
            send(&mut link, &wire::request(&requests)).await?;
            for (target, id, bytes) in batch {
                let target = target.map(|(file, i)| (file, cache.part(i)));
                count.ready().await;
                receive_entry(&mut link, target, id, bytes, &count).await?;
                count.finish_item();
            }
            index += rows.len();
        }
        if remaining != 0 {
            return Err(invalid());
        }
        read(&mut link, Kind::End, END, END).await?;
        Ok(())
    };
    let result = count.interruptible(work).await;
    cache.finish(result).await?;
    Ok(Download(staging, link))
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};

    // Independent encoders for the peer side of these tests.
    fn frame(kind: u32, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        put(&mut b, 0, len as u32);
        put(&mut b, 4, 2);
        put(&mut b, 8, kind);
        b
    }
    fn put(b: &mut [u8], i: usize, n: u32) {
        b[i..i + 4].copy_from_slice(&n.to_be_bytes())
    }
    fn long(b: &mut [u8], i: usize, n: u64) {
        b[i..i + 8].copy_from_slice(&n.to_be_bytes())
    }
    fn word(b: &[u8], i: usize) -> u32 {
        u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
    }

    #[tokio::test]
    async fn classic_folder_resume_skips_at_zero_then_requests_partial_file() -> io::Result<()> {
        const OFFSET: usize = 5 * 1024 * 1024;
        let input = tempfile::tempdir()?;
        let mut second = vec![0; OFFSET];
        second.extend_from_slice(b"remaining bytes");
        fs::write(input.path().join("a.bin"), vec![1; 155_019]).await?;
        fs::write(input.path().join("b.bin"), &second).await?;
        let folder = Folder::inspect(input.path().to_owned()).await.unwrap();
        let count = Counter::default();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut peer = Link::Legacy(TcpStream::connect(listener.local_addr()?).await?);
        let (socket, _) = listener.accept().await?;
        let job = tokio::spawn(upload(
            Link::Legacy(socket),
            "retry".into(),
            folder,
            count.clone(),
        ));
        let hello = read(&mut peer, Kind::Hello, 684, 684).await?;
        let mut reply = frame(2, 672);
        reply[32..632].copy_from_slice(&hello[32..632]);
        send(&mut peer, &reply).await?;
        let list = read(&mut peer, Kind::List, 1346, 1346).await?;
        assert_eq!(word(&list, 32), 2);

        // Windows Classic reports zero for both the offset and the ACK length
        // of a skipped, nonempty file. The next offset is relative to b.bin.
        let mut request = frame(4, 128);
        put(&mut request, 32, 2);
        put(&mut request, 76 + 12, 1);
        put(&mut request, 102, 1);
        long(&mut request, 102 + 4, OFFSET as u64);
        send(&mut peer, &request).await?;
        let skip = read(&mut peer, Kind::Data, 55, 55).await?;
        assert_eq!((word(&skip, 32), word(&skip, 40)), (0, 1));
        let mut ack = frame(6, 58);
        put(&mut ack, 44, 1);
        send(&mut peer, &ack).await?;

        let start = read(&mut peer, Kind::Data, 55, 55).await?;
        assert_eq!((word(&start, 32), word(&start, 40)), (1, 2));
        let data = read(&mut peer, Kind::Data, 55, 54 + BLOCK).await?;
        assert_eq!((word(&data, 32), word(&data, 40)), (1, 0));
        assert_eq!(&data[54..], &second[OFFSET..]);
        let mut ack = frame(6, 58);
        put(&mut ack, 32, 1);
        long(&mut ack, 36, second.len() as u64);
        send(&mut peer, &ack).await?;
        read(&mut peer, Kind::End, 72, 72).await?;
        send(&mut peer, &frame(8, 72)).await?;
        job.await??;
        assert_eq!(count.resumed(), 5_397_899);
        assert_eq!(count.done(), 155_019 + second.len() as u64);
        Ok(())
    }

    // Construct independent wire records, including a split prefix. No use of
    // upload() or the frame encoders for this peer.
    #[tokio::test]
    async fn raw_classic_frames_commit_only_after_end() {
        for mode in ["ok", "disconnect", "escape", "overrun", "wrong-index"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            let tmp = tempfile::tempdir().unwrap();
            let dest = tmp.path().to_owned();
            let recv = tokio::spawn(async move {
                let (t, request) = crate::classic::streams::incoming(stream).await?;
                let crate::classic::streams::Request::Folder(h) = request else {
                    panic!()
                };
                download(
                    Link::Legacy(t),
                    Some(h),
                    "abc",
                    &dest,
                    3,
                    Default::default(),
                )
                .await
            });
            let mut b = [0u8; 684];
            b[..12].copy_from_slice(&[0, 0, 2, 172, 0, 0, 0, 2, 0, 0, 0, 1]);
            b[32..38].copy_from_slice(b"a\0b\0c\0");
            b[635] = 1;
            b[643] = 3;
            client.write_all(&b[..2]).await.unwrap();
            client.write_all(&b[2..]).await.unwrap();
            let mut reply = [0; 672];
            client.read_exact(&mut reply).await.unwrap();
            assert_eq!(reply[11], 2);
            assert_eq!(&reply[32..38], &b[32..38]);
            let mut list = [0u8; 711];
            list[..12].copy_from_slice(&[0, 0, 2, 199, 0, 0, 0, 2, 0, 0, 0, 3]);
            list[35] = 1;
            let name = if mode == "escape" { r"..\x" } else { r"子\x" };
            for (i, ch) in name.encode_utf16().enumerate() {
                list[76 + 2 * i..78 + 2 * i].copy_from_slice(&ch.to_le_bytes())
            }
            list[676] = 1;
            list[680] = u8::from(mode == "wrong-index");
            list[688] = if mode == "overrun" { 4 } else { 3 };
            client.write_all(&list).await.unwrap();
            if matches!(mode, "ok" | "disconnect") {
                let mut request = [0; 102];
                client.read_exact(&mut request).await.unwrap();
                assert_eq!((request[11], request[35]), (4, 1));
                // Classic family 2 uses length at +36, operation at +40.
                let mut marker = [0; 55];
                marker[3] = 55;
                marker[7] = 2;
                marker[11] = 5;
                marker[43] = 2;
                marker[39] = 1;
                client.write_all(&marker).await.unwrap();
                marker[3] = 57;
                marker[43] = 0;
                marker[39] = 3;
                client.write_all(&marker[..54]).await.unwrap();
                client.write_all(b"abc").await.unwrap();
                let mut ack = [0; 58];
                client.read_exact(&mut ack).await.unwrap();
                assert_eq!((ack[11], ack[43]), (6, 3));
                assert!(!tmp.path().join("result").exists());
                if mode == "ok" {
                    let mut end = [0; 72];
                    end[3] = 72;
                    end[7] = 2;
                    end[11] = 7;
                    client.write_all(&end).await.unwrap();
                    let Download(tree, link) = recv.await.unwrap().unwrap();
                    let root = folders::publish(tree, "result", false).unwrap();
                    finish(link).await.unwrap();
                    client.read_exact(&mut end).await.unwrap();
                    assert_eq!(end[11], 8);
                    assert_eq!(std::fs::read(root.join("子/x")).unwrap(), b"abc");
                    continue;
                }
            }
            drop(client);
            assert!(recv.await.unwrap().is_err());
            assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
        }
    }
}
