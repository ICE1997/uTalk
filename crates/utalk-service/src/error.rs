//! Preserve the underlying failure until a desktop command or bridge maps it
//! to its public contract. In particular, an MCP retry may redact storage errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Transport(#[from] utalk_core::Error),
    #[error(transparent)]
    Storage(#[from] utalk_storage::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Packet(#[from] std::num::ParseIntError),
    #[error("原消息已撤回")]
    Recalled,
    #[error("原消息已撤回或不可用")]
    Unavailable,
    #[error("原文件已变化，请重新选择")]
    FileChanged,
    #[error("只能撤回两分钟内自己发送的文字、原生图片或原生群附件")]
    RecallDenied,
    #[error("群文字正在提交，请稍后再撤回")]
    Submitting,
    #[error("未创建群文件任务，请核对会话后选择全部失败成员")]
    IncompleteRecipients,
    #[error("任务已取消、过期或正在处理")]
    ClaimLost,
    #[error("连接正在恢复")]
    Reconnecting,
    #[error("网络正在恢复")]
    NetworkRecovering,
    #[error("无法校验选择的项目。{0}")]
    Inspect(#[source] utalk_core::Error),
    #[error("原设备身份或地址已变化")]
    RouteChanged,
    #[error("对方已被屏蔽或设备身份已变化，请重新核对")]
    Blocked,
    #[error("对方已离线")]
    Offline,
    #[error("{0}")]
    Invalid(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;
