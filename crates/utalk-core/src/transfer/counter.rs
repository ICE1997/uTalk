//! Shared progress, pacing, pause and interruption state for one stream.
use crate::{bandwidth, resume};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Default)]
pub(crate) struct Counter {
    totals: Arc<Totals>,
    pub budget: Option<Arc<bandwidth::Budget>>,
    pub source: Option<resume::Source>,
    pub image_limit: Option<u64>,
}
#[derive(Default)]
struct Totals {
    individual: std::sync::OnceLock<bandwidth::Budget>,
    interrupt: tokio::sync::Notify,
    pause: std::sync::OnceLock<tokio::sync::watch::Sender<bool>>,
    items: AtomicU64,
    items_done: AtomicU64,
    transferred: AtomicU64,
    resumed: AtomicU64,
    retained: AtomicU64,
}

impl Counter {
    pub fn limited(budget: Arc<bandwidth::Budget>) -> Self {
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
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn per_transfer_ceiling_combines_with_session_without_double_waiting() {
        let b = bandwidth::Bandwidth::default();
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
}
