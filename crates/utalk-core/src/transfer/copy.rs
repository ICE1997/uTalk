//! The chunked copy loop shared by every stream protocol. Framing stays with
//! the protocol; pause, pacing, progress and idle limits live here.
//!
//! ```text
//! let mut blocks = Blocks::new(&count, offset, size);
//! while let Some((at, max)) = blocks.next().await {
//!     let block = blocks.read(source.read_at(at, max)).await?;
//!     blocks.commit(block.len(), sink.write_all(&block)).await?;
//! }
//! ```
use super::Counter;
use std::{io, time::Duration};
use tokio::time::timeout;

/// Largest payload read from a source or written in one frame.
pub(crate) const CHUNK: usize = 32 * 1024;
/// A peer or disk that makes no progress for this long fails the transfer.
pub(crate) const IDLE: Duration = Duration::from_secs(30);

/// Walks `offset..size` block by block. A sender reads at most `max` bytes
/// per block. A receiver takes whatever the peer framed and must reject a
/// payload longer than `size - at` before committing it.
pub(crate) struct Blocks<'a> {
    count: &'a Counter,
    offset: u64,
    size: u64,
}

impl<'a> Blocks<'a> {
    pub(crate) fn new(count: &'a Counter, offset: u64, size: u64) -> Self {
        Self {
            count,
            offset,
            size,
        }
    }
    /// Wait out a pause, then name the next block: its offset and the largest
    /// payload a sender may put in it. `None` once every byte is committed.
    pub(crate) async fn next(&mut self) -> Option<(u64, usize)> {
        if self.offset >= self.size {
            return None;
        }
        self.count.ready().await;
        let max = (self.size - self.offset).min(CHUNK as u64) as usize;
        Some((self.offset, max))
    }
    /// Produce the block within the idle limit.
    pub(crate) async fn read<T>(&self, read: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        timeout(IDLE, read).await?
    }
    /// Pace `n` payload bytes, then run `write` within the idle limit and
    /// count the bytes. `write` does not start before the pacing delay.
    pub(crate) async fn commit(
        &mut self,
        n: usize,
        write: impl Future<Output = io::Result<()>>,
    ) -> io::Result<()> {
        self.count.pace(n).await;
        timeout(IDLE, write).await??;
        self.offset += n as u64;
        self.count.advance(n as u64);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn paused_copy_wakes_without_losing_or_repeating_bytes() {
        let count = Counter::default();
        let bytes = vec![42u8; 128 * 1024];
        let mut out = Vec::new();
        count.pause(true);
        {
            let mut source = bytes.as_slice();
            let sink = &mut out;
            let mut job = Box::pin(async {
                let mut blocks = Blocks::new(&count, 0, bytes.len() as u64);
                while let Some((_, max)) = blocks.next().await {
                    let mut b = vec![0; max];
                    let n = blocks.read(source.read(&mut b)).await?;
                    blocks.commit(n, sink.write_all(&b[..n])).await?;
                }
                Ok::<_, io::Error>(())
            });
            assert!(timeout(Duration::from_millis(20), &mut job).await.is_err());
            assert_eq!(count.done(), 0);
            count.pause(false);
            timeout(Duration::from_secs(1), job).await.unwrap().unwrap();
        }
        assert_eq!(bytes, out);
        assert_eq!(count.done(), bytes.len() as u64);
    }

    #[tokio::test]
    async fn blocks_never_exceed_one_chunk_and_resume_at_the_offset() {
        let count = Counter::default();
        let mut seen = vec![];
        let mut blocks = Blocks::new(&count, 5, CHUNK as u64 * 2 + 7);
        while let Some((at, max)) = blocks.next().await {
            seen.push((at, max));
            blocks.commit(max, async { Ok(()) }).await.unwrap();
        }
        let chunk = CHUNK as u64;
        assert_eq!(seen, [(5, CHUNK), (5 + chunk, CHUNK), (5 + 2 * chunk, 2)]);
        assert_eq!(count.done(), chunk * 2 + 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_write_fails_after_the_idle_limit() {
        let count = Counter::default();
        let mut blocks = Blocks::new(&count, 0, 1);
        blocks.next().await.unwrap();
        let stalled = blocks.commit(1, std::future::pending()).await;
        assert_eq!(stalled.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(count.done(), 0);
    }
}
