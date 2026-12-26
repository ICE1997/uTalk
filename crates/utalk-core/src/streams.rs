//! Bounded TCP work. Only the actor may publish a finished download.
use crate::Addr;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tempfile::{NamedTempFile, TempPath};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use utalk_protocol::MAX_PACKET;

pub type Counter = Arc<AtomicU64>;
const IDLE: Duration = Duration::from_secs(30);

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

async fn copy(
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    mut left: u64,
    count: Counter,
) -> io::Result<()> {
    let mut buf = vec![0; 64 * 1024];
    while left > 0 {
        let limit = left.min(buf.len() as u64) as usize;
        let len = timeout(IDLE, reader.read(&mut buf[..limit])).await??;
        if len == 0 {
            return Err(io::Error::other("传输提前中断"));
        }
        timeout(IDLE, writer.write_all(&buf[..len])).await??;
        left -= len as u64;
        count.fetch_add(len as u64, Ordering::Relaxed);
    }
    timeout(IDLE, writer.flush()).await??;
    Ok(())
}

pub async fn upload(
    mut file: File,
    mut stream: TcpStream,
    offset: u64,
    size: u64,
    count: Counter,
) -> io::Result<()> {
    file.seek(io::SeekFrom::Start(offset)).await?;
    copy(file, &mut stream, size - offset, count).await?;
    stream.shutdown().await
}

pub async fn download(
    bind: std::net::Ipv4Addr,
    addr: Addr,
    request: Vec<u8>,
    dir: &Path,
    size: u64,
    count: Counter,
) -> io::Result<TempPath> {
    tokio::fs::create_dir_all(dir).await?;
    let (f, path) = NamedTempFile::new_in(dir)?.into_parts();
    let mut file = File::from_std(f);
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind(Addr::new(bind, 0).into())?;
    let mut stream = timeout(Duration::from_secs(10), socket.connect(addr.into())).await??;
    timeout(IDLE, stream.write_all(&request)).await??;
    copy(stream, &mut file, size, count).await?;
    file.sync_all().await?;
    drop(file);
    Ok(path)
}

pub fn publish(mut tmp: TempPath, name: &str) -> io::Result<PathBuf> {
    let plain = tmp.with_file_name(name);
    let stem = plain.file_stem().unwrap_or_default().to_string_lossy();
    let suffix = plain
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 0..1000 {
        let path = if n == 0 {
            plain.clone()
        } else {
            plain.with_file_name(format!("{stem} ({n}){suffix}"))
        };
        match tmp.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => tmp = e.path,
            Err(e) => return Err(e.error),
        }
    }
    Err(io::Error::other("重名文件过多"))
}
