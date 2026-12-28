//! Session sinks: the window and OS notifications, and the MCP bridge. Order,
//! persistence and delivery wakeups live in `utalk_service::session`.
use crate::{files, mcp, relocation};
use tauri::{AppHandle, Emitter, Manager};
use utalk_core::{Handle, Stage};
use utalk_service::Sink;
use utalk_storage::journal::Notice;

/// Emits `utalk-event` and `utalk-outbox` and shows incoming notifications.
pub(super) struct Ui {
    app: AppHandle,
    handle: Option<Handle>,
    documents: notifications::Documents,
}

impl Ui {
    pub(super) fn new(app: AppHandle) -> Self {
        Self {
            app,
            handle: None,
            documents: Default::default(),
        }
    }
}

impl Sink for Ui {
    fn started(&mut self, handle: &Handle) {
        self.handle = Some(handle.clone());
    }

    async fn publish(&mut self, notice: &Notice) {
        notifications::incoming(&self.app, notice, &mut self.documents).await;
        let _ = self.app.emit("utalk-event", notice);
    }

    fn outbox_changed(&mut self, key: &str) {
        let _ = self.app.emit("utalk-outbox", key);
        if let Some(handle) = &self.handle {
            relocation::outbox_changed(&self.app, handle, key);
        }
    }

    async fn delivered(&mut self, notice: &Notice) {
        if let Some(handle) = &self.handle {
            relocation::observe(&self.app, handle, notice);
        }
        if let Notice::Message { key, message } = notice
            && let Some(t) = &message.transfer
            && !t.outgoing
            && t.file.image
            && t.stage == Stage::Waiting
            && let Some(handle) = &self.handle
        {
            files::auto_image(&self.app, handle, key, t.uid.clone()).await;
        }
        // 主动发送: the engine flags a push only while 允许对方主动发送 is on.
        if let Notice::Transfer { item, .. } = notice
            && !item.outgoing
            && item.pushed
            && item.stage == Stage::Waiting
            && let Some(handle) = &self.handle
        {
            files::accept_pushed(&self.app, handle, item.uid.clone()).await;
        }
    }
}

/// Lets MCP clients see live presence and changes and use the running engine.
pub(super) struct Mcp(pub(super) AppHandle);

impl Sink for Mcp {
    fn started(&mut self, handle: &Handle) {
        if let Some(bridge) = self.0.try_state::<mcp::Bridge>() {
            bridge.bind_handle(handle.clone());
        }
    }

    fn observe(&mut self, notice: &Notice) {
        if let Some(bridge) = self.0.try_state::<mcp::Bridge>() {
            bridge.observe(notice);
        }
    }

    fn stopped(&mut self) {
        if let Some(bridge) = self.0.try_state::<mcp::Bridge>() {
            bridge.offline();
        }
    }
}

mod notifications;
