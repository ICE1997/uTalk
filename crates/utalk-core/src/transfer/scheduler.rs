//! 上传和已接收的下载共用有限的 TCP 并发名额。排队期间不启动任务。
use super::{Job, Pool, Stage};
use crate::{Engine, Error, Event, Result, TransferLimits};
use std::collections::VecDeque;
use tokio::time::Instant;

fn promote_uid<T>(queue: &mut VecDeque<(String, T)>, uid: &str) -> bool {
    let Some(index) = queue.iter().position(|(key, _)| key == uid) else {
        return false;
    };
    queue.make_contiguous()[..=index].rotate_right(1);
    true
}

impl Pool {
    /// 两端同时发文件时，若所有名额都在等待对方上传，就会互相等待。
    /// 本端尚无上传在运行且已经发出邀请时，为对方接下来的拉取预留最后一个名额。
    fn needs_upload_slot(&self) -> bool {
        self.active
            .values()
            .any(|active| active.item.outgoing && active.item.stage == Stage::Waiting)
            && !self
                .active
                .values()
                .any(|active| active.item.outgoing && active.task.is_some())
    }

    fn next_ready(&self, free_slots: usize) -> Option<usize> {
        if self.ready.is_empty() || free_slots == 0 {
            return None;
        }
        // 上传已持有对方打开的 TCP 连接，应优先处理。相同方向保留原排队次序。
        if let Some(upload) = self
            .ready
            .iter()
            .position(|(uid, _)| self.active[uid].item.outgoing)
        {
            return Some(upload);
        }
        if free_slots == 1 && self.needs_upload_slot() {
            return None;
        }
        Some(0)
    }

    fn start_ready(&mut self, emit: impl Fn(Event)) {
        if self.ready.is_empty() {
            return;
        }
        let parallel = usize::from(self.limits.parallel);
        let mut running = self
            .active
            .values()
            .filter(|active| active.task.is_some())
            .count();
        // 下调上限后允许现有传输完成，直到再次有可用名额才启动新任务。
        while let Some(index) = self.next_ready(parallel.saturating_sub(running)) {
            let (uid, job) = self.ready.remove(index).expect("selected a ready task");
            let active = self
                .active
                .get_mut(&uid)
                .expect("queued transfer is active");
            active.item.stage = Stage::Transferring;
            active.sample = active.item.done.saturating_sub(active.count.resumed());
            active.since = Instant::now();
            active.running = Some(active.since);
            active.task = Some(self.jobs.spawn(job));
            emit(Event::Transfer {
                item: active.item.clone(),
            });
            running += 1;
        }
    }
}

impl Engine {
    pub(super) fn schedule(&mut self) {
        self.pool.start_ready(&self.emit);
    }

    pub(super) fn enqueue(&mut self, uid: String, job: impl Future<Output = Job> + Send + 'static) {
        self.pool.ready.push_back((uid.clone(), Box::pin(job)));
        self.schedule();
        let active = self.pool.active.get_mut(&uid).unwrap();
        if active.task.is_none() {
            active.item.stage = Stage::Queued;
            (self.emit)(Event::Transfer {
                item: active.item.clone(),
            });
        }
    }

    pub(crate) fn configure_transfers(&mut self, limits: TransferLimits) -> Result<()> {
        limits.validate().map_err(Error::Room)?;
        self.pool.bandwidth.upload.set(limits.upload_kib);
        self.pool.bandwidth.download.set(limits.download_kib);
        self.pool.limits = limits;
        self.schedule();
        if self.discovery.card.active_send != limits.active_send {
            // Classic peers learn the change from a 1003 card update.
            self.set_card(self.discovery.card.clone())?;
        }
        Ok(())
    }

    pub(crate) fn tune(
        &mut self,
        uid: &str,
        rate_kib: Option<u32>,
        move_to_front: bool,
    ) -> Result<()> {
        if rate_kib.is_some_and(|limit| !matches!(limit, 0 | 64..=1048576)) {
            return Err(Error::Room("单项限速须为 0 或 64 至 1048576 KiB/s"));
        }
        let active = self.pool.active.get_mut(uid).ok_or(Error::Inactive)?;
        if move_to_front
            && !(promote_uid(&mut self.pool.ready, uid) || promote_uid(&mut self.pool.offers, uid))
        {
            return Err(Error::Room("该任务已离开排队列表"));
        }
        if let Some(rate_kib) = rate_kib {
            active.count.limit(rate_kib);
            active.item.rate_kib = rate_kib;
            (self.emit)(Event::Transfer {
                item: active.item.clone(),
            });
        }
        Ok(())
    }

    pub(crate) fn pause_file(&mut self, uid: &str, paused: bool) -> Result<()> {
        let active = self.pool.active.get_mut(uid).ok_or(Error::Inactive)?;
        if active.item.stage != Stage::Transferring || active.task.is_none() {
            return Err(Error::Inactive);
        }
        if active.item.paused == paused {
            return Ok(());
        }
        active.update_duration();
        active.running = (!paused).then(Instant::now);
        active.count.pause(paused);
        active.item.paused = paused;
        active.item.bps = 0;
        active.item.done = active.count.done();
        active.sample = active.item.done.saturating_sub(active.count.resumed());
        active.since = Instant::now();
        (self.emit)(Event::Transfer {
            item: active.item.clone(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Pool, Stage, promote_uid};
    use crate::Addr;
    use std::{collections::VecDeque, future::pending, net::Ipv4Addr};
    use utalk_protocol::FileMeta;
    use uuid::Uuid;

    fn invite(pool: &mut Pool, packet: u64) -> String {
        let file = FileMeta {
            id: 1,
            name: "test.txt".into(),
            size: 1,
            modified: 0,
            image: false,
        };
        pool.register_invitation(
            Uuid::new_v4(),
            Addr::new(Ipv4Addr::LOCALHOST, 4000),
            packet,
            file,
            None,
            None,
        )
        .uid
    }

    fn queue(pool: &mut Pool, uid: &str) {
        pool.active.get_mut(uid).unwrap().item.stage = Stage::Queued;
        pool.ready.push_back((uid.into(), Box::pin(pending())));
    }

    #[test]
    fn priority_is_stable_within_the_runnable_queue() {
        let mut queue = VecDeque::from([("a".into(), 1), ("b".into(), 2), ("c".into(), 3)]);
        assert!(!promote_uid(&mut queue, "missing"));
        assert!(promote_uid(&mut queue, "c"));
        assert_eq!(
            queue.into_iter().map(|entry| entry.1).collect::<Vec<_>>(),
            [3, 1, 2]
        );
    }

    #[tokio::test]
    async fn waiting_upload_reserves_the_last_slot_until_a_pull_arrives() {
        let mut pool = Pool::default();
        pool.limits.parallel = 2;
        let upload = invite(&mut pool, 1);
        pool.active.get_mut(&upload).unwrap().item.outgoing = true;
        let first = invite(&mut pool, 2);
        let second = invite(&mut pool, 3);
        queue(&mut pool, &first);
        queue(&mut pool, &second);
        pool.start_ready(|_| {});
        assert_eq!(pool.jobs.len(), 1);
        assert_eq!(pool.active[&first].item.stage, Stage::Transferring);
        assert_eq!(pool.active[&second].item.stage, Stage::Queued);

        queue(&mut pool, &upload);
        pool.start_ready(|_| {});
        assert_eq!(pool.jobs.len(), 2);
        assert_eq!(pool.active[&upload].item.stage, Stage::Transferring);
        assert_eq!(pool.active[&second].item.stage, Stage::Queued);

        pool.limits.parallel = 1;
        pool.start_ready(|_| {});
        assert_eq!(pool.jobs.len(), 2);
        assert_eq!(pool.ready.len(), 1);
    }

    #[tokio::test]
    async fn active_upload_allows_the_last_slot_to_run_a_download() {
        let mut pool = Pool::default();
        pool.limits.parallel = 2;
        let waiting = invite(&mut pool, 1);
        let uploading = invite(&mut pool, 2);
        for uid in [&waiting, &uploading] {
            pool.active.get_mut(uid).unwrap().item.outgoing = true;
        }
        let download = invite(&mut pool, 3);
        queue(&mut pool, &uploading);
        queue(&mut pool, &download);
        pool.start_ready(|_| {});
        assert_eq!(pool.jobs.len(), 2);
        assert_eq!(pool.active[&download].item.stage, Stage::Transferring);
        assert_eq!(pool.active[&waiting].item.stage, Stage::Waiting);
    }
}
