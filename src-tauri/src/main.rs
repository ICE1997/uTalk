#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
mod chat;
mod composition;
mod dialogs;
mod events;
mod files;
mod group_jobs;
mod loopback;
mod mcp;
mod network;
mod outbox;
mod personal;
#[cfg(windows)]
mod placement;
mod protection;
mod room_text;
mod rooms;
mod security;
mod selection;
mod session;
mod settings;
mod timeline;
#[cfg(windows)]
mod tray;
#[cfg(target_os = "macos")]
#[path = "tray_mac.rs"]
mod tray;

use session::{Connection, Session, SessionMode, node, shutdown, start_session};
use tauri::Manager;
use utalk_storage::History;

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(any(windows, target_os = "macos"))]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tray::show(app)
        }))
        .manage(tray::Tray::default());
    // Windows keeps its own placement and shell notifications.
    #[cfg(target_os = "macos")]
    let builder = builder
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_window_state::Builder::default().build());
    builder
        .manage(Connection::default())
        .manage(selection::DropSlot::default())
        .manage(outbox::Choices::default())
        .on_window_event(|window, event| {
            selection::drag(window, event);
            #[cfg(windows)]
            if window.label() == "main"
                && matches!(event, tauri::WindowEvent::CloseRequested { .. })
            {
                placement::save(window.app_handle());
            }
        })
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = tauri::async_runtime::block_on(History::open(&dir.join("history.sqlite3")))?;
            let vault = security::Vault::open(&dir)?;
            tauri::async_runtime::block_on(vault.cleanup(&db)).map_err(std::io::Error::other)?;
            app.manage(tauri::async_runtime::block_on(async {
                mcp::Bridge::open(&dir, db.clone(), &vault)
            }));
            app.manage(vault);
            app.manage(db);
            tauri::async_runtime::spawn(network::monitor(app.handle().clone()));
            #[cfg(any(windows, target_os = "macos"))]
            {
                let (close, notify) = settings::preferences().unwrap_or((true, false));
                app.state::<tray::Tray>().configure(close, notify);
                #[cfg(windows)]
                placement::restore(app.handle());
                tray::install(app.handle())?;
                tauri::async_runtime::block_on(tray::refresh(app.handle(), false));
            }
            tauri::async_runtime::spawn(mcp::drafts::monitor(app.handle().clone()));
            tauri::async_runtime::spawn(personal::monitor(app.handle().clone()));
            tauri::async_runtime::spawn(outbox::monitor(app.handle().clone()));
            Ok(())
        })
        .invoke_handler(security::guard(tauri::generate_handler![
            mcp::attachments::mcp_pick_root,
            mcp::drafts::mcp_sends,
            mcp::drafts::mcp_retry_send,
            mcp::mcp_status,
            mcp::mcp_toggle,
            mcp::mcp_grant,
            mcp::mcp_reset,
            mcp::mcp_revoke,
            mcp::mcp_locate,
            personal::list_phrases,
            personal::save_phrase,
            personal::remove_phrase,
            personal::message_marks,
            personal::mark_message,
            security::lock_status,
            security::unlock,
            security::security_info,
            security::set_privacy,
            security::device_action,
            archive::history_archive,
            archive::expire_history,
            session::device_nickname,
            session::connect,
            session::disconnect,
            session::refresh,
            network::network_info,
            network::network_diagnostics,
            network::trace_native,
            network::export_diagnostics,
            network::configure_network,
            network::contact_profiles,
            network::nwt_contacts,
            network::clear_nwt,
            network::save_profile,
            network::merge_native,
            chat::send_message,
            rooms::room_list,
            rooms::edit_room,
            rooms::post_room,
            rooms::recall_message,
            rooms::send_batch,
            rooms::forward_direct,
            chat::reply_message,
            chat::search_messages,
            chat::around_message,
            chat::history_day,
            chat::history_after,
            room_text::room_text_tasks,
            room_text::retry_room_text,
            room_text::cancel_room_text,
            chat::manage_messages,
            chat::muted_threads,
            chat::can_encode,
            chat::forward_file,
            chat::export_chat,
            timeline::threads,
            timeline::history,
            outbox::queued_texts,
            outbox::queued_thread_keys,
            outbox::queued_files,
            outbox::pick_pending,
            composition::enqueue_composition,
            outbox::enqueue_files,
            outbox::enqueue_text,
            outbox::cancel_queued,
            outbox::cancel_pending_texts,
            outbox::submit_queued,
            timeline::mark_unread,
            timeline::mark_read,
            settings::desktop_settings,
            settings::set_desktop_setting,
            selection::choose_files,
            composition::send_composition,
            selection::preview_selection,
            files::file_page,
            files::transfer_limits,
            files::retry_file,
            files::retry_group_file,
            group_jobs::retry_group_batch,
            group_jobs::cancel_group_job,
            files::download_directory,
            files::save_copy,
            files::screen_clip,
            files::accept_file,
            files::own_card,
            files::image_policy,
            files::pause_file,
            files::tune_transfer,
            files::cancel_file,
            files::recent_transfers,
            files::preview,
            files::native_avatar,
            files::adjacent_images,
            files::reveal
        ]))
        .build(tauri::generate_context!())
        .expect("uTalk 启动失败")
        .run(|app, event| {
            #[cfg(windows)]
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                placement::save(app);
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                tray::reopen(app);
            }
            if matches!(event, tauri::RunEvent::Exit) {
                #[cfg(any(windows, target_os = "macos"))]
                tray::remove(app);
                app.state::<mcp::Bridge>().shutdown();
                tauri::async_runtime::block_on(async {
                    let _ = shutdown(&app.state::<Connection>()).await;
                    app.state::<History>().close().await;
                });
            }
        });
}
