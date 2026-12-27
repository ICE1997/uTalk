//! Read-only metadata shared by the transport, journal and deferred delivery.
//! Open files, stream state and verification remain owned by the engine.
use crate::folder::FolderManifest;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, net::SocketAddrV4 as Addr, path::PathBuf, time::SystemTime};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSnapshot {
    pub path: PathBuf,
    pub size: u64,
    pub items: Option<usize>,
    pub modified: SystemTime,
    pub digest: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct GroupPlan {
    pub snapshot: FileSnapshot,
    pub tree: Option<FolderManifest>,
    pub addresses: HashMap<String, Addr>,
}

#[derive(Debug)]
pub struct GroupTarget {
    pub uid: String,
    pub room: String,
    pub author: String,
    pub post: String,
    pub member: String,
    pub addr: Option<Addr>,
    pub individual: bool,
    pub repeated: bool,
    pub document: Option<String>,
    pub auto_until: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GroupShare;

    #[test]
    fn legacy_share_ignores_local_manifest_and_pinned_endpoints() {
        let mut share: GroupShare =
            serde_json::from_str(r#"{"room":"test","member":"peer","post":"entry","ticket":null}"#)
                .unwrap();
        let visible = serde_json::to_value(&share).unwrap();
        share.plan = Some(Box::new(GroupPlan {
            snapshot: FileSnapshot {
                path: "private".into(),
                size: 1,
                items: None,
                modified: SystemTime::UNIX_EPOCH,
                digest: [42; 32],
            },
            addresses: HashMap::from([("peer".into(), "192.0.2.4:2425".parse().unwrap())]),
            tree: None,
        }));
        let data = serde_json::to_value(&share).unwrap();
        assert_eq!(data, visible);
        assert!(
            serde_json::from_value::<GroupShare>(data)
                .unwrap()
                .plan
                .is_none()
        );
    }
}
