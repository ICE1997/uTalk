//! Bounded TCP work. Only the actor may publish a finished download.
use crate::{
    Addr, resume,
    secure::{self, Channel, Identity, Link},
};
const CHUNK: usize = 32 * 1024;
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
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use utalk_protocol::MAX_PACKET;

#[derive(Clone, Default)]
pub(crate) struct Counter {
    totals: Arc<Totals>,
    pub budget: Option<Arc<crate::bandwidth::Budget>>,
    pub source: Option<resume::Source>,
    pub image_limit: Option<u64>,
}
#[derive(Default)]
struct Totals {
    individual: std::sync::OnceLock<crate::bandwidth::Budget>,
    interrupt: tokio::sync::Notify,
    pause: std::sync::OnceLock<tokio::sync::watch::Sender<bool>>,
    items: AtomicU64,
    items_done: AtomicU64,
    transferred: AtomicU64,
    resumed: AtomicU64,
    retained: AtomicU64,
}

impl Counter {
    pub fn limited(budget: Arc<crate::bandwidth::Budget>) -> Self {
        Self {
            budget: Some(budget),
            ..Default::default()
        }
    }
    pub fn limit(&self, kib: u32) {
        self.totals
            .individual
            .get_or_init(Default::default)
            .set(kib);
    }
    pub async fn pace(&self, len: usize) {
        // Reserve the same chunk against both ceilings concurrently. Adding
        // the two delays would halve throughput for two equal limits.
        let local = async {
            if let Some(rate) = self.totals.individual.get() {
                rate.wait(len).await;
            }
        };
        if let Some(budget) = &self.budget {
            tokio::join!(budget.wait(len), local);
        } else {
            local.await;
        }
        self.ready().await;
    }
    pub fn with_source(&self, source: resume::Source) -> Self {
        Self {
            source: Some(source),
            ..self.clone()
        }
    }
    // Each counter has one worker. A permit also covers stopping before
    // the first read or while the user has paused the transfer.
    pub fn interrupt(&self) {
        self.totals.interrupt.notify_one();
    }

    pub async fn interruptible<T>(
        &self,
        work: impl Future<Output = io::Result<T>>,
    ) -> io::Result<T> {
        tokio::select! {
            biased;
            _ = self.totals.interrupt.notified() => Err(io::ErrorKind::ConnectionAborted.into()),
            result = work => result,
        }
    }

    pub fn pause(&self, paused: bool) {
        self.totals
            .pause
            .get_or_init(|| tokio::sync::watch::channel(false).0)
            .send_replace(paused);
    }
    // Block before the next IO operation. Dropping the job also releases the wait.
    pub async fn ready(&self) {
        if let Some(gate) = self.totals.pause.get()
            && *gate.borrow()
        {
            let mut rx = gate.subscribe();
            let _ = rx.wait_for(|paused| !*paused).await;
        }
    }
    pub fn set_items(&self, n: usize) {
        self.totals.items.store(n as u64, Ordering::Relaxed);
    }
    pub fn finish_item(&self) {
        self.totals.items_done.fetch_add(1, Ordering::Relaxed);
    }
    pub fn items(&self) -> (u64, u64) {
        (
            self.totals.items.load(Ordering::Relaxed),
            self.totals.items_done.load(Ordering::Relaxed),
        )
    }
    pub fn advance(&self, n: u64) {
        self.totals.transferred.fetch_add(n, Ordering::Relaxed);
    }
    pub fn reused(&self, n: u64) {
        self.totals.resumed.fetch_add(n, Ordering::Relaxed);
    }
    pub fn saved(&self, n: u64) {
        self.totals.retained.fetch_add(n, Ordering::Relaxed);
    }
    pub fn resumed(&self) -> u64 {
        self.totals.resumed.load(Ordering::Relaxed)
    }
    pub fn retained(&self) -> u64 {
        self.totals.retained.load(Ordering::Relaxed)
    }
    pub fn done(&self) -> u64 {
        self.totals.transferred.load(Ordering::Relaxed) + self.resumed()
    }
}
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
        count.ready().await;
        let limit = left.min(buf.len() as u64) as usize;
        let len = timeout(IDLE, reader.read(&mut buf[..limit])).await??;
        if len == 0 {
            return Err(io::Error::other("传输提前中断"));
        }
        count.pace(len).await;
        timeout(IDLE, writer.write_all(&buf[..len])).await??;
        left -= len as u64;
        count.advance(len as u64);
    }
    timeout(IDLE, writer.flush()).await??;
    Ok(())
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
    let mut at = offset;
    let mut buf = vec![
        0;
        if matches!(stream, Link::Secure(_)) {
            CHUNK
        } else {
            64 * 1024
        }
    ];
    while at < size {
        count.ready().await;
        let n = (size - at).min(buf.len() as u64) as usize;
        timeout(IDLE, file.read_at(at, &mut buf[..n])).await??;
        count.pace(n).await;
        match &mut stream {
            Link::Legacy(tcp) => timeout(IDLE, tcp.write_all(&buf[..n])).await??,
            Link::Secure(ch) => timeout(IDLE, ch.send(&buf[..n])).await??,
        }
        at += n as u64;
        count.advance(n as u64);
    }
    match stream {
        Link::Legacy(mut tcp) => tcp.shutdown().await,
        Link::Secure(mut ch) => ch.stream.shutdown().await,
    }
}

pub async fn download(
    bind: std::net::Ipv4Addr,
    addr: Addr,
    request: impl FnOnce(u64) -> io::Result<Vec<u8>>,
    dir: &Path,
    meta: &utalk_protocol::FileMeta,
    count: Counter,
    route: Option<(Identity, String)>,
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
        let mut stream = secure::connect(bind, addr).await?;
        if let Some((id, key)) = route {
            let mut ch = timeout(IDLE, Channel::request(stream, &id, &key, &request)).await??;
            part.verify(&mut ch).await?;
            count.reused(offset);
            let mut left = size - offset;
            while left > 0 {
                count.ready().await;
                let n = left.min(CHUNK as u64) as usize;
                let block = timeout(IDLE, ch.read(n)).await??;
                if block.len() != n {
                    return Err(io::Error::other("加密文件块不完整"));
                }
                count.pace(n).await;
                timeout(IDLE, part.write(&mut file, &block)).await??;
                left -= n as u64;
                count.advance(n as u64);
            }
            file.flush().await?;
        } else {
            timeout(IDLE, stream.write_all(&request)).await??;
            copy(stream, &mut file, size, count.clone()).await?;
        }
        file.sync_all().await
    };
    let result = count.interruptible(work).await;
    let _ = file.flush().await;
    drop(file);
    cache.finish(result).await?;
    Ok(path)
}

pub(super) fn publish(
    mut tmp: TempPath,
    name: &str,
    conflict: crate::transfer::Conflict,
) -> io::Result<PathBuf> {
    use crate::transfer::Conflict;
    let plain = tmp.with_file_name(name);
    match conflict {
        Conflict::Skip => {
            tmp.persist_noclobber(&plain).map_err(|e| e.error)?;
            return Ok(plain);
        }
        Conflict::Replace { len, modified } => {
            let m = std::fs::symlink_metadata(&plain)?;
            if !m.is_file() || m.len() != len || m.modified()? != modified {
                return Err(io::Error::other("目标文件已变化，已停止覆盖"));
            }
            tmp.persist(&plain).map_err(|e| e.error)?;
            return Ok(plain);
        }
        Conflict::Rename => {}
    }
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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overwrite_requires_unchanged_regular_target() {
        use crate::transfer::Conflict;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        std::fs::write(&target, b"old").unwrap();
        let make = || {
            let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            std::fs::write(file.path(), b"new").unwrap();
            file.into_temp_path()
        };
        let policy = || {
            let m = target.metadata().unwrap();
            Conflict::Replace {
                len: m.len(),
                modified: m.modified().unwrap(),
            }
        };
        assert!(publish(make(), "file", Conflict::Skip).is_err());
        let before = policy();
        std::fs::write(&target, b"changed").unwrap();
        assert!(publish(make(), "file", before).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"changed");
        assert_eq!(publish(make(), "file", policy()).unwrap(), target);
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }
    #[tokio::test]
    async fn paused_copy_wakes_without_losing_or_repeating_bytes() {
        let count = Counter::default();
        let bytes = vec![42u8; 128 * 1024];
        let mut out = Vec::new();
        count.pause(true);
        {
            let mut job = Box::pin(copy(
                bytes.as_slice(),
                &mut out,
                bytes.len() as u64,
                count.clone(),
            ));
            assert!(timeout(Duration::from_millis(20), &mut job).await.is_err());
            assert_eq!(count.done(), 0);
            count.pause(false);
            timeout(Duration::from_secs(1), job).await.unwrap().unwrap();
        }
        assert_eq!(bytes, out);
        assert_eq!(count.done(), bytes.len() as u64);
    }
}
#[tokio::test(start_paused = true)]
async fn per_transfer_ceiling_combines_with_session_without_double_waiting() {
    let b = crate::bandwidth::Bandwidth::default();
    b.upload.set(64);
    let first = Counter::limited(b.select(true));
    let worker = first.clone();
    let other = Counter::limited(b.select(true));
    first.limit(64);
    let start = tokio::time::Instant::now();
    worker.pace(32768).await;
    assert!((500..=505).contains(&start.elapsed().as_millis()));
    b.upload.set(0);
    let start = tokio::time::Instant::now();
    other.pace(32768).await;
    assert_eq!(start.elapsed().as_millis(), 0);
    worker.pace(32768).await;
    assert!((495..=505).contains(&start.elapsed().as_millis()));
    first.limit(0);
    let start = tokio::time::Instant::now();
    worker.pace(32768).await;
    assert_eq!(start.elapsed().as_millis(), 0);
}
