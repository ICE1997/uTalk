//! Direct Classic file and inline image transport. Control frames use ENet,
//! bytes flow only on an explicitly offered or accepted TCP connection.
use crate::{
    Addr, Ipv4Addr, resume, secure,
    transfer::{Blocks, CHUNK, Counter, IDLE},
};
use md5::{Digest, Md5};
use std::{io, path::Path, time::Duration};
use tempfile::{NamedTempFile, TempPath};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use utalk_protocol::nwt::stream::{self as wire, file};

const IMAGE_MAX: u64 = 16 * 1024 * 1024;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, wire::Mismatch)
}
fn checked<T>(r: wire::Result<T>) -> io::Result<T> {
    r.map_err(|_| invalid())
}

async fn read_prefix(tcp: &mut TcpStream) -> io::Result<[u8; wire::PREFIX]> {
    let mut prefix = [0; wire::PREFIX];
    tcp.read_exact(&mut prefix).await?;
    Ok(prefix)
}
async fn read_rest(
    tcp: &mut TcpStream,
    prefix: [u8; wire::PREFIX],
    len: usize,
) -> io::Result<Vec<u8>> {
    let mut b = vec![0; len];
    b[..wire::PREFIX].copy_from_slice(&prefix);
    tcp.read_exact(&mut b[wire::PREFIX..]).await?;
    Ok(b)
}
async fn receive(tcp: &mut TcpStream, kind: file::Kind, exact: usize) -> io::Result<Vec<u8>> {
    timeout(IDLE, async {
        let prefix = read_prefix(tcp).await?;
        let len = checked(file::check_prefix(&prefix, kind, exact))?;
        read_rest(tcp, prefix, len).await
    })
    .await?
}
async fn send(tcp: &mut TcpStream, bytes: &[u8]) -> io::Result<()> {
    timeout(IDLE, tcp.write_all(bytes)).await?
}

pub(crate) enum Request {
    File(u64),
    Folder(crate::classic::folders::Hello),
    /// A sender dialing back with our task number from X_REVERSE_FILE_REQ.
    Reverse(u64),
    /// A folder receiver dialing back with the TASK_ID from our
    /// X_REVERSE_FOLDER_REQ.
    FolderReverse(String),
}
pub(crate) async fn incoming(mut tcp: TcpStream) -> io::Result<(TcpStream, Request)> {
    let (opening, b) = timeout(Duration::from_secs(5), async {
        let prefix = read_prefix(&mut tcp).await?;
        let (opening, len) = checked(wire::opening(&prefix))?;
        Ok::<_, io::Error>((opening, read_rest(&mut tcp, prefix, len).await?))
    })
    .await??;
    let request = match opening {
        wire::Opening::Folder => Request::Folder(crate::classic::folders::hello(&b)?),
        wire::Opening::File => Request::File(checked(file::parse_request(&b))?),
        wire::Opening::Reverse => Request::Reverse(checked(file::parse_hello(&b))?),
        wire::Opening::FolderReverse => {
            Request::FolderReverse(checked(wire::folder::reverse_task(&b))?)
        }
    };
    Ok((tcp, request))
}
#[cfg(test)]
pub(crate) async fn request(tcp: TcpStream) -> io::Result<(TcpStream, u64)> {
    match incoming(tcp).await? {
        (tcp, Request::File(id)) => Ok((tcp, id)),
        _ => Err(invalid()),
    }
}
pub(crate) async fn upload(
    mut tcp: TcpStream,
    file: impl Into<crate::transfer::Upload>,
    fid: u64,
    size: u64,
    modified: u64,
    count: Counter,
) -> io::Result<()> {
    let source = file.into();
    source.verify(size, Some(modified)).await?;
    send(
        &mut tcp,
        &file::meta(file::Meta {
            fid,
            size,
            modified,
        }),
    )
    .await?;
    let req = receive(&mut tcp, file::Kind::Resume, file::CONTROL).await?;
    let (id, offset) = checked(file::parse_resume(&req))?;
    if id != fid || offset >= size {
        return Err(invalid());
    }
    count.reused(offset);
    let mut blocks = Blocks::new(&count, offset, size);
    while let Some((at, n)) = blocks.next().await {
        let mut b = file::data(fid, size, at, n);
        blocks
            .read(source.read_at(at, &mut b[file::DATA..]))
            .await?;
        blocks.commit(n, tcp.write_all(&b)).await?;
    }
    tcp.shutdown().await
}

fn image_type(bytes: &[u8]) -> io::Result<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Ok("jpg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Ok("webp")
    } else {
        Err(io::Error::other("不支持的原生图片格式"))
    }
}
pub(crate) async fn image_digest(file: &mut File, size: u64) -> io::Result<[u8; 16]> {
    read_image(file, size, None).await
}

// Copy while hashing. Nothing is made visible in the destination directory.
pub(crate) async fn snapshot_image(file: &mut File, size: u64) -> io::Result<(File, [u8; 16])> {
    let mut snapshot = File::from_std(tokio::task::spawn_blocking(tempfile::tempfile).await??);
    let digest = read_image(file, size, Some(&mut snapshot)).await?;
    snapshot.flush().await?;
    let modified = file.metadata().await?.modified()?;
    let held = snapshot.into_std().await;
    let snapshot = tokio::task::spawn_blocking(move || {
        held.set_modified(modified)?;
        Ok::<_, io::Error>(File::from_std(held))
    })
    .await??;
    Ok((snapshot, digest))
}

#[cfg(test)]
tokio::task_local! { pub(crate) static IMAGE_BYTES: std::cell::Cell<u64>; }

async fn read_image(
    file: &mut File,
    size: u64,
    mut snapshot: Option<&mut File>,
) -> io::Result<[u8; 16]> {
    if !(1..=IMAGE_MAX).contains(&size) {
        return Err(invalid());
    }
    let mut hash = Md5::new();
    let mut buf = vec![0; CHUNK];
    let mut left = size;
    while left > 0 {
        let n = left.min(CHUNK as u64) as usize;
        file.read_exact(&mut buf[..n]).await?;
        #[cfg(test)]
        let _ = IMAGE_BYTES.try_with(|bytes| bytes.set(bytes.get() + n as u64));
        if left == size {
            image_type(&buf[..n])?;
        }
        hash.update(&buf[..n]);
        if let Some(target) = snapshot.as_mut() {
            target.write_all(&buf[..n]).await?;
        }
        left -= n as u64;
    }
    file.rewind().await?;
    Ok(hash.finalize().into())
}

/// The peer accepted the TCP connection and closed it without answering the
/// request. Classic does this for an expired image or an unauthorised device,
/// so it is reported apart from a transfer that broke off midway.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Refused {
    #[error("对方拒绝了下载请求（图片可能已过期或对方未授权本机）")]
    Image,
    #[error("对方拒绝了下载请求（文件可能已取消或对方未授权本机）")]
    File,
}
impl Refused {
    fn error(self) -> io::Error {
        io::Error::new(io::ErrorKind::ConnectionRefused, self)
    }
}

/// Read the sender's metadata. A close or reset before its first byte means
/// the request was refused. Anything after that is an ordinary disconnect.
async fn answer(tcp: &mut TcpStream, refused: Refused) -> io::Result<Vec<u8>> {
    timeout(IDLE, async {
        let mut prefix = [0; wire::PREFIX];
        let first = match tcp.read(&mut prefix).await {
            Ok(0) => return Err(refused.error()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::BrokenPipe
                ) =>
            {
                return Err(refused.error());
            }
            result => result?,
        };
        tcp.read_exact(&mut prefix[first..]).await?;
        let len = checked(file::check_prefix(&prefix, file::Kind::Meta, file::CONTROL))?;
        read_rest(tcp, prefix, len).await
    })
    .await?
}

/// Dial a receiver that asked for a reverse connection (X_REVERSE_FILE_REQ),
/// open with its task number and read the request that follows. The caller
/// serves the file exactly as on a connection the receiver opened.
pub(crate) async fn reverse(bind: Ipv4Addr, addr: Addr, task: u64) -> io::Result<(TcpStream, u64)> {
    let mut tcp = timeout(crate::transfer::reverse::DIAL, secure::connect(bind, addr)).await??;
    send(&mut tcp, &file::hello(task)).await?;
    match incoming(tcp).await? {
        (tcp, Request::File(fid)) => Ok((tcp, fid)),
        _ => Err(invalid()),
    }
}

/// Dial a folder sender that asked for a reverse connection
/// (X_REVERSE_FOLDER_REQ), open with its task and read the folder hello it
/// answers with. The caller matches it exactly as an accepted hello.
pub(crate) async fn reverse_folder(
    bind: Ipv4Addr,
    addr: Addr,
    task: &str,
) -> io::Result<(TcpStream, crate::classic::folders::Hello)> {
    let mut tcp = timeout(crate::transfer::reverse::DIAL, secure::connect(bind, addr)).await??;
    send(&mut tcp, &wire::folder::reverse_hello(task)).await?;
    match incoming(tcp).await? {
        (tcp, Request::Folder(hello)) if hello.task == task => Ok((tcp, hello)),
        _ => Err(invalid()),
    }
}

async fn begin(
    mut tcp: TcpStream,
    fid: u64,
    refused: Refused,
) -> io::Result<(TcpStream, u64, u64)> {
    send(&mut tcp, &file::request(fid)).await?;
    let b = answer(&mut tcp, refused).await?;
    let meta = checked(file::parse_meta(&b))?;
    if meta.fid != fid || meta.size == 0 {
        return Err(invalid());
    }
    Ok((tcp, meta.size, meta.modified))
}

async fn chunk(tcp: &mut TcpStream, fid: u64, size: u64, offset: u64) -> io::Result<Vec<u8>> {
    let b = receive(tcp, file::Kind::Data, 0).await?;
    checked(file::parse_data(&b, fid, size, offset))?;
    Ok(b)
}

pub(crate) async fn send_avatar(mut tcp: TcpStream, fid: u64, data: &[u8]) -> io::Result<()> {
    let size = data.len() as u64;
    timeout(Duration::from_secs(6), async {
        let meta = file::Meta {
            fid,
            size,
            modified: 0,
        };
        send(&mut tcp, &file::meta(meta)).await?;
        let req = receive(&mut tcp, file::Kind::Resume, file::CONTROL).await?;
        if checked(file::parse_resume(&req))? != (fid, 0) {
            return Err(invalid());
        }
        for (index, bytes) in data.chunks(CHUNK).enumerate() {
            let mut frame = file::data(fid, size, (index * CHUNK) as u64, bytes.len());
            frame[file::DATA..].copy_from_slice(bytes);
            send(&mut tcp, &frame).await?;
        }
        tcp.shutdown().await
    })
    .await?
}
pub(crate) async fn avatar(
    bind: Ipv4Addr,
    addr: Addr,
    fid: u64,
    digest: [u8; 16],
) -> io::Result<Vec<u8>> {
    timeout(Duration::from_secs(6), async {
        let tcp = secure::connect(bind, addr).await?;
        let (mut tcp, size, _) = begin(tcp, fid, Refused::Image).await?;
        if size > 512 * 1024 {
            return Err(invalid());
        }
        send(&mut tcp, &file::resume(fid, 0)).await?;
        let mut bytes = Vec::with_capacity(size as usize);
        while bytes.len() < size as usize {
            let block = chunk(&mut tcp, fid, size, bytes.len() as u64).await?;
            bytes.extend_from_slice(&block[file::DATA..]);
        }
        if <[u8; 16]>::from(Md5::digest(&bytes)) != digest {
            return Err(invalid());
        }
        image_type(&bytes)?;
        Ok(bytes)
    })
    .await?
}

pub(crate) struct Download {
    pub path: TempPath,
    pub size: u64,
    pub extension: Option<&'static str>,
}
#[cfg(test)]
pub(crate) async fn download(
    bind: Ipv4Addr,
    addr: Addr,
    dir: &Path,
    fid: u64,
    expected: u64,
    digest: Option<[u8; 16]>,
    count: Counter,
) -> io::Result<Download> {
    let open = secure::connect(bind, addr);
    download_via(open, dir, fid, expected, digest, count).await
}
/// Download over the stream `open` yields: a direct connection to the
/// sender, or one it dialed back. The request is the same on both.
pub(crate) async fn download_via(
    open: impl Future<Output = io::Result<TcpStream>>,
    dir: &Path,
    fid: u64,
    expected: u64,
    digest: Option<[u8; 16]>,
    count: Counter,
) -> io::Result<Download> {
    let refused = if digest.is_some() {
        Refused::Image
    } else {
        Refused::File
    };
    let (mut tcp, size, modified) = begin(open.await?, fid, refused).await?;
    if let Some(limit) = count.image_limit
        && (size > limit || digest.is_none())
    {
        return Err(io::Error::other(
            "图片超过自动接收上限，未下载。请对方重新发送。",
        ));
    }
    if (digest.is_some() && size > IMAGE_MAX) || (digest.is_none() && size != expected) {
        return Err(invalid());
    }
    tokio::fs::create_dir_all(dir).await?;
    let (file, path) = NamedTempFile::new_in(dir)?.into_parts();
    let mut file = File::from_std(file);
    let mut cache = resume::Cache::new(dir, count.clone()).await;
    let id = cache.prepare(&path, &mut file, "", size, modified).await?;
    let offset = cache.part(id).offset();
    let work = async {
        send(&mut tcp, &file::resume(fid, offset)).await?;
        count.reused(offset);
        let mut hash = Md5::new();
        let mut signature = Vec::with_capacity(12);
        let part = cache.part(id);
        let mut blocks = Blocks::new(&count, offset, size);
        while let Some((at, _)) = blocks.next().await {
            let b = blocks.read(chunk(&mut tcp, fid, size, at)).await?;
            let payload = &b[file::DATA..];
            if digest.is_some() {
                signature.extend_from_slice(&payload[..payload.len().min(12 - signature.len())]);
                hash.update(payload);
            }
            blocks
                .commit(payload.len(), part.write(&mut file, payload))
                .await?;
        }
        let extension = if let Some(expected) = digest {
            // MD5 here is Classic's image identifier, never a peer authentication check.
            if <[u8; 16]>::from(hash.finalize()) != expected {
                return Err(io::Error::other("图片校验失败"));
            }
            Some(image_type(&signature)?)
        } else {
            None
        };
        file.flush().await?;
        file.sync_all().await?;
        Ok(extension)
    };
    let result = count.interruptible(work).await;
    let _ = file.flush().await;
    drop(file);
    let extension = cache.finish(result).await?;
    Ok(Download {
        path,
        size,
        extension,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const DATA: usize = file::DATA;
    // Independent encoder for the peer side of these tests.
    fn header(kind: u32, length: usize, fields: &[u64]) -> Vec<u8> {
        let mut b = vec![0; length];
        b[..4].copy_from_slice(&(length as u32).to_be_bytes());
        b[4..8].copy_from_slice(&1u32.to_be_bytes());
        b[8..12].copy_from_slice(&kind.to_be_bytes());
        for (word, value) in b[52..].as_chunks_mut::<8>().0.iter_mut().zip(fields) {
            word.copy_from_slice(&value.to_be_bytes())
        }
        b
    }
    fn field(b: &[u8], at: usize) -> u64 {
        u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
    }
    #[tokio::test]
    async fn oversized_auto_image_stops_before_requesting_content() -> io::Result<()> {
        let ip = Ipv4Addr::LOCALHOST;
        let dir = tempfile::tempdir()?;
        let listener = tokio::net::TcpListener::bind((ip, 0)).await?;
        let addr = Addr::new(ip, listener.local_addr()?.port());
        let task = tokio::spawn(async move {
            let (mut tcp, id) = request(listener.accept().await.unwrap().0).await.unwrap();
            send(&mut tcp, &header(2, 108, &[id, 2048, 1]))
                .await
                .unwrap();
            assert_eq!(tcp.read(&mut [0; 1]).await.unwrap_or(0), 0);
        });
        let mut count = Counter::default();
        count.image_limit = Some(1024);
        let result = download(ip, addr, dir.path(), 42, 0, Some([0; 16]), count).await;
        assert!(result.err().unwrap().to_string().contains("上限"));
        assert_eq!(dir.path().read_dir()?.count(), 0);
        task.await.unwrap();
        Ok(())
    }
    #[tokio::test]
    async fn peer_closing_after_the_request_is_a_refusal_not_a_disconnect() {
        let ip = Ipv4Addr::LOCALHOST;
        for (stage, digest) in [
            ("refuse image", Some([0; 16])),
            ("refuse file", None),
            ("reset", Some([0; 16])),
            ("after meta", None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
            let addr = Addr::new(ip, listener.local_addr().unwrap().port());
            let server = async {
                let (mut tcp, id) = request(listener.accept().await.unwrap().0).await.unwrap();
                assert_eq!(id, 42);
                match stage {
                    "reset" => tcp.set_zero_linger().unwrap(),
                    "after meta" => {
                        send(&mut tcp, &header(2, 108, &[id, 8, 1])).await.unwrap();
                        receive(&mut tcp, file::Kind::Resume, 108).await.unwrap();
                    }
                    _ => {}
                }
            };
            let ((), result) = tokio::join!(
                server,
                download(ip, addr, dir.path(), 42, 8, digest, Counter::default())
            );
            let error = result.err().unwrap();
            let refusal = error.get_ref().and_then(|e| e.downcast_ref::<Refused>());
            match stage {
                "after meta" => {
                    assert!(refusal.is_none(), "{stage}: {error}");
                    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{stage}");
                }
                _ => {
                    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused, "{stage}");
                    let expected = if digest.is_some() { "图片" } else { "文件" };
                    assert!(error.to_string().contains("对方拒绝了下载请求"), "{error}");
                    assert!(error.to_string().contains(expected), "{error}");
                    assert!(refusal.is_some());
                }
            }
            assert_eq!(dir.path().read_dir().unwrap().count(), 0, "{stage}");
        }
    }

    #[tokio::test]
    async fn resume_classic_single_file_upload_honors_windows_offset() -> io::Result<()> {
        const OFFSET: u64 = 12 * 1024 * 1024;
        const FID: u64 = 0x3000_0000_0000_0123;
        let tail = b"single-file suffix";
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("source.bin");
        let mut file = File::create(&path).await?;
        file.seek(io::SeekFrom::Start(OFFSET)).await?;
        file.write_all(tail).await?;
        file.flush().await?;
        drop(file);
        let file = File::open(path).await?;
        let stat = file.metadata().await?;
        let modified = stat
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let size = stat.len();
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let mut peer = TcpStream::connect(listener.local_addr()?).await?;
        let (stream, _) = listener.accept().await?;
        let count = Counter::default();
        let sender = tokio::spawn(upload(stream, file, FID, size, modified, count.clone()));
        let hello = receive(&mut peer, file::Kind::Meta, 108).await?;
        assert_eq!(
            (field(&hello, 52), field(&hello, 60), field(&hello, 68)),
            (FID, size, modified)
        );

        // Windows Classic sends the exact saved length in a family 1 type 3
        // request. Bytes beyond the offset can be nonzero and are not data.
        let mut request = [0; 108];
        request[..12].copy_from_slice(&[0, 0, 0, 108, 0, 0, 0, 1, 0, 0, 0, 3]);
        request[52..60].copy_from_slice(&FID.to_be_bytes());
        request[60..68].copy_from_slice(&OFFSET.to_be_bytes());
        request[68..].fill(0x5a);
        peer.write_all(&request).await?;
        let block = receive(&mut peer, file::Kind::Data, 100 + tail.len()).await?;
        assert_eq!(
            (field(&block, 52), field(&block, 60), field(&block, 68)),
            (FID, size, OFFSET)
        );
        assert_eq!(&block[76..80], &(tail.len() as u32).to_be_bytes());
        assert_eq!(&block[100..], tail);
        sender.await??;
        assert_eq!((count.done(), count.resumed()), (size, OFFSET));
        Ok(())
    }

    #[tokio::test]
    async fn resume_classic_single_file_validates_overlap_and_identity() {
        let ip = Ipv4Addr::LOCALHOST;
        let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
        let addr = Addr::new(ip, listener.local_addr().unwrap().port());
        let total = 75007;
        let data: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        for mode in [
            "ok",
            "overlap",
            "peer",
            "modified",
            "corrupt",
            "second disconnect",
            "restart",
        ] {
            let dir = tempfile::tempdir().unwrap();
            for attempt in 0..=if mode == "second disconnect" { 2 } else { 1 } {
                let expected = if attempt == 0 || matches!(mode, "peer" | "modified" | "corrupt") {
                    0
                } else {
                    CHUNK - 4096
                };
                let sender = if mode == "peer" && attempt > 0 {
                    "other"
                } else {
                    "sender"
                };
                let modified = if mode == "modified" && attempt > 0 {
                    56
                } else {
                    55
                };
                let fid = 7 + attempt;
                let counter =
                    Counter::default().with_source(resume::Source::Classic(sender.into()));
                let server = async {
                    let (mut tcp, id) = request(listener.accept().await.unwrap().0).await.unwrap();
                    assert_eq!(id, fid);
                    send(&mut tcp, &header(2, 108, &[id, total, modified]))
                        .await
                        .unwrap();
                    let offset = field(
                        &receive(&mut tcp, file::Kind::Resume, 108).await.unwrap(),
                        60,
                    ) as usize;
                    assert_eq!(offset, expected, "{mode}");
                    if mode == "second disconnect" && attempt == 1 {
                        return;
                    }
                    let mut at = offset;
                    while at < data.len() {
                        let n = if attempt == 0 {
                            CHUNK
                        } else {
                            (data.len() - at).min(2187)
                        };
                        let mut b = header(4, DATA + n, &[id, total, at as u64]);
                        b[76..80].copy_from_slice(&(n as u32).to_be_bytes());
                        b[DATA..].copy_from_slice(&data[at..at + n]);
                        if attempt > 0 && mode == "overlap" {
                            b[DATA] ^= 1;
                        }
                        send(&mut tcp, &b).await.unwrap();
                        if attempt == 0 && mode == "restart" {
                            timeout(Duration::from_secs(2), async {
                                while counter.done() < CHUNK as u64 {
                                    tokio::task::yield_now().await;
                                }
                            })
                            .await
                            .unwrap();
                            counter.interrupt();
                            let mut buf = [0; 1];
                            assert_eq!(tcp.read(&mut buf).await.unwrap(), 0);
                            return;
                        }
                        if attempt == 0 || mode == "overlap" {
                            return;
                        }
                        at += n;
                    }
                };
                let ((), result) = tokio::join!(
                    server,
                    download(ip, addr, dir.path(), fid, total, None, counter.clone())
                );
                if attempt == 0 || mode == "second disconnect" && attempt == 1 {
                    if mode == "restart" {
                        assert_eq!(
                            result.as_ref().err().unwrap().kind(),
                            io::ErrorKind::ConnectionAborted
                        );
                    }
                    assert!(result.is_err());
                    assert_eq!(counter.retained(), CHUNK as u64);
                    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
                    if mode == "corrupt" {
                        let path = dir
                            .path()
                            .read_dir()
                            .unwrap()
                            .next()
                            .unwrap()
                            .unwrap()
                            .path();
                        std::fs::write(path, vec![9; CHUNK]).unwrap();
                    }
                } else if mode == "overlap" {
                    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidData);
                    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
                } else {
                    assert_eq!(std::fs::read(result.unwrap().path).unwrap(), data);
                    assert_eq!(counter.resumed(), expected as u64);
                    assert_eq!(counter.done(), total);
                }
            }
        }
    }

    #[tokio::test]
    async fn native_avatar_is_bounded_and_digest_checked() {
        let ip = Ipv4Addr::LOCALHOST;
        let png=hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap();
        let digest = Md5::digest(&png).into();
        for (length, expected) in [
            (png.len() as u64, digest),
            (png.len() as u64, [0; 16]),
            (512 * 1024 + 1, digest),
        ] {
            let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
            let dest = Addr::new(ip, listener.local_addr().unwrap().port());
            let server = async {
                let (mut socket, id) = request(listener.accept().await.unwrap().0).await.unwrap();
                assert_eq!(id, 10);
                send(&mut socket, &header(2, 108, &[id, length, 0]))
                    .await
                    .unwrap();
                if length > 512 * 1024 {
                    assert!(receive(&mut socket, file::Kind::Resume, 108).await.is_err());
                    return;
                }
                receive(&mut socket, file::Kind::Resume, 108).await.unwrap();
                let mut block = header(4, DATA + png.len(), &[id, length, 0]);
                block[76..80].copy_from_slice(&(png.len() as u32).to_be_bytes());
                block[DATA..].copy_from_slice(&png);
                send(&mut socket, &block).await.unwrap();
            };
            let ((), result) = tokio::join!(server, avatar(ip, dest, 10, expected));
            if length == png.len() as u64 && expected == digest {
                assert_eq!(result.unwrap(), png)
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[tokio::test]
    async fn cancellation_removes_incomplete_native_download() {
        let ip = Ipv4Addr::LOCALHOST;
        let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
        let dest = Addr::new(ip, listener.local_addr().unwrap().port());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let progress = Counter::default();
        let counter = progress.clone();
        let total = 64 * 1024 * 1024;
        let client =
            tokio::spawn(async move { download(ip, dest, &path, 7, total, None, counter).await });
        let (mut socket, id) = request(listener.accept().await.unwrap().0).await.unwrap();
        send(&mut socket, &header(2, 108, &[id, total, 0]))
            .await
            .unwrap();
        receive(&mut socket, file::Kind::Resume, 108).await.unwrap();
        let mut first = header(4, DATA + CHUNK, &[id, total, 0]);
        first[76..80].copy_from_slice(&(CHUNK as u32).to_be_bytes());
        send(&mut socket, &first).await.unwrap();
        timeout(Duration::from_secs(4), async {
            while progress.done() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await
            }
        })
        .await
        .unwrap();
        assert_eq!(progress.done(), CHUNK as u64);
        client.abort();
        assert!(matches!(client.await,Err(e) if e.is_cancelled()));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
    #[tokio::test]
    async fn reject_bad_chunks_and_digests_without_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let ip = Ipv4Addr::LOCALHOST;
        for fault in 0..6 {
            let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
            let addr = Addr::new(ip, listener.local_addr().unwrap().port());
            let server = async {
                let (mut tcp, id) = request(listener.accept().await.unwrap().0).await.unwrap();
                assert_eq!(id, 7);
                send(&mut tcp, &header(2, 108, &[id, 8, 0])).await.unwrap();
                receive(&mut tcp, file::Kind::Resume, 108).await.unwrap();
                let mut chunk = header(4, 108, &[id, 8, 0]);
                chunk[79] = 8;
                chunk[100..].copy_from_slice(b"\x89PNG\r\n\x1a\n");
                match fault {
                    0 => chunk[59] = 6,
                    1 => chunk[67] = 7,
                    2 => chunk[75] = 1,
                    3 => chunk[79] = 9,
                    4 => chunk.truncate(105),
                    _ => {}
                }
                send(&mut tcp, &chunk).await.unwrap();
            };
            let ((), r) = tokio::join!(
                server,
                download(
                    ip,
                    addr,
                    dir.path(),
                    7,
                    0,
                    Some([0; 16]),
                    Default::default()
                )
            );
            assert!(r.is_err());
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
    }
}
