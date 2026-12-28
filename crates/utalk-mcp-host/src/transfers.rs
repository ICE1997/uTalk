//! Overlay in-flight counters after the history query has authorized the row.
//! The cache does not contain filenames, recipient names, or message text.
use super::{DENIED, Live, STORAGE, Store};
use serde_json::{Value, json};
use utalk_core::Stage;
use utalk_storage::journal::Notice;

pub(super) struct Snapshot {
    key: String,
    stage: Stage,
    done: u64,
    resumed: u64,
    bps: u64,
    paused: bool,
    ack: bool,
}

impl Live {
    pub(super) fn track(&mut self, n: &Notice) {
        match n {
            Notice::Transfer { key, item } => {
                if !matches!(
                    item.stage,
                    Stage::Queued | Stage::Waiting | Stage::Transferring
                ) {
                    self.active_transfers.remove(&item.uid);
                } else if !self.registry.grants.is_empty()
                    && (self.active_transfers.len() < 1024
                        || self.active_transfers.contains_key(&item.uid))
                {
                    if let Some(s) = self.active_transfers.get_mut(&item.uid) {
                        s.stage = item.stage;
                        s.done = item.done;
                        s.resumed = item.resumed;
                        s.paused = item.paused;
                        s.bps = item.bps;
                        s.ack = item.image_acknowledged;
                    } else {
                        self.active_transfers.insert(
                            item.uid.clone(),
                            Snapshot {
                                key: key.clone(),
                                stage: item.stage,
                                done: item.done,
                                resumed: item.resumed,
                                bps: item.bps,
                                paused: item.paused,
                                ack: item.image_acknowledged,
                            },
                        );
                    }
                }
            }
            Notice::Revised { message, .. } => {
                if let Some(info) = message.details.as_deref() {
                    for d in &info.deliveries {
                        if let Some(uid) = &d.uid
                            && (message.recalled
                                || !matches!(d.status.as_str(), "queued" | "pending"))
                        {
                            self.active_transfers.remove(uid);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
impl Store {
    pub(super) async fn current_transfer(
        &self,
        key: &str,
        id: i64,
        data: &mut Value,
    ) -> Result<(), String> {
        let m = self.db.get_message(key, id).await.map_err(|_| STORAGE)?;
        if m.recalled {
            return Err(DENIED.into());
        }
        let transfer = m.transfer.ok_or(STORAGE)?;
        let live = self.live.lock().unwrap();
        let lookup = |uid: &str| live.active_transfers.get(uid).filter(|s| s.key == key);
        if data.get("recipients").is_some() {
            if let Some(details) = m.details {
                let mut running = 0;
                let mut bps = 0u64;
                for d in &details.deliveries {
                    if let Some(s) = d.uid.as_deref().and_then(lookup)
                        && s.stage == Stage::Transferring
                    {
                        running += 1;
                        bps = bps.saturating_add(s.bps);
                    }
                }
                data["transferring"] = json!(running);
                data["bps"] = json!(bps);
                if running > 0 {
                    data["status"] = json!("active")
                }
            }
        } else if let Some(s) = lookup(&transfer.uid) {
            data["stage"] = json!(s.stage);
            data["done"] = json!(s.done);
            data["resumed"] = json!(s.resumed);
            data["paused"] = json!(s.paused);
            data["bps"] = json!(s.bps);
            if s.stage == Stage::Transferring {
                data["status"] = json!("active");
            }
            if transfer.file.image && transfer.outgoing {
                data["image_acknowledged"] = json!(s.ack);
                if s.ack && s.stage == Stage::Waiting && s.done == 0 {
                    data["status"] = json!("sent");
                }
            }
        }
        Ok(())
    }
}
