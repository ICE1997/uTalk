//! 文字、附件、MCP 分别使用独立身份前缀，避免旧客户端误认领任务。
use crate::{Error, Result, journal};
use utalk_domain::{Client, Peer};

fn identity(peer: &Peer) -> Option<String> {
    if peer.changed {
        return None;
    }
    if let Some(fp) = peer.fingerprint.as_deref().filter(|s| !s.is_empty()) {
        return Some(format!("secure:{fp}"));
    }
    let uid = peer.nwt_uid.as_deref()?;
    if peer.client != Client::Nwt || uid.len() != 32 || !uid.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some(format!("classic:{}:{uid}", peer.addr))
}

pub(super) fn text_identity(key: &str, peer: &Peer) -> Result<Option<String>> {
    if key == journal::ECHO_KEY {
        // The local echo service gets a new port on each connection.
        // The desktop additionally checks the installation's own bot key.
        if !peer.addr.ip().is_loopback() || peer.fingerprint.is_none() || peer.native_chat {
            return Ok(None);
        }
    } else if key.starts_with("room:") || key.len() > 512 || journal::peer_key(peer)? != key {
        return Ok(None);
    }
    Ok(identity(peer))
}

pub(super) fn text_target(key: &str, peer: &Peer, text: &str) -> Result<String> {
    validate_text(text)?;
    text_identity(key, peer)?.ok_or(Error::InvalidPending)
}

pub(super) fn validate_text(text: &str) -> Result<()> {
    if text.trim().is_empty()
        || text.chars().count() > 4096
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(Error::InvalidPending);
    }
    Ok(())
}

pub(super) fn file_identity(key: &str, peer: &Peer) -> Result<String> {
    if key.starts_with("room:")
        || key == journal::ECHO_KEY
        || key.len() > 512
        || journal::peer_key(peer)? != key
    {
        return Err(Error::InvalidPending);
    }
    Ok(format!(
        "file:{}",
        identity(peer).ok_or(Error::InvalidPending)?
    ))
}

/// 入队时对方可以离线。认领时必须确认身份与当前可用的文字通道一致。
pub(super) fn ready_text_target(key: &str, peer: &Peer) -> Result<Option<String>> {
    let target = text_identity(key, peer)?;
    let uses_native_identity = peer.fingerprint.is_none();
    if uses_native_identity != peer.native_chat {
        return Ok(None);
    }
    Ok(target)
}
