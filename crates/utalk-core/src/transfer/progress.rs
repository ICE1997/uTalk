//! 传输进度采样。暂停时间不计入耗时，已续传字节不计入当前速率。
use super::{Active, Stage, TTL};
use crate::{Engine, Event};
use std::time::Duration;
use tokio::time::Instant;

const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);

impl Active {
    pub(super) fn update_duration(&mut self) {
        if let Some(start) = &mut self.running {
            let now = Instant::now();
            let elapsed = now.duration_since(*start).as_millis() as u64;
            self.item.elapsed_ms = self.item.elapsed_ms.saturating_add(elapsed);
            *start += Duration::from_millis(elapsed);
        }
    }

    fn refresh_progress(&mut self, elapsed: Duration) -> bool {
        self.update_duration();
        let done = self.count.done();
        self.item.resumed = self.count.resumed().min(done);
        let previous_bps = self.item.bps;
        if !self.item.paused && self.task.is_some() && elapsed >= SAMPLE_INTERVAL {
            let transferred = done - self.item.resumed;
            let bytes = transferred.saturating_sub(self.sample);
            self.item.bps = (bytes as f64 / elapsed.as_secs_f64()) as u64;
            self.sample = transferred;
            self.since = Instant::now();
        }
        let items = self.count.items();
        let changed = self.item.done != done
            || previous_bps != self.item.bps
            || items != (self.item.items, self.item.items_done);
        (self.item.items, self.item.items_done) = items;
        self.item.done = done;
        changed
    }
}

impl Engine {
    pub(crate) fn progress(&mut self) {
        self.pool
            .replay
            .retain(|active| active.since.elapsed() < TTL);
        let mut expired = Vec::new();
        for active in self.pool.active.values_mut() {
            let elapsed = active.since.elapsed();
            if active.refresh_progress(elapsed) {
                (self.emit)(Event::Transfer {
                    item: active.item.clone(),
                });
            }
            if active.item.stage == Stage::Waiting && elapsed >= TTL {
                expired.push(active.item.uid.clone())
            }
        }
        for uid in expired {
            self.end(&uid, Stage::Expired, None)
        }
    }
}
