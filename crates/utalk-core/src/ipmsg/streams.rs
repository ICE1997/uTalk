//! Bounded TCP work. Only the actor may publish a finished download.
use crate::{
    Addr, resume,
    secure::{self, Identity, Link},
    transfer::{
        Blocks, Counter, IDLE,
        reverse::Fallback,
        secure_reverse::{Dialed, pull},
    },
};
use std::{io, path::Path, time::Duration};
use tempfile::{NamedTempFile, TempPath};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use utalk_protocol::MAX_PACKET;

pub async fn handshake(mut stream: TcpStream) -> io::Result<(TcpStream, Vec<u8>)> {
    let mut buf = vec![0; MAX_PACKET];
    let mut n = 0;
    timeout(Duration::from_secs(5), async {
        while n < buf.len() {
            let len = stream.read(&mut buf[n..]).await?;
            if len == 0 {
                break;
            }
            if let Some(end) = buf[n..n + len].iter().position(|b| *b == 0) {
                buf.truncate(n + end + 1);
                return Ok((stream, buf));
            }
            n += len;
            // ShiYeLine ends GETFILEDATA after the third data separator and
            // waits for bytes without sending a NUL or closing the stream.
            // Only recognise a full header + packet:file:offset: here. The
            // codec and the active offer still validate every field.
            if buf[..n].starts_with(b"1@shiyeline:")
                && buf[n - 1] == b':'
                && buf[..n].iter().filter(|&&b| b == b':').count() == 8
            {
                buf.truncate(n);
                return Ok((stream, buf));
            }
        }
        Err(io::Error::other("文件请求不完整"))
    })
    .await?
}

pub async fn upload(
    file: impl Into<crate::transfer::Upload>,
    mut stream: Link,
    offset: u64,
    size: u64,
    count: Counter,
) -> io::Result<()> {
    let file = file.into();
    file.verify(size, None).await?;
    resume::prove_prefix(&file, &mut stream, offset).await?;
    let mut blocks = Blocks::new(&count, offset, size);
    while let Some((at, n)) = blocks.next().await {
        let mut block = vec![0; n];
        blocks.read(file.read_at(at, &mut block)).await?;
        let write = async {
            match &mut stream {
                Link::Legacy(tcp) => tcp.write_all(&block).await,
                Link::Secure(ch) => ch.send(&block).await,
            }
        };
        blocks.commit(n, write).await?;
    }
    match stream {
        Link::Legacy(mut tcp) => tcp.shutdown().await,
        Link::Secure(mut ch) => ch.stream.shutdown().await,
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn download(
    bind: std::net::Ipv4Addr,
    addr: Addr,
    request: impl FnOnce(u64) -> io::Result<Vec<u8>>,
    dir: &Path,
    meta: &utalk_protocol::FileMeta,
    count: Counter,
    route: Option<(Identity, String)>,
    fallback: Option<Fallback<Dialed>>,
) -> io::Result<TempPath> {
    tokio::fs::create_dir_all(dir).await?;
    let (f, path) = NamedTempFile::new_in(dir)?.into_parts();
    let mut file = File::from_std(f);
    let size = meta.size;
    let mut cache = resume::Cache::new(dir, count.clone()).await;
    let id = cache
        .prepare(&path, &mut file, "", size, meta.modified)
        .await?;
    let part = cache.part(id);
    let offset = part.offset();
    let request = request(offset)?;
    let work = async {
        if let Some((id, key)) = route {
            let mut ch = timeout(IDLE, pull(bind, addr, &id, &key, &request, fallback)).await??;
            part.verify(&mut ch).await?;
            count.reused(offset);
            let mut blocks = Blocks::new(&count, offset, size);
            while let Some((_, n)) = blocks.next().await {
                let block = blocks.read(ch.read(n)).await?;
                if block.len() != n {
                    return Err(io::Error::other("加密文件块不完整"));
                }
                blocks.commit(n, part.write(&mut file, &block)).await?;
            }
            file.flush().await?;
        } else {
            let mut stream = secure::connect(bind, addr).await?;
            timeout(IDLE, stream.write_all(&request)).await??;
            let mut blocks = Blocks::new(&count, 0, size);
            while let Some((_, max)) = blocks.next().await {
                let mut block = vec![0; max];
                let n = blocks.read(stream.read(&mut block)).await?;
                if n == 0 {
                    return Err(io::Error::other("传输提前中断"));
                }
                blocks.commit(n, file.write_all(&block[..n])).await?;
            }
            timeout(IDLE, file.flush()).await??;
        }
        file.sync_all().await
    };
    let result = count.interruptible(work).await;
    let _ = file.flush().await;
    drop(file);
    cache.finish(result).await?;
    Ok(path)
}
