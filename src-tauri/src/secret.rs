//! 内网通 密聊 (HIDE_RECORD): each message is shown once, on both sides, and
//! stored by neither. 3.4.3055 offers it only to a peer whose card declares
//! HIDE_RECORD (FUN_005165c0).
use crate::{Connection, error::CommandError, error::CommandResult};
use std::time::Duration;
use tauri::State;
use utalk_core::{Client, Peer};
use utalk_storage::journal::peer_key;

const RECEIPT: Duration = Duration::from_secs(20);

/// True once the contact confirms it, false when no receipt came in time.
#[tauri::command]
pub async fn send_secret(
    state: State<'_, Connection>,
    key: String,
    peer: Peer,
    text: String,
) -> CommandResult<bool> {
    if peer.client != Client::Nwt || !peer.native_chat || peer.nwt_uid.is_none() {
        return Err(CommandError::offline("对方不在线，密聊消息不能排队"));
    }
    // The window's copy never carries HIDE_RECORD (it is not deserialized);
    // the engine checks it on its own live card.
    let node = {
        let slot = state.lock().await;
        let session = slot
            .session
            .as_ref()
            .ok_or_else(|| CommandError::offline("已断开连接"))?;
        if session.echo().is_some() || peer_key(&peer).map_err(CommandError::from)? != key {
            return Err(CommandError::invalid("联系人不匹配"));
        }
        session.node().clone()
    };
    let receipt = node
        .secret_text_for(&peer, text)
        .await
        .map_err(CommandError::from)?;
    Ok(matches!(
        tokio::time::timeout(RECEIPT, receipt).await,
        Ok(Ok(()))
    ))
}
