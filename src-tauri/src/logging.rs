//! A local diagnostic log: connections, transfer stages and failures, engine
//! warnings and panics. No message text, file names or nicknames. The files
//! rotate at 2 MB and the newest five are kept, in the platform log
//! directory (macOS `~/Library/Logs/<identifier>`, Windows
//! `%LOCALAPPDATA%\<identifier>\logs`).
use std::collections::HashMap;
use tauri::{Runtime, plugin::TauriPlugin};
use tauri_plugin_log::{RotationStrategy, Target, TargetKind, TimezoneStrategy};
use utalk_core::{Handle, Stage, Transfer};
use utalk_service::Sink;
use utalk_storage::journal::Notice;

pub fn plugin<R: Runtime>() -> TauriPlugin<R> {
    tauri_plugin_log::Builder::new()
        .clear_targets()
        .target(Target::new(TargetKind::LogDir {
            file_name: Some("utalk".into()),
        }))
        .level(log::LevelFilter::Info)
        // Dependencies stay quiet unless they warn.
        .level_for("tao", log::LevelFilter::Warn)
        .level_for("wry", log::LevelFilter::Warn)
        .level_for("sqlx", log::LevelFilter::Warn)
        .max_file_size(2_000_000)
        .rotation_strategy(RotationStrategy::KeepSome(5))
        .timezone_strategy(TimezoneStrategy::UseLocal)
        .build()
}

/// Panics go to the log as well as stderr.
pub fn panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panic: {info}");
        previous(info);
    }));
}

/// Writes changes, not every progress tick or card refresh.
#[derive(Default)]
pub struct Log {
    /// Online threads and whether their native chat link is up.
    online: HashMap<String, bool>,
    stages: HashMap<String, Stage>,
}

impl Log {
    fn note(&mut self, notice: &Notice) {
        match notice {
            Notice::Online { key, peer }
                if self.online.insert(key.clone(), peer.native_chat) != Some(peer.native_chat) =>
            {
                log::info!(
                    "online {} {} native={} chat={}",
                    short(key),
                    peer.addr,
                    peer.nwt_uid.is_some(),
                    peer.native_chat
                )
            }
            Notice::Offline { key, .. } if self.online.remove(key).is_some() => {
                log::info!("offline {}", short(key))
            }
            Notice::Transfer { key, item } => self.transfer(key, item),
            Notice::Warning { detail } => log::warn!("{detail}"),
            Notice::Receipt {
                key,
                id,
                delivered: false,
                ..
            } => log::warn!("not delivered {} #{id}", short(key)),
            _ => {}
        }
    }

    fn transfer(&mut self, key: &str, item: &Transfer) {
        if self.stages.get(&item.uid) == Some(&item.stage) {
            return;
        }
        self.stages.insert(item.uid.clone(), item.stage);
        let line = format!(
            "transfer {} {} {} {}{}{} {:?} {}/{} bytes",
            short(&item.uid),
            short(key),
            item.addr,
            if item.outgoing { "send" } else { "receive" },
            if item.folder { " folder" } else { "" },
            if item.pushed { " pushed" } else { "" },
            item.stage,
            item.done,
            item.file.size,
        );
        match item.stage {
            Stage::Failed | Stage::Expired => log::warn!(
                "{line} {:?} {}",
                item.failure,
                item.detail.as_deref().unwrap_or("")
            ),
            Stage::Completed | Stage::Cancelled | Stage::Rejected => {
                log::info!("{line}");
                self.stages.remove(&item.uid);
            }
            _ => log::info!("{line}"),
        }
    }
}

impl Sink for Log {
    fn started(&mut self, _handle: &Handle) {
        log::info!("engine started");
    }

    async fn publish(&mut self, notice: &Notice) {
        self.note(notice);
    }

    fn stopped(&mut self) {
        log::info!("engine stopped");
        self.online.clear();
        self.stages.clear();
    }
}

/// Enough of a thread key or transfer id to match lines up.
fn short(id: &str) -> &str {
    let end = id.char_indices().nth(24).map_or(id.len(), |(i, _)| i);
    &id[..end]
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn short_ids_stay_on_char_boundaries() {
        assert_eq!(short("abc"), "abc");
        assert_eq!(short(&"字".repeat(30)).chars().count(), 24);
    }
}
