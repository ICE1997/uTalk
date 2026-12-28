//! A fixed number of workers, one in-flight job per key. The inbox contains
//! wakeups, never the bodies or file contents stored by the journal.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::Hash,
    sync::{Arc, Mutex, Weak},
};
use tokio::{
    sync::{Mutex as Gate, Notify, OwnedMutexGuard},
    task::JoinHandle,
};

// Manual retries and recalls also run outside the worker pool. Keep their
// handoffs ordered with automatic scans, without serializing unrelated rooms.
// The index lock is never held across an await.
#[derive(Hash, PartialEq, Eq)]
pub(crate) enum Handoff {
    Direct(String),
    Room(String),
    Post(i64),
}
type Gates = HashMap<Handoff, Weak<Gate<()>>>;

/// The handoff locks of one profile. Every path that hands work for a thread
/// or post to the engine takes the same lock, in or outside a session, so the
/// application keeps one for its lifetime and passes it to each session.
#[derive(Clone, Default)]
pub struct Handoffs(Arc<Mutex<Gates>>);

impl Handoffs {
    pub(crate) async fn lock(&self, handoff: Handoff) -> OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self.0.lock().unwrap();
            gates.retain(|_, g| g.strong_count() != 0);
            if let Some(g) = gates.get(&handoff).and_then(Weak::upgrade) {
                g
            } else {
                let g = Arc::new(Gate::new(()));
                gates.insert(handoff, Arc::downgrade(&g));
                g
            }
        };
        gate.lock_owned().await
    }

    /// Serialize desktop and MCP submissions and queue dispatch for one
    /// conversation. Do not hold the connection mutex while waiting for a turn.
    pub async fn direct(&self, key: &str) -> OwnedMutexGuard<()> {
        self.lock(Handoff::Direct(key.to_owned())).await
    }
}

struct State<K, V> {
    pending: HashMap<K, V>,
    ready: VecDeque<K>,
    active: HashSet<K>,
    closed: bool,
}

struct Inbox<K, V> {
    state: Mutex<State<K, V>>,
    wake: Notify,
    #[cfg(test)]
    idle: Notify,
}

pub(crate) struct Queue<K, V> {
    inbox: Arc<Inbox<K, V>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl<K, V> Queue<K, V>
where
    K: Hash + Eq + Clone + Send + 'static,
    V: Send + 'static,
{
    pub fn new<F, Fut>(limit: usize, process: F) -> Self
    where
        F: Fn(K, V) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        assert!(limit > 0);
        let inbox = Arc::new(Inbox::<K, V> {
            state: Mutex::new(State {
                pending: HashMap::new(),
                ready: VecDeque::new(),
                active: HashSet::new(),
                closed: false,
            }),
            wake: Notify::new(),
            #[cfg(test)]
            idle: Notify::new(),
        });
        let process = Arc::new(process);
        let workers = (0..limit)
            .map(|_| {
                let inbox = inbox.clone();
                let process = process.clone();
                tokio::spawn(async move {
                    while let Some((key, job)) = inbox.take().await {
                        process(key.clone(), job).await;
                        inbox.complete(key);
                    }
                })
            })
            .collect();
        Self {
            inbox,
            workers: Mutex::new(workers),
        }
    }

    // A new request arriving during a scan always gets a subsequent pass.
    // Mutating pending and active under one lock closes the last-wakeup race.
    pub fn push(&self, key: K, update: impl FnOnce(Option<V>) -> V) {
        let mut state = self.inbox.state.lock().unwrap();
        if state.closed {
            return;
        }
        let previous = state.pending.remove(&key);
        let enqueue = previous.is_none() && !state.active.contains(&key);
        if enqueue {
            state.ready.push_back(key.clone());
        }
        state.pending.insert(key, update(previous));
        drop(state);
        if enqueue {
            self.inbox.wake.notify_one();
        }
    }

    pub fn close(&self) {
        self.inbox.close();
    }

    #[cfg(test)]
    pub async fn idle(&self) {
        loop {
            let waiting = self.inbox.idle.notified();
            {
                let state = self.inbox.state.lock().unwrap();
                if state.active.is_empty() && state.pending.is_empty() {
                    return;
                }
            }
            waiting.await;
        }
    }

    pub async fn join(&self) {
        self.close();
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        for worker in workers {
            if let Err(error) = worker.await {
                eprintln!("uTalk delivery worker failed: {error}");
            }
        }
    }
}
impl<K, V> Drop for Queue<K, V> {
    fn drop(&mut self) {
        self.inbox.close();
    }
}

impl<K, V> Inbox<K, V> {
    fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.wake.notify_waiters();
    }
}

impl<K: Clone + Eq + Hash, V> Inbox<K, V> {
    async fn take(&self) -> Option<(K, V)> {
        loop {
            let waiting = self.wake.notified();
            {
                let mut state = self.state.lock().unwrap();
                if let Some(key) = state.ready.pop_front() {
                    state.active.insert(key.clone());
                    let job = state
                        .pending
                        .remove(&key)
                        .expect("ready key has pending work");
                    if !state.ready.is_empty() {
                        self.wake.notify_one();
                    }
                    return Some((key, job));
                }
                if state.closed {
                    return None;
                }
            }
            waiting.await;
        }
    }

    fn complete(&self, key: K) {
        let mut state = self.state.lock().unwrap();
        state.active.remove(&key);
        if state.pending.contains_key(&key) {
            state.ready.push_back(key);
            self.wake.notify_one();
        }
        #[cfg(test)]
        self.idle.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::Queue;
    use std::sync::Arc;
    use tokio::{
        sync::{Semaphore, mpsc},
        time::{Duration, timeout},
    };

    #[tokio::test]
    async fn bounded_parallelism_keeps_different_threads_moving_and_never_loses_a_wake() {
        timeout(Duration::from_secs(3), async {
            let gate = Arc::new(Semaphore::new(0));
            let worker_gate = gate.clone();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let queue = Queue::new(2, move |key, version| {
                let gate = worker_gate.clone();
                let tx = tx.clone();
                async move {
                    tx.send((key, version)).unwrap();
                    gate.acquire().await.unwrap().forget();
                }
            });
            queue.push("a", |_| 1);
            assert_eq!(rx.recv().await, Some(("a", 1)));
            for n in 2..=1000 {
                queue.push("a", |_| n);
            }
            queue.push("b", |_| 1);
            queue.push("c", |_| 1);
            assert_eq!(rx.recv().await, Some(("b", 1)));
            assert!(rx.try_recv().is_err());
            gate.add_permits(2);
            let mut rest = [rx.recv().await.unwrap(), rx.recv().await.unwrap()];
            rest.sort();
            assert_eq!(rest, [("a", 1000), ("c", 1)]);
            queue.close();
            queue.push("d", |_| 1);
            gate.add_permits(2);
            queue.join().await;
            assert!(rx.recv().await.is_none());
        })
        .await
        .unwrap();
    }
}
