//! Transport-independent file metadata and transfer snapshots.
//! The group invitation plan is in-memory only and skipped on serialization.
use crate::GroupPlan;
use serde::{Deserialize, Serialize};
use std::{net::SocketAddrV4 as Addr, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidFileName;
impl std::fmt::Display for InvalidFileName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("文件名不安全、过长或文件大小不受支持")
    }
}
impl std::error::Error for InvalidFileName {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FileMeta {
    pub id: u32,
    pub name: String,
    pub size: u64,
    pub modified: u64,
    pub image: bool,
}

impl FileMeta {
    /// uTalk keeps resume checkpoints in the download folder under this
    /// pattern and trusts them by name: never sent, never received.
    pub fn reserved(name: &str) -> bool {
        let lower = name.to_lowercase();
        lower.starts_with(".utalk-") && lower.ends_with(".part")
    }

    pub fn validate(&self) -> Result<(), InvalidFileName> {
        let name = &self.name;
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix)
            })
        });
        if name.trim().is_empty()
            || Self::reserved(name)
            || name.ends_with([' ', '.'])
            || name.encode_utf16().count() > 240
            || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            || name.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            || device
            || self.size > 9_007_199_254_740_991
        {
            return Err(InvalidFileName);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "TransferStage"))]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Queued,
    Waiting,
    Transferring,
    Completed,
    Cancelled,
    Rejected,
    Failed,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GroupShare {
    #[serde(default)]
    pub durable: bool,
    #[serde(default)]
    pub auto_until: i64,
    #[serde(skip)]
    pub plan: Option<Box<GroupPlan>>,
    #[serde(default)]
    pub repeated: bool,
    pub room: String,
    pub member: String,
    /// Classic 3011 share ID. A locally grouped 1009 invitation has no share ticket.
    pub ticket: Option<String>,
    pub post: String,
    /// Where an interrupted incoming download kept its checkpoint. 继续
    /// receives into it again. Set by the engine, never by the UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional, type = "string"))]
    pub resume_dir: Option<std::path::PathBuf>,
}
/// What a later 重新接收 needs for an incoming 内网通 inline image: the
/// sender's device, its file ID and the image's MD5. The file ID is decimal
/// text because SQLite JSON cannot hold every u64.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct NativeImage {
    pub device: String,
    pub fid: String,
    pub digest: String,
}

impl NativeImage {
    pub fn new(device: &str, fid: u64, digest: [u8; 16]) -> Self {
        Self {
            device: device.to_owned(),
            fid: fid.to_string(),
            digest: digest.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }

    /// The file ID and digest, if both are well formed.
    pub fn parts(&self) -> Option<(u64, [u8; 16])> {
        let fid = self.fid.parse().ok().filter(|&fid| fid > 0)?;
        if self.digest.len() != 32 || !self.digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut digest = [0; 16];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&self.digest[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some((fid, digest))
    }
}

/// 当前传输尝试的错误分类。消息摘要在入库时生成，恢复历史无需重建系统错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferFailure {
    SourceChanged,
    StorageFull,
    PermissionDenied,
    NotFound,
    Disconnected,
    TimedOut,
    /// A retried 内网通 image the sender no longer serves.
    Unavailable,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Transfer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_share: Option<Box<GroupShare>>,
    /// Document UUID for a single Classic group attachment (not a share ticket).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classic_document: Option<String>,
    /// Present only for a direct incoming 内网通 inline image that can be
    /// received again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_image: Option<NativeImage>,
    pub uid: String,
    pub addr: Addr,
    pub packet: u64,
    pub file: FileMeta,
    #[serde(default)]
    pub folder: bool,
    pub outgoing: bool,
    /// 1005 confirms the inline message. A cached image may never be pulled.
    #[serde(default)]
    pub image_acknowledged: bool,
    pub done: u64,
    #[serde(default)]
    pub resumed: u64,
    #[serde(default)]
    pub retained: u64,
    #[serde(default)]
    pub bps: u64,
    #[serde(default)]
    pub rate_kib: u32,
    /// Time spent in a worker, excluding the queue and explicit pauses.
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub interrupted: bool,
    /// 本机已把这次中断交还给待发任务，历史记录不再单独提示重试。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outbox_managed: bool,
    /// 内网通「主动发送」: the sender asked the receiver to take a pending
    /// file or folder without confirmation (1010/1014 OP 2). Set on both
    /// sides while the invitation waits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pushed: bool,
    #[serde(default)]
    pub items: u64,
    #[serde(default)]
    pub items_done: u64,
    pub stage: Stage,
    /// 仅在引擎与日志之间传递。历史 JSON 和桌面事件仍使用原有 detail 字段。
    #[serde(skip)]
    pub failure: Option<TransferFailure>,
    pub detail: Option<String>,
    pub path: Option<PathBuf>,
}

impl Transfer {
    /// Where 继续 receives an interrupted incoming group card again: the
    /// directory holding its checkpoint. The caller checks it still exists.
    pub fn continue_dir(&self) -> Option<&std::path::Path> {
        let dir = self.group_share.as_ref()?.resume_dir.as_deref()?;
        (!self.outgoing
            && self.retained > 0
            && matches!(self.stage, Stage::Failed | Stage::Cancelled)
            && dir.is_absolute())
        .then_some(dir)
    }

    /// Classic clients may display a cached inline image without a TCP pull.
    /// Never infer transferred bytes or a read receipt from this state.
    pub fn image_sent_without_download(&self) -> bool {
        self.outgoing
            && self.file.image
            && self.done == 0
            && (self.image_acknowledged || self.classic_document.is_some())
            && (matches!(self.stage, Stage::Waiting | Stage::Expired)
                || (self.stage == Stage::Cancelled && self.interrupted))
    }
}

#[cfg(test)]
mod tests {
    use super::Transfer;
    use std::path::Path;

    fn card(stage: &str, outgoing: bool, retained: u64, resume: Option<&str>) -> Transfer {
        let mut share = serde_json::json!({
            "room": "r", "member": "m", "ticket": "t", "post": "p"
        });
        if let Some(d) = resume {
            share["resume_dir"] = d.into();
        }
        serde_json::from_value(serde_json::json!({
            "group_share": share,
            "uid": "u",
            "addr": "192.0.2.20:2425",
            "packet": 1,
            "file": {"name": "a.bin", "size": 9000, "id": 0, "image": false, "modified": 0},
            "outgoing": outgoing,
            "done": 0,
            "retained": retained,
            "stage": stage,
            "detail": null,
            "path": null
        }))
        .unwrap()
    }

    // 继续 only for an interrupted incoming card with a recorded directory.
    #[test]
    fn continue_needs_an_interrupted_incoming_card_and_its_directory() {
        let dir = if cfg!(windows) { r"C:\dl" } else { "/dl" };
        let here = Some(Path::new(dir));
        assert_eq!(card("failed", false, 4096, Some(dir)).continue_dir(), here);
        assert_eq!(
            card("cancelled", false, 4096, Some(dir)).continue_dir(),
            here
        );
        for item in [
            card("failed", false, 0, Some(dir)),
            card("failed", true, 4096, Some(dir)),
            card("completed", false, 4096, Some(dir)),
            card("waiting", false, 4096, Some(dir)),
            card("failed", false, 4096, None),
            card("failed", false, 4096, Some("relative")),
        ] {
            assert_eq!(item.continue_dir(), None);
        }
        // Not written when absent, so older records stay as they were.
        let json = serde_json::to_value(card("failed", false, 0, None)).unwrap();
        assert!(json["group_share"].get("resume_dir").is_none());
    }
}
