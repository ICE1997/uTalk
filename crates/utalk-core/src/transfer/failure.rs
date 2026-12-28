//! 传输错误先分类再生成提示。群回执和重试逻辑都不能解析提示文字。
use std::io;
use utalk_domain::TransferFailure;

/// 保留旧客户端显示的各类提示，同时为流式 I/O 提供可识别的错误来源。
#[derive(Debug, thiserror::Error)]
pub(crate) enum SourceChange {
    #[error("发送文件已变化")]
    File,
    #[error("发送文件夹已变化")]
    Folder,
    #[error("发送文件已更改")]
    Revision,
}

/// The peer closed a Classic download before answering the request.
pub(super) fn refused(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|cause| cause.is::<crate::classic::streams::Refused>())
}

pub(super) fn classify(error: &io::Error) -> TransferFailure {
    if error
        .get_ref()
        .is_some_and(|cause| cause.is::<SourceChange>())
    {
        return TransferFailure::SourceChanged;
    }
    // The text names the refusal. Never report it as a broken connection.
    if refused(error) {
        return TransferFailure::Other;
    }
    match error.kind() {
        io::ErrorKind::StorageFull => TransferFailure::StorageFull,
        io::ErrorKind::PermissionDenied => TransferFailure::PermissionDenied,
        io::ErrorKind::NotFound => TransferFailure::NotFound,
        io::ErrorKind::TimedOut => TransferFailure::TimedOut,
        _ if crate::net_errors::is_disconnect(error) => TransferFailure::Disconnected,
        _ => TransferFailure::Other,
    }
}

/// Who can start a failed transfer again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Recovery {
    /// Retried from this side later (an upload or a group share).
    Wait,
    /// A receiver without a retry of its own: the sender must send it again.
    Resend,
    /// A 内网通 image the card can receive again by itself.
    Receive,
}

pub(super) fn display_message(
    failure: TransferFailure,
    error: &io::Error,
    recovery: Recovery,
) -> String {
    match failure {
        TransferFailure::StorageFull => "磁盘空间不足，请释放空间或更换接收目录后重试".into(),
        TransferFailure::PermissionDenied => "无法读写文件，请检查权限或文件占用".into(),
        TransferFailure::NotFound => "文件或目录不存在，请核对原路径".into(),
        TransferFailure::Disconnected if crate::net_errors::local_network_blocked(error) => {
            "无法连接对方。如果对方在线，请在“系统设置 → 隐私与安全性 → 本地网络”中允许 uTalk，然后重试"
                .into()
        }
        TransferFailure::Disconnected if recovery == Recovery::Receive => "连接已中断".into(),
        TransferFailure::Disconnected if recovery == Recovery::Resend => {
            "连接已中断，请让对方重新发送".into()
        }
        TransferFailure::Disconnected => "连接已中断，请等待对方上线后重试".into(),
        TransferFailure::TimedOut => "传输超时，请检查网络和限速设置".into(),
        TransferFailure::Unavailable => "对方已无法提供，请让对方重新发送".into(),
        TransferFailure::SourceChanged | TransferFailure::Other => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Recovery, SourceChange, TransferFailure, classify, display_message};
    use std::io;

    #[test]
    fn only_a_typed_source_change_reports_a_changed_upload() {
        for cause in [
            SourceChange::File,
            SourceChange::Folder,
            SourceChange::Revision,
        ] {
            let error = io::Error::other(cause);
            assert_eq!(classify(&error), TransferFailure::SourceChanged);
            // 相同文字无法证明是文件内容变更。
            assert_eq!(
                classify(&io::Error::other(error.to_string())),
                TransferFailure::Other
            );
        }
    }

    #[test]
    fn a_receiver_without_retry_asks_for_a_resend() {
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        let text = display_message(TransferFailure::Disconnected, &reset, Recovery::Resend);
        assert_eq!(text, "连接已中断，请让对方重新发送");
        // A card that can receive the image again offers the action instead.
        let text = display_message(TransferFailure::Disconnected, &reset, Recovery::Receive);
        assert_eq!(text, "连接已中断");
    }

    #[test]
    fn macos_host_down_is_a_retryable_disconnect() {
        #[cfg(target_os = "macos")]
        let error = io::Error::from_raw_os_error(64); // EHOSTDOWN
        #[cfg(not(target_os = "macos"))]
        let error = io::Error::from(io::ErrorKind::NetworkDown);
        assert_eq!(classify(&error), TransferFailure::Disconnected);
    }

    #[test]
    fn a_refused_classic_request_is_not_reported_as_a_disconnect() {
        use crate::classic::streams::Refused;
        let error = io::Error::new(io::ErrorKind::ConnectionRefused, Refused::Image);
        let failure = classify(&error);
        assert_eq!(failure, TransferFailure::Other);
        let message = display_message(failure, &error, Recovery::Wait);
        assert!(message.contains("对方拒绝了下载请求"), "{message}");
        // A reset in the middle of a transfer is still a disconnect.
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        assert_eq!(classify(&reset), TransferFailure::Disconnected);
        assert!(
            display_message(TransferFailure::Disconnected, &reset, Recovery::Wait)
                .contains("连接已中断")
        );
    }

    #[test]
    fn report_local_storage_failures() {
        for (kind, expected, message) in [
            (
                io::ErrorKind::StorageFull,
                TransferFailure::StorageFull,
                "磁盘空间不足",
            ),
            (
                io::ErrorKind::PermissionDenied,
                TransferFailure::PermissionDenied,
                "权限",
            ),
        ] {
            let error = io::Error::from(kind);
            assert_eq!(classify(&error), expected);
            assert!(display_message(expected, &error, Recovery::Wait).contains(message));
        }
    }

    #[test]
    fn unreachable_peer_points_to_local_network_access_on_macos() {
        let error = io::Error::from(io::ErrorKind::HostUnreachable);
        let failure = classify(&error);
        assert_eq!(failure, TransferFailure::Disconnected);
        let text = display_message(failure, &error, Recovery::Wait);
        assert_eq!(
            cfg!(target_os = "macos"),
            text.contains("本地网络"),
            "{text}"
        );
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        assert!(!display_message(classify(&reset), &reset, Recovery::Wait).contains("本地网络"));
    }
}
