//! 群投递的状态规则。进度、成员终态和整条消息的状态分开计算。
use utalk_domain::{
    Stage, Transfer, TransferFailure,
    rooms::{Delivery, TransferSummary},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberStatus {
    Queued,
    Offline,
    Changed,
    Pending,
    Sent,
    Delivered,
    Interrupted,
    Rejected,
    Cancelled,
    Failed,
}

impl MemberStatus {
    /// 经典版可以直接显示缓存中的图片。没有 TCP 下载时，只能确认已发出。
    pub(crate) fn from_transfer(item: &Transfer) -> Option<Self> {
        if item.interrupted && item.group_share.as_ref().is_some_and(|share| share.durable) {
            return Some(Self::Interrupted);
        }
        match item.stage {
            Stage::Completed => Some(Self::Delivered),
            Stage::Expired | Stage::Cancelled if item.image_sent_without_download() => {
                Some(Self::Sent)
            }
            Stage::Cancelled => Some(Self::Cancelled),
            Stage::Rejected => Some(Self::Rejected),
            Stage::Expired | Stage::Failed => Some(Self::Failed),
            Stage::Queued | Stage::Waiting | Stage::Transferring => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Offline => "offline",
            Self::Changed => "changed",
            Self::Pending => "pending",
            Self::Sent => "sent",
            Self::Delivered => "delivered",
            Self::Interrupted => "interrupted",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    /// 摘要只允许写入本地提示，不能把原始路径、协议报文或系统错误写到群卡片中。
    fn summary_reason(self, item: &Transfer) -> Option<&'static str> {
        match self {
            Self::Interrupted => Some("连接中断，等待重新邀请"),
            Self::Failed if item.stage == Stage::Expired => Some("对方未在有效期内接收"),
            Self::Failed if item.failure == Some(TransferFailure::SourceChanged) => {
                Some("发送源已变化，请重新选择")
            }
            Self::Failed => Some("传输失败，请检查连接与源文件"),
            _ => None,
        }
    }

    fn summary(self, item: &Transfer) -> Option<TransferSummary> {
        let reason = self.summary_reason(item);
        if item.elapsed_ms == 0 && reason.is_none() {
            return None;
        }
        Some(TransferSummary {
            reason: reason.map(str::to_owned),
            done: item.done,
            resumed: item.resumed,
            elapsed_ms: item.elapsed_ms,
            repeated: item
                .group_share
                .as_ref()
                .is_some_and(|share| share.repeated),
        })
    }

    /// 成员退群后文字任务已经撤销。即使旧连接随后超时，也不能再出现补发入口。
    pub(super) fn apply(self, delivery: &mut Delivery, item: Option<&Transfer>) -> bool {
        if delivery.uid.is_none() && delivery.status == "cancelled" {
            return false;
        }
        delivery.status = self.as_str().into();
        if let Some(share) = item.and_then(|transfer| transfer.group_share.as_deref()) {
            delivery.individual = share.ticket.is_none();
        }
        delivery.summary = item.and_then(|transfer| self.summary(transfer));
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GroupStatus {
    Pending,
    Delivered,
    Sent,
    Timeout,
}

impl GroupStatus {
    /// 只要还有成员在排队就保留等待状态。所有成员都有回执才能标为已送达。
    pub(super) fn aggregate(recipients: &[Delivery]) -> Self {
        let mut state = Self::Delivered;
        for delivery in recipients {
            match delivery.status.as_str() {
                "pending" | "queued" => return Self::Pending,
                "delivered" => {}
                "sent" if state == Self::Delivered => state = Self::Sent,
                "sent" => {}
                _ => state = Self::Timeout,
            }
        }
        state
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Delivered => "delivered",
            Self::Sent => "sent",
            Self::Timeout => "timeout",
        }
    }

    /// 旧 messages 表只允许三种状态。成员明细仍保留 sent，读取时可恢复。
    pub(super) fn legacy_column(self) -> &'static str {
        match self {
            Self::Sent => "delivered",
            other => other.as_str(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GroupStatus, MemberStatus};
    use utalk_domain::{
        Transfer, TransferFailure,
        rooms::{Delivery, Member},
    };

    fn member(status: &str) -> Delivery {
        Delivery {
            member: Member {
                id: "one".into(),
                nick: "One".into(),
                joined: true,
            },
            status: status.into(),
            summary: None,
            individual: false,
            uid: None,
            route: None,
        }
    }

    #[test]
    fn aggregate_is_independent_of_member_order_and_preserves_legacy_status() {
        for (first, second, expected) in [
            ("failed", "queued", GroupStatus::Pending),
            ("pending", "delivered", GroupStatus::Pending),
            ("delivered", "delivered", GroupStatus::Delivered),
            ("sent", "delivered", GroupStatus::Sent),
            ("sent", "sent", GroupStatus::Sent),
            ("sent", "failed", GroupStatus::Timeout),
            ("cancelled", "delivered", GroupStatus::Timeout),
        ] {
            assert_eq!(
                GroupStatus::aggregate(&[member(first), member(second)]),
                expected
            );
            assert_eq!(
                GroupStatus::aggregate(&[member(second), member(first)]),
                expected
            );
        }
        assert_eq!(GroupStatus::Sent.legacy_column(), "delivered");
        assert_eq!(GroupStatus::Sent.as_str(), "sent");
    }

    #[test]
    fn stale_timeout_cannot_reopen_revoked_text() {
        let mut delivery = member("cancelled");
        assert!(!MemberStatus::Failed.apply(&mut delivery, None));
        assert_eq!(delivery.status, "cancelled");
    }

    #[test]
    fn transfer_reason_is_independent_of_display_text_and_keeps_the_old_json_shape() {
        let mut item: Transfer = serde_json::from_value(serde_json::json!({
            "uid":"test","addr":"127.0.0.1:2425","packet":1,"outgoing":true,"done":0,
            "file":{"name":"example.txt","size":8,"modified":0,"id":1,"image":false},
            "stage":"failed","detail":"其他内容已变化"
        }))
        .unwrap();
        assert_eq!(item.failure, None);
        assert_eq!(
            MemberStatus::Failed.summary_reason(&item),
            Some("传输失败，请检查连接与源文件")
        );
        item.detail = Some("new wording".into());
        item.failure = Some(TransferFailure::SourceChanged);
        let summary = MemberStatus::Failed.summary(&item).unwrap();
        assert_eq!(summary.reason.as_deref(), Some("发送源已变化，请重新选择"));
        let json = serde_json::to_value(item).unwrap();
        assert!(json.get("failure").is_none());
        assert_eq!(json["detail"], "new wording");
    }
}
