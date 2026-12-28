#[derive(Clone, Default)]
pub struct OwnCard {
    pub signature: String,
    pub status: u8,
    pub image: Option<(u64, [u8; 16], std::sync::Arc<Vec<u8>>)>,
    /// Advertised as `ACTIVE_SEND` (内网通「允许对方主动发送」).
    pub active_send: bool,
}
