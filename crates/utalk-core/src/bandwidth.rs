//! Per-session budgets shared by all workers in a direction. The lock covers
//! one payload at a time, so a large transfer cannot reserve future bandwidth.
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{Mutex, watch},
    time::{Instant, sleep_until},
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransferLimits {
    pub parallel: u8,
    pub upload_kib: u32,
    pub download_kib: u32,
}

impl Default for TransferLimits {
    fn default() -> Self {
        Self {
            parallel: 3,
            upload_kib: 0,
            download_kib: 0,
        }
    }
}

impl TransferLimits {
    pub fn validate(self) -> crate::Result<()> {
        // Leave a slot for the opposite direction when both sides have
        // outstanding invitations. Very low rates risk remote TCP timeouts.
        if !(2..=8).contains(&self.parallel)
            || [self.upload_kib, self.download_kib]
                .iter()
                .any(|v| !matches!(v, 0 | 64..=1048576))
        {
            return Err(crate::Error::Room(
                "并发数须为 2 至 8，限速须为 0 或 64 至 1048576 KiB/s",
            ));
        }
        Ok(())
    }
}

pub(crate) struct Budget {
    rate: watch::Sender<u32>,
    next: Mutex<Instant>,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            rate: watch::channel(0).0,
            next: Mutex::new(Instant::now()),
        }
    }
}
impl Budget {
    pub fn set(&self, kib: u32) {
        self.rate.send_if_modified(|old| {
            if *old == kib {
                return false;
            }
            *old = kib;
            true
        });
    }
    pub async fn wait(&self, bytes: usize) {
        if *self.rate.borrow() == 0 {
            return;
        }
        let mut next = self.next.lock().await;
        let mut rate = self.rate.subscribe();
        loop {
            let kib = *rate.borrow_and_update();
            if kib == 0 {
                return;
            }
            let duration = Duration::from_secs_f64(bytes as f64 / (kib as f64 * 1024.0));
            let now = Instant::now();
            // Keep timer jitter over adjacent chunks from accumulating. Idle
            // time cannot buy an unbounded burst on the next transfer.
            let start = if now.saturating_duration_since(*next) > Duration::from_millis(10) {
                now
            } else {
                *next
            };
            let due = start + duration;
            if due <= now {
                *next = due;
                return;
            }
            tokio::select! {
                _ = sleep_until(due) => { *next=due; return; },
                _ = rate.changed() => { *next=Instant::now(); }
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Bandwidth {
    pub upload: Arc<Budget>,
    pub download: Arc<Budget>,
}
impl Bandwidth {
    pub fn select(&self, outgoing: bool) -> Arc<Budget> {
        if outgoing {
            self.upload.clone()
        } else {
            self.download.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn workers_share_one_budget_but_opposite_directions_are_independent() {
        let b = Bandwidth::default();
        b.upload.set(64);
        b.download.set(64);
        let start = Instant::now();
        tokio::join!(
            b.upload.wait(32768),
            b.upload.wait(32768),
            b.download.wait(32768)
        );
        assert!((1000..=1005).contains(&start.elapsed().as_millis()));
        let upload = b.select(true);
        let work = tokio::spawn(async move { upload.wait(65536).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!work.is_finished());
        b.upload.set(0);
        work.await.unwrap();
        assert!(start.elapsed() < Duration::from_millis(1200));
    }
    #[test]
    fn limits_reject_out_of_range_rates_and_worker_counts() {
        for (parallel, upload_kib, download_kib) in
            [(1, 0, 0), (9, 0, 0), (3, 1, 0), (3, 0, 1048577)]
        {
            assert!(
                TransferLimits {
                    parallel,
                    upload_kib,
                    download_kib
                }
                .validate()
                .is_err()
            );
        }
        TransferLimits::default().validate().unwrap();
    }
}
