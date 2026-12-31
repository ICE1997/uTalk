#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
#[cfg(all(test, feature = "ts"))]
mod bindings;
mod chat;
mod composition;
mod dialogs;
mod error;
mod events;
mod faces;
mod files;
mod group_jobs;
mod logging;
mod loopback;
mod mcp;
mod network;
mod outbox;
mod personal;
mod protection;
mod relocation;
mod room_text;
mod rooms;
mod scan;
mod secret;
mod security;
mod selection;
mod session;
mod settings;
mod shake;
mod timeline;
mod tray;
mod update;

use session::{Connection, Session, SessionMode, node, shutdown, start_session};
use std::path::Path;
use tauri::Manager;
use utalk_storage::History;

/// Placement only. The Windows build draws its own title bar, so restoring
/// decorations would bring back the native frame; restoring visibility would
/// start hidden after quitting from the tray.
fn window_flags() -> tauri_plugin_window_state::StateFlags {
    use tauri_plugin_window_state::StateFlags;
    StateFlags::all() - StateFlags::DECORATIONS - StateFlags::VISIBLE
}

/// Open local storage. Each failure carries a message for the user.
fn open_data(dir: &Path) -> Result<(History, security::Vault), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建数据文件夹。{e}"))?;
    // The history key is sealed too, so protection comes first.
    let protection = protection::Protection::prepare(dir).map_err(|e| {
        format!(
            "无法读取本机加密数据。{e}\n\n\
             聊天记录密钥 {} 与 {} 都依赖这项保护。若确认无法恢复，可退出 uTalk，\
             将这些文件连同 {} 移到其他位置后重新打开，uTalk 会以新设备身份启动并创建新的空聊天记录。\
             uTalk 不会自动删除这些文件。",
            protection::history::KEY,
            protection::SEALED.join("、"),
            protection::history::DATABASE,
        )
    })?;
    let db = tauri::async_runtime::block_on(protection::history::open(dir, &protection))?;
    let vault = security::Vault::open(dir, protection).map_err(|e| {
        format!(
            "无法读取本机加密数据。{e}\n\n\
             若确认无法恢复，可退出 uTalk，将数据文件夹中的 {} 移到其他位置后重新打开，\
             uTalk 会以新设备身份启动。聊天记录会保留，但信任的设备、隐私设置和 MCP 授权需要重新设置。\
             uTalk 不会自动删除这些文件。",
            protection::SEALED.join("、")
        )
    })?;
    tauri::async_runtime::block_on(vault.cleanup(&db))
        .map_err(|e| format!("无法清理过期聊天记录。{e}"))?;
    Ok((db, vault))
}

/// Report a storage failure natively instead of aborting without a message.
/// Nothing is deleted; the user may open the data folder before quitting.
fn startup_failed(app: &tauri::AppHandle, dir: &Path, reason: String) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    eprintln!("uTalk 启动失败：{reason}");
    for window in app.webview_windows().values() {
        let _ = window.hide();
    }
    let handle = app.clone();
    let folder = dir.to_path_buf();
    app.dialog()
        .message(format!("{reason}\n\n数据文件夹：{}", dir.display()))
        .title("uTalk 无法启动")
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "打开数据文件夹".into(),
            "退出".into(),
        ))
        .show(move |open| {
            if open {
                let _ = tauri_plugin_opener::reveal_item_in_dir(&folder);
            }
            handle.exit(1);
        });
}

fn main() {
    logging::panics();
    let builder = tauri::Builder::default();
    builder
        .plugin(logging::plugin())
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if app.try_state::<security::Vault>().is_some() {
                tray::show(app)
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(window_flags())
                .build(),
        )
        .manage(tray::Tray::default())
        .manage(Connection::default())
        .manage(utalk_service::Handoffs::default())
        .manage(selection::DropSlot::default())
        .manage(outbox::Choices::default())
        .manage(relocation::Relocations::default())
        .manage(shake::Shakes::default())
        .manage(update::Pending::default())
        .manage(scan::Scans::default())
        .on_window_event(|window, event| {
            selection::drag(window, event);
        })
        .setup(|app| {
            log::info!(
                "uTalk {} on {} {}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            let dir = app.path().app_local_data_dir()?;
            let (db, vault) = match open_data(&dir) {
                Ok(opened) => opened,
                Err(reason) => {
                    startup_failed(app.handle(), &dir, reason);
                    return Ok(());
                }
            };
            app.manage(tauri::async_runtime::block_on(async {
                mcp::open(
                    &dir,
                    db.clone(),
                    &vault,
                    app.state::<utalk_service::Handoffs>().inner().clone(),
                )
            }));
            app.manage(vault);
            app.manage(db);
            app.manage(faces::Library::open(dir.join("classic-faces")));
            faces::auto_import(app.handle());
            tauri::async_runtime::spawn(network::monitor(app.handle().clone()));
            settings::startup(app.handle());
            let (close, notify) = settings::preferences(app.handle()).unwrap_or((true, false));
            app.state::<tray::Tray>().configure(close, notify);
            tray::install(app.handle())?;
            tauri::async_runtime::block_on(tray::refresh(app.handle(), false));
            tauri::async_runtime::spawn(mcp::monitor(app.handle().clone()));
            tauri::async_runtime::spawn(personal::monitor(app.handle().clone()));
            tauri::async_runtime::spawn(outbox::monitor(app.handle().clone()));
            Ok(())
        })
        .invoke_handler(security::guard(tauri::generate_handler![
            mcp::mcp_pick_root,
            mcp::mcp_sends,
            mcp::mcp_retry_send,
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
            relocation::merge_native,
            chat::send_message,
            shake::send_shake,
            secret::send_secret,
            shake::shake_window,
            chat::native_typing,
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
            timeline::relocations,
            timeline::shakes,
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
            update::check_update,
            scan::scan_networks,
            scan::stop_scan,
            update::install_update,
            settings::set_desktop_setting,
            selection::choose_files,
            selection::paste_files,
            composition::send_composition,
            selection::preview_selection,
            files::file_page,
            files::transfer_limits,
            files::retry_file,
            files::retry_group_file,
            files::receive_again,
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
            files::push_file,
            files::recent_transfers,
            files::preview,
            files::native_avatar,
            files::adjacent_images,
            files::reveal,
            faces::classic_faces,
            faces::import_classic_faces,
            faces::remove_classic_faces,
            faces::classic_face_image
        ]))
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            // Storage failures are shown in a dialog from setup. What is left
            // (no data directory, no tray) has no app to show one with.
            eprintln!("uTalk 启动失败：{e}");
            std::process::exit(1)
        })
        .run(|app, event| {
            // A menu exit never closes the window; keep its last placement.
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                use tauri_plugin_window_state::AppHandleExt;
                let _ = app.save_window_state(window_flags());
            }
            // Without a vault, startup failed and only the error dialog is shown.
            let ready = app.try_state::<security::Vault>().is_some();
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event
                && ready
            {
                tray::reopen(app);
            }
            if matches!(event, tauri::RunEvent::Exit) {
                tray::remove(app);
                if !ready {
                    return;
                }
                tauri::async_runtime::block_on(wind_down(app));
            }
        });
}

/// What a quit does before the process ends: also run before an update hands
/// over to an installer that ends the process without an exit event.
pub(crate) async fn wind_down(app: &tauri::AppHandle) {
    use tauri_plugin_window_state::AppHandleExt;
    let _ = app.save_window_state(window_flags());
    tray::remove(app);
    app.state::<mcp::Bridge>().shutdown();
    let _ = shutdown(&app.state::<Connection>()).await;
    app.state::<History>().close().await;
}
