use markrust_core::Kind;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::constants::{
    EVENT_EDITOR_WINDOW_CLOSED, EVENT_MENU_PRINT, WINDOW_PREFIX_EDITOR, WINDOW_PREFIX_FILE,
    WINDOW_PREFIX_MARKDOWN,
};
use crate::io::{off_main_thread, pick_save_path};
use crate::launch_gate::ShowDecision;
use crate::menu;
use crate::paths::{canonical_or_raw, create_empty_file, pathbuf_to_string};
use crate::prefs::{self, AppPreferences};
use crate::registry::{self, Change};
use crate::watchers;
use crate::workspace::{PDF_EXTENSION, WORKSPACE_EXTENSIONS};
use crate::{AppState, QUITTING};

// --- Label helpers ---

fn is_preview_window_label(label: &str) -> bool {
    label.starts_with(WINDOW_PREFIX_MARKDOWN)
}

fn is_editor_window_label(label: &str) -> bool {
    label.starts_with(WINDOW_PREFIX_EDITOR)
}

// --- Registry transitions ---

/// A change to which file a window shows.
enum Transition<'a> {
    /// The window was built for the entry `Registry::open_viewer` reserved
    /// (an empty change for a blank window). `recent` is false for session
    /// restore, which reopens files without the user asking for them.
    Opened { change: Change, recent: bool },
    /// The window's frontend opens another file in place.
    Switch(&'a str),
    /// The window is going away. `keep_session` leaves its file in the saved
    /// session: quit and the startup gate close windows the next launch
    /// should still restore.
    Closed { keep_session: bool },
}

/// Record `path` as the most recent file and refresh the Open Recent menu.
async fn push_to_recents(app: &AppHandle, path: &str) -> Result<(), String> {
    let canonical = canonical_or_raw(path);
    prefs::update(app, |map| prefs::push_recent(map, &canonical)).await?;
    let _ = menu::rebuild_app_menu(app);
    Ok(())
}

/// Title of a viewer window showing `path`.
fn viewer_title(path: &Path) -> String {
    match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => format!("BoltPage - {name}"),
        None => "BoltPage".to_string(),
    }
}

/// Apply what follows when a viewer gets a file or a window goes away: path
/// grant, saved session, recents, file watcher and menu.
async fn apply_transition(
    app: &AppHandle,
    label: &str,
    transition: Transition<'_>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (change, recent, keep_session) = match transition {
        // The path never comes from the webview here, so the file is granted.
        Transition::Opened { change, recent } => {
            if let Some(path) = &change.shown {
                state.grants.grant_path(path);
            }
            (change, recent, false)
        }
        // An in-window open (welcome-card recents, the open dialog, the
        // workspace tree) comes from the webview: the path must already be
        // allowed, or be a known recent.
        Transition::Switch(path) => {
            if state.grants.authorize(path).is_err() {
                let canonical = canonical_or_raw(path);
                let known_recent = prefs::read_recent_paths(app)
                    .iter()
                    .any(|r| canonical_or_raw(r) == canonical);
                if !known_recent {
                    return Err("Access denied: path not authorized".to_string());
                }
            }
            // On its own grant the file outlasts the workspace folder it may
            // have been opened from.
            state.grants.grant_path(path);
            // Before the menu rebuild below, which lists window titles.
            if let Some(window) = app.get_webview_window(label) {
                let _ = window.set_title(&viewer_title(Path::new(path)));
            }
            (state.windows.switch_file(label, path), true, false)
        }
        Transition::Closed { keep_session } => {
            let _ = watchers::stop_file_watcher(app.clone(), label.to_string()).await;
            (state.windows.close(label), false, keep_session)
        }
    };

    let dropped = if keep_session {
        Vec::new()
    } else {
        change.dropped
    };
    let saved = if change.shown.is_none() && dropped.is_empty() {
        Ok(())
    } else {
        prefs::update(app, |map| {
            for path in &dropped {
                prefs::session_remove(map, path);
            }
            if let Some(path) = &change.shown {
                prefs::session_add(map, path);
                if recent {
                    prefs::push_recent(map, &canonical_or_raw(path));
                }
            }
        })
        .await
    };

    // The Window and Open Recent submenus both follow from the above.
    let _ = menu::rebuild_app_menu(app);
    saved
}

// --- Size helpers ---

/// Width and height of a new window, before the user resizes one.
const VIEWER_SIZE: (u32, u32) = (900, 800);
const EDITOR_SIZE: (u32, u32) = (800, 600);

fn is_reasonable_window_size(width: u32, height: u32, default: (u32, u32)) -> bool {
    width > 200 && width < 5000 && height > 200 && height < 5000 && (width, height) != default
}

/// The size to open at; None when none was saved, it is unusable, or it is the
/// default, which older versions saved without the user choosing it.
fn stored_window_size(
    width: Option<u32>,
    height: Option<u32>,
    default: (u32, u32),
) -> Option<(f64, f64)> {
    let (width, height) = (width?, height?);
    if is_reasonable_window_size(width, height, default) {
        Some((width as f64, height as f64))
    } else {
        None
    }
}

fn calculate_window_size(app: &AppHandle, prefs: &AppPreferences) -> tauri::Result<(f64, f64)> {
    let (default_width, default_height) = VIEWER_SIZE;
    if let Some(size) = stored_window_size(prefs.window_width, prefs.window_height, VIEWER_SIZE) {
        return Ok(size);
    }

    if let Ok(Some(monitor)) = app.primary_monitor() {
        let monitor_size = monitor.size();
        let scale_factor = monitor.scale_factor();
        let logical_height = monitor_size.height as f64 / scale_factor;
        let page_width = f64::from(default_width);
        let page_height = logical_height;

        debug_log!(
            "[DEBUG] Monitor size: {}x{} (scale: {}), Using calculated window size: {}x{}",
            monitor_size.width as f64 / scale_factor,
            logical_height,
            scale_factor,
            page_width,
            page_height
        );

        Ok((page_width, page_height))
    } else {
        Ok((default_width.into(), default_height.into()))
    }
}

fn convert_to_logical(window: &tauri::Window, width: u32, height: u32) -> (u32, u32) {
    if let Ok(Some(monitor)) = window.current_monitor() {
        let scale_factor = monitor.scale_factor();
        let logical_width = (width as f64 / scale_factor).round() as u32;
        let logical_height = (height as f64 / scale_factor).round() as u32;
        debug_log!(
            "Converting physical {}x{} to logical {}x{} (scale: {})",
            width,
            height,
            logical_width,
            logical_height,
            scale_factor
        );
        (logical_width, logical_height)
    } else {
        (width, height)
    }
}

// --- Window creation ---

/// WebView2's own shortcuts, on Windows only. Off: F5 would reload an editor and
/// drop the text autosave has not written yet.
const BROWSER_KEYS: bool = false;

/// `startup_gated`: true only for windows the startup resolver creates (session
/// restore, welcome). Their labels enter the launch gate so show_window can veto
/// them if a document launch is observed by their show moment.
pub(crate) async fn create_window_with_file(
    app: &AppHandle,
    file_path: Option<PathBuf>,
    startup_gated: bool,
) -> tauri::Result<String> {
    let prefs = prefs::get_preferences(app.clone()).unwrap_or_default();
    let (width, height) = calculate_window_size(app, &prefs)?;
    let state = app.state::<AppState>();

    let mut init_script = format!(
        "document.documentElement.setAttribute('data-theme', {});",
        serde_json::to_string(&prefs.theme).unwrap()
    );
    let (window_label, title, change) = if let Some(ref path) = file_path {
        let path_str = pathbuf_to_string(path);
        let label = registry::new_label(WINDOW_PREFIX_FILE);
        // Registering before the window is built makes concurrent opens of
        // one file settle on a single window.
        let change = match state.windows.open_viewer(&label, &path_str) {
            Ok(change) => change,
            Err(existing_label) => {
                if !startup_gated {
                    state.launch_gate.ungate(&existing_label);
                    // No transition happens, but the open still counts as
                    // recent.
                    if let Err(e) = push_to_recents(app, &path_str).await {
                        eprintln!("Failed to push recents: {e}");
                    }
                }
                // No window yet means a concurrent open is still building it.
                if let Some(window) = app.get_webview_window(&existing_label) {
                    let _ = window.set_focus();
                }
                return Ok(existing_label);
            }
        };
        init_script.push_str(&format!(
            " window.__INITIAL_FILE_PATH__ = {};",
            serde_json::to_string(&path_str).unwrap()
        ));
        (label, viewer_title(path), change)
    } else {
        let label = registry::new_label(WINDOW_PREFIX_MARKDOWN);
        (label, "BoltPage".to_string(), Change::default())
    };

    // Viewer windows start hidden; the frontend calls show_window after its
    // first render.
    let built = WebviewWindowBuilder::new(app, &window_label, WebviewUrl::App("index.html".into()))
        .title(&title)
        .inner_size(width, height)
        .visible(false)
        .browser_accelerator_keys(BROWSER_KEYS)
        .initialization_script(init_script)
        .build();
    if let Err(e) = built {
        state.windows.close(&window_label);
        return Err(e);
    }

    if startup_gated {
        state.launch_gate.gate(&window_label);
    }

    let opened = Transition::Opened {
        change,
        recent: !startup_gated,
    };
    if let Err(e) = apply_transition(app, &window_label, opened).await {
        eprintln!("Failed to update session list: {e}");
    }

    Ok(window_label)
}

// --- Window events ---

/// Window-size saves waiting for the resizing to stop, per window label.
pub(crate) type ResizeTasks = HashMap<String, tauri::async_runtime::JoinHandle<()>>;

pub(crate) fn on_window_event(win: &tauri::Window, event: &tauri::WindowEvent) {
    match event {
        tauri::WindowEvent::Resized(size) => {
            let app = win.app_handle().clone();
            let label = win.label().to_string();
            if !is_preview_window_label(&label) && !is_editor_window_label(&label) {
                return;
            }
            let (lw, lh) = convert_to_logical(win, size.width, size.height);

            let resize_tasks = app
                .try_state::<AppState>()
                .map(|state| state.inner().resize_tasks.clone());

            if let Some(resize_tasks) = resize_tasks {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let mut tasks = resize_tasks.lock().await;

                    if let Some(handle) = tasks.remove(&label) {
                        handle.abort();
                    }

                    let app_clone2 = app_clone.clone();
                    let label_for_prefs = label.clone();
                    let handle = tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(450)).await;

                        let editor = is_editor_window_label(&label_for_prefs);
                        let _ = prefs::update(&app_clone2, |map| {
                            prefs::set_window_size(map, editor, lw, lh)
                        })
                        .await;
                    });

                    tasks.insert(label, handle);
                });
            }
        }
        tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
            let app = win.app_handle().clone();
            let window_label = win.label().to_string();
            let destroyed = matches!(event, tauri::WindowEvent::Destroyed);

            // The last unsaved editor a quit was waiting for.
            if destroyed
                && app.state::<AppState>().quit.window_gone(&window_label)
                && crate::quit::ready_to_quit(&app)
            {
                app.exit(0);
            }

            if is_editor_window_label(&window_label) {
                // The editor can refuse a close request (a failed save
                // keeps the window), so it leaves the registry only once
                // destroyed; a file must never get a second editor.
                if !destroyed {
                    return;
                }
                if let Some(path) = app.state::<AppState>().windows.file_of(&window_label) {
                    let _ = app.emit(EVENT_EDITOR_WINDOW_CLOSED, path);
                }
            } else if destroyed {
                return;
            }

            tauri::async_runtime::spawn(async move {
                let keep_session = QUITTING.load(std::sync::atomic::Ordering::SeqCst);
                if let Err(e) =
                    apply_transition(&app, &window_label, Transition::Closed { keep_session }).await
                {
                    eprintln!("Failed to update session list: {e}");
                }
            });
        }
        _ => {}
    }
}

// --- Print ---

pub(crate) fn print_focused_webview(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if window.is_focused().unwrap_or(false) {
            if is_editor_window_label(&label) {
                // An editor keeps only the visible lines in its page: it lays
                // out the whole text first, then calls print_current_window.
                let _ = app.emit(EVENT_MENU_PRINT, ());
            } else {
                let _ = window.print();
            }
            return;
        }
    }
}

#[tauri::command]
pub(crate) fn print_current_window(window: tauri::WebviewWindow) -> Result<(), String> {
    window.print().map_err(|e| format!("Print failed: {e}"))
}

// --- Tauri commands ---

#[tauri::command]
pub(crate) async fn show_window(app: AppHandle, window_label: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let file = state.windows.file_of(&window_label);
    if state.launch_gate.on_show(&window_label, file.as_deref()) == ShowDecision::Destroy {
        let _ = apply_transition(
            &app,
            &window_label,
            Transition::Closed { keep_session: true },
        )
        .await;
        if let Some(window) = app.get_webview_window(&window_label) {
            let _ = window.destroy();
        }
        // Again, now that the window is gone from the Window submenu.
        let _ = menu::rebuild_app_menu(&app);
        return Ok(());
    }
    if let Some(window) = app.get_webview_window(&window_label) {
        window
            .show()
            .map_err(|e| format!("Failed to show window: {e}"))?;
    }
    Ok(())
}

/// Where a window is in its document: a line or a scroll fraction, by kind
/// (`top()` in scroll-sync.js).
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ScrollPosition {
    line: Option<u32>,
    percent: Option<f64>,
}

/// `position` is where the preview is, for the editor to open at.
#[tauri::command]
pub(crate) async fn open_editor_window(
    app: AppHandle,
    file_path: String,
    position: Option<ScrollPosition>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    state.grants.authorize(&file_path)?;

    let editor_label = registry::new_label(WINDOW_PREFIX_EDITOR);
    if let Err(existing_label) = state.windows.open_editor(&editor_label, &file_path) {
        if let Some(existing) = app.get_webview_window(&existing_label) {
            let _ = existing.set_focus();
        }
        return Ok(());
    }

    let file_name = Path::new(&file_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Untitled");
    let prefs = prefs::get_preferences(app.clone()).unwrap_or_default();
    let (editor_width, editor_height) = stored_window_size(
        prefs.editor_window_width,
        prefs.editor_window_height,
        EDITOR_SIZE,
    )
    .unwrap_or((EDITOR_SIZE.0.into(), EDITOR_SIZE.1.into()));
    let built =
        WebviewWindowBuilder::new(&app, &editor_label, WebviewUrl::App("editor.html".into()))
            .title(format!("BoltPage Editor - {file_name}"))
            .inner_size(editor_width, editor_height)
            .browser_accelerator_keys(BROWSER_KEYS)
            .initialization_script(format!(
                "window.__INITIAL_FILE_PATH__ = {}; window.__INITIAL_POSITION__ = {}; document.documentElement.setAttribute('data-theme', {});",
                serde_json::to_string(&file_path).unwrap(),
                serde_json::to_string(&position).unwrap(),
                serde_json::to_string(&prefs.theme).unwrap()
            ))
            .build();
    if let Err(e) = built {
        state.windows.close(&editor_label);
        return Err(format!("Failed to create editor window: {e}"));
    }
    // The Window submenu lists the new editor.
    let _ = menu::rebuild_app_menu(&app);

    Ok(())
}

#[tauri::command]
pub(crate) async fn create_new_window_command(app: AppHandle) -> Result<String, String> {
    // Takes no path: create_window_with_file grants the file it opens, so the
    // webview must not be able to name one.
    create_window_with_file(&app, None, false)
        .await
        .map_err(|e| format!("Failed to create window: {e}"))
}

/// The label of the viewer window showing `path`, if any.
#[tauri::command]
pub(crate) fn find_viewer(app: AppHandle, path: String) -> Option<String> {
    app.state::<AppState>().windows.viewer_of(&path)
}

/// The calling window now shows `path` in place of what it showed.
#[tauri::command]
pub(crate) async fn open_tracked_file(
    app: AppHandle,
    window: tauri::Window,
    path: String,
) -> Result<(), String> {
    apply_transition(&app, window.label(), Transition::Switch(&path)).await
}

// --- Tauri commands: dialogs ---

/// Ask for a file to open and grant it. The caller opens it, which records it
/// as recent.
#[tauri::command]
pub(crate) async fn open_file_dialog(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let app_clone = app.clone();
    let picked = off_main_thread(move || {
        Ok(app_clone
            .dialog()
            .file()
            .add_filter("Supported", &WORKSPACE_EXTENSIONS)
            .add_filter("Markdown", Kind::Markdown.extensions())
            .add_filter("JSON", Kind::Json.extensions())
            .add_filter("YAML", Kind::Yaml.extensions())
            .add_filter("Text", Kind::Txt.extensions())
            .add_filter("PDF", &[PDF_EXTENSION])
            .blocking_pick_file())
    })
    .await?;
    let path = picked.map(|p| p.to_string());
    if let Some(path) = &path {
        app.state::<AppState>().grants.grant_path(path);
    }
    Ok(path)
}

/// Pick a file and open it in a viewer window of its own (Open from an editor
/// window, which has no preview to show it in). The path comes from the
/// dialog, not from the webview, so opening it grants it.
#[tauri::command]
pub(crate) async fn open_file_in_new_window(app: AppHandle) -> Result<(), String> {
    let Some(path) = open_file_dialog(app.clone()).await? else {
        return Ok(());
    };
    create_window_with_file(&app, Some(PathBuf::from(path)), false)
        .await
        .map(|_| ())
        .map_err(|e| format!("Failed to open window: {e}"))
}

#[tauri::command]
pub(crate) async fn create_new_markdown_file(app: AppHandle) -> Result<Option<String>, String> {
    const FILTERS: &[(&str, &[&str])] = &[("Markdown", &["md", "markdown"]), ("All Files", &["*"])];
    let Some(path) = pick_save_path(&app, FILTERS).await? else {
        return Ok(None);
    };
    create_empty_file(&path)?;

    let window_label = create_window_with_file(&app, Some(path), false)
        .await
        .map_err(|e| format!("Failed to open window: {e}"))?;

    Ok(Some(window_label))
}

// --- Tests ---

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_window_size_ignores_defaults_and_invalid_values() {
        assert_eq!(stored_window_size(Some(900), Some(800), VIEWER_SIZE), None);
        assert_eq!(stored_window_size(Some(100), Some(800), VIEWER_SIZE), None);
        assert_eq!(
            stored_window_size(Some(1200), Some(900), VIEWER_SIZE),
            Some((1200.0, 900.0))
        );
    }

    #[test]
    fn window_label_helpers() {
        let viewer = registry::new_label(WINDOW_PREFIX_FILE);
        let blank = registry::new_label(WINDOW_PREFIX_MARKDOWN);
        let editor = registry::new_label(WINDOW_PREFIX_EDITOR);
        assert!(is_preview_window_label(&viewer));
        assert!(is_preview_window_label(&blank));
        assert!(is_editor_window_label(&editor));
        assert!(!is_preview_window_label(&editor));
        assert!(!is_editor_window_label(&viewer));
    }
}
