//! What the menu items do. menu.rs builds the menu itself.

use tauri::menu::MenuEvent;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::cli;
use crate::constants::*;
use crate::menu::{self, decode_recent_menu_id};
use crate::paths::resolve_file_path;
use crate::{prefs, quit, window};

fn show_alert(app: &AppHandle, message: &str) {
    if let Some(window) = app.webview_windows().into_values().next() {
        let _ = window.eval(format!("alert({})", serde_json::json!(message)));
    }
}

pub(crate) fn handle(app: &AppHandle, event: MenuEvent) {
    // Menu IDs that only emit an event. Every window hears it; the
    // frontend acts on it in the focused one.
    // Cut/Copy/Paste/Select All (and Undo/Redo on macOS) are
    // PredefinedMenuItem and never reach this callback; the OS
    // routes them to the responder.
    const EMIT_ACTIONS: &[(&str, &str)] = &[
        (MENU_OPEN, EVENT_MENU_OPEN),
        (MENU_OPEN_FOLDER, EVENT_MENU_OPEN_FOLDER),
        (MENU_CLOSE, EVENT_MENU_CLOSE),
        (MENU_UNDO, EVENT_MENU_UNDO),
        (MENU_REDO, EVENT_MENU_REDO),
        (MENU_FIND, EVENT_MENU_FIND),
        (MENU_FIND_NEXT, EVENT_MENU_FIND_NEXT),
        (MENU_FIND_PREV, EVENT_MENU_FIND_PREV),
        (MENU_FIND_USE_SELECTION, EVENT_MENU_FIND_USE_SELECTION),
        (MENU_FIND_REPLACE, EVENT_MENU_FIND_REPLACE),
        (MENU_EXPORT_HTML, EVENT_MENU_EXPORT_HTML),
        (MENU_FORMAT_BOLD, EVENT_MENU_FORMAT_BOLD),
        (MENU_FORMAT_ITALIC, EVENT_MENU_FORMAT_ITALIC),
        (MENU_FORMAT_LINK, EVENT_MENU_FORMAT_LINK),
        (MENU_FORMAT_STRIKE, EVENT_MENU_FORMAT_STRIKE),
        (MENU_COMMAND_PALETTE, EVENT_MENU_COMMAND_PALETTE),
    ];

    let id = event.id().as_ref();

    if let Some((_, event_name)) = EMIT_ACTIONS.iter().find(|(menu_id, _)| *menu_id == id) {
        let _ = app.emit(event_name, &());
    } else if let Some(label) = id.strip_prefix(MENU_WINDOW_PREFIX) {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.set_focus();
            let _ = w.show();
        }
    } else if id == MENU_RECENT_CLEAR {
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = prefs::save_preference_key_inner(
                &app_clone,
                prefs::RECENT_FILES,
                serde_json::Value::Array(Vec::new()),
            )
            .await
            {
                eprintln!("Failed to clear recents: {e}");
            }
            let _ = menu::rebuild_app_menu(&app_clone);
        });
    } else if let Some(path) = decode_recent_menu_id(id) {
        // The id was built from our own recents store, so clicking
        // it is user intent: the open grants access like a dialog
        // pick.
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(resolved) = resolve_file_path(&path) {
                if let Err(e) =
                    window::create_window_with_file(&app_clone, Some(resolved), false).await
                {
                    eprintln!("Failed to open recent file: {e}");
                }
            }
        });
    } else {
        match id {
            MENU_NEW_FILE => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = window::create_new_markdown_file(app_clone).await {
                        eprintln!("Failed to create new file: {e}");
                    }
                });
            }
            MENU_NEW_WINDOW => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = window::create_new_window_command(app_clone).await;
                });
            }
            MENU_PRINT | MENU_EXPORT_PDF => {
                window::print_focused_webview(app);
            }
            MENU_QUIT => {
                if quit::ready_to_quit(app) {
                    app.exit(0);
                }
            }
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            MENU_SETUP_CLI => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let message = match cli::setup_cli_access().await {
                        Ok(message) => message,
                        Err(err) => format!("CLI setup failed: {err}"),
                    };
                    show_alert(&app_clone, &message);
                });
            }
            MENU_ABOUT => {
                let version = app.package_info().version.to_string();
                show_alert(
                    app,
                    &format!("BoltPage v{version}\nA fast Markdown viewer and editor"),
                );
            }
            _ => {}
        }
    }
}
