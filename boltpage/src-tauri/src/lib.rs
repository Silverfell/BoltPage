use lru::LruCache;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::{Mutex, RwLock};
use tokio::time::{sleep, Duration};

// Conditional debug logging (only in debug builds)
// Must be defined before mod declarations so submodules can use it.
#[cfg(debug_assertions)]
macro_rules! debug_log {
    ($($arg:tt)*) => {
        eprintln!($($arg)*);
    };
}

#[cfg(not(debug_assertions))]
macro_rules! debug_log {
    ($($arg:tt)*) => {};
}

mod broadcast;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod cli;
mod constants;
mod export;
mod grants;
mod io;
mod launch_gate;
mod menu;
mod menu_events;
mod paths;
mod prefs;
mod quit;
mod registry;
mod styles;
mod watchers;
mod window;
mod workspace;

/// The app is exiting: windows closed from now on keep their session entries.
pub(crate) static QUITTING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Shared application state.
struct AppState {
    /// Which file each viewer and editor window shows.
    windows: registry::Registry,

    resize_tasks: Arc<Mutex<window::ResizeTasks>>,

    /// Rendered HTML of recently shown files.
    html_cache: Arc<RwLock<LruCache<io::CacheKey, String>>>,

    /// Files and workspace folders that file I/O commands may touch.
    grants: grants::Grants,

    /// Decides which windows a launch may show.
    launch_gate: launch_gate::LaunchGate,

    /// Holds a quit back until unsaved editors have closed.
    quit: quit::QuitGate,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            windows: registry::Registry::default(),
            resize_tasks: Arc::new(Mutex::default()),
            html_cache: Arc::new(RwLock::new(LruCache::new(
                std::num::NonZeroUsize::new(50).unwrap(),
            ))),
            grants: grants::Grants::default(),
            launch_gate: launch_gate::LaunchGate::default(),
            quit: quit::QuitGate::default(),
        }
    }
}

/// Restore the saved session, or show the welcome window. Runs once, on
/// RunEvent::Ready, and does nothing on a document launch (see
/// LaunchGate::skip_startup).
async fn resolve_startup_windows(app: tauri::AppHandle) {
    if app.state::<AppState>().launch_gate.skip_startup() {
        return;
    }

    // Restore the previous session (preview windows open at last quit),
    // oldest-opened first.
    let session: Vec<PathBuf> = prefs::read_session_paths(&app)
        .iter()
        .filter(|p| Path::new(p).exists())
        .filter_map(|p| paths::resolve_file_path(p))
        .collect();
    // Sequential awaits: restore windows in saved order; each open re-appends to
    // the session list, preserving it.
    for path in session {
        if let Err(e) = window::create_window_with_file(&app, Some(path.clone()), true).await {
            eprintln!("Failed to restore session window for {path:?}: {e}");
        }
    }

    // Welcome fallback: only when nothing is open and no Launch Services file
    // opened a document. create_window_with_file(None) is the welcome card.
    let nothing_open = app.webview_windows().is_empty();
    if nothing_open && app.state::<AppState>().launch_gate.welcome_allowed() {
        match window::create_window_with_file(&app, None, true).await {
            Ok(label) => app.state::<AppState>().launch_gate.set_welcome(label),
            Err(e) => eprintln!("Failed to create welcome window: {e}"),
        }
    }
}

/// Open documents asked for from outside the app: a Launch Services open, or a
/// second launch handing over its arguments.
fn open_requested_documents(app: &tauri::AppHandle, paths: Vec<PathBuf>) {
    // Recorded here, not in the task below: a record made there would race
    // window creation.
    app.state::<AppState>().launch_gate.request_documents(
        paths.iter().map(|path| path.to_string_lossy().to_string()),
        false,
    );
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut opened_any = false;
        for path in paths {
            let mut result = window::create_window_with_file(&app, Some(path.clone()), false).await;
            if result.is_err() {
                // REASON: single retry after a short delay — webview creation
                // can fail transiently.
                sleep(Duration::from_millis(150)).await;
                result = window::create_window_with_file(&app, Some(path.clone()), false).await;
            }
            match result {
                Ok(_) => opened_any = true,
                Err(e) => eprintln!("Failed to open window for {path:?}: {e}"),
            }
        }
        let state = app.state::<AppState>();
        let reclaim = state
            .launch_gate
            .opens_finished(opened_any, |label| state.windows.file_of(label).is_some());
        if let Some(w) = reclaim.and_then(|label| app.get_webview_window(&label)) {
            let _ = w.destroy();
        }
        let _ = menu::rebuild_app_menu(&app);
    });
}

/// The files named on a command line: every argument that is not a flag.
fn document_args(args: &[String]) -> impl Iterator<Item = &String> {
    args.iter().skip(1).filter(|arg| !arg.starts_with('-'))
}

/// A second launch (the Homebrew or PATH command, or the app started again)
/// hands its arguments to this process and exits. It has already created the
/// files that did not exist (see `run`).
fn second_launch(app: &tauri::AppHandle, args: Vec<String>, cwd: String) {
    // Bring the app forward; the windows opened below then appear in front.
    if let Some(w) = app.webview_windows().into_values().next() {
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    let paths: Vec<_> = document_args(&args)
        .map(|arg| paths::resolve_file_path_in(arg, Path::new(&cwd)))
        .collect();
    if !paths.is_empty() {
        // From the main thread: the plugin may call this on an async worker
        // that then blocks until the next launch, and a task spawned there
        // would wait with it.
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || open_requested_documents(&handle, paths));
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let mut documents: Vec<PathBuf> = Vec::new();
    for path in document_args(&args).filter_map(|arg| paths::resolve_file_path(arg)) {
        if !path.exists() {
            if let Err(e) = paths::create_empty_file(&path) {
                eprintln!("Failed to create file from CLI arg {path:?}: {e}");
            }
        }
        documents.push(path);
    }

    let app_state = AppState::default();

    let mut builder = tauri::Builder::default();
    // First of the plugins, so a second launch ends before it does anything
    // else. Not in debug builds, which would hand over to an installed app.
    if !cfg!(debug_assertions) {
        builder = builder.plugin(tauri_plugin_single_instance::init(second_launch));
    }

    builder
        .manage(app_state)
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            io::read_file,
            io::read_file_bytes_b64,
            io::write_file,
            io::is_writable,
            io::format_json_pretty,
            io::render_buffer_to_html,
            io::render_file_to_html,
            export::save_html_export,
            io::resolve_doc_link,
            io::load_doc_asset,
            styles::get_syntax_css,
            styles::get_custom_css,
            styles::open_custom_css,
            io::save_clipboard_image,
            prefs::save_preference_key,
            prefs::get_preferences,
            prefs::get_recent_files,
            broadcast::broadcast_scroll_sync,
            broadcast::broadcast_theme_change,
            broadcast::broadcast_toolbar_density_change,
            broadcast::broadcast_font_size_change,
            broadcast::broadcast_font_family_change,
            broadcast::broadcast_editor_buffer,
            watchers::start_file_watcher,
            watchers::stop_file_watcher,
            workspace::open_folder_dialog,
            workspace::get_workspace_folder,
            workspace::clear_workspace_folder,
            workspace::list_dir,
            workspace::list_workspace_files,
            workspace::search_workspace,
            quit::quit_app,
            quit::set_unsaved,
            quit::ask_unsaved_close,
            window::show_window,
            window::print_current_window,
            window::open_editor_window,
            window::create_new_window_command,
            window::find_viewer,
            window::open_tracked_file,
            window::open_file_dialog,
            window::open_file_in_new_window,
            window::create_new_markdown_file
        ])
        .setup(move |app| {
            app.manage(watchers::FileWatchers::default());

            menu::rebuild_app_menu(app.handle())?;

            #[cfg(target_os = "macos")]
            quit::hook_app_termination(app.handle().clone());

            app.on_menu_event(menu_events::handle);

            if !documents.is_empty() {
                // CLI files open now, before the event loop starts. Recording
                // them makes resolve_startup_windows skip session restore.
                app.handle()
                    .state::<AppState>()
                    .launch_gate
                    .request_documents(
                        documents.iter().map(|p| p.to_string_lossy().to_string()),
                        true,
                    );
                let first = documents.remove(0);
                tauri::async_runtime::block_on(window::create_window_with_file(
                    app.handle(),
                    Some(first),
                    false,
                ))?;
                // No welcome window exists on a CLI launch; this only records
                // that a requested document opened.
                app.handle()
                    .state::<AppState>()
                    .launch_gate
                    .opens_finished(true, |_| false);
                if !documents.is_empty() {
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        // Sequential awaits: windows open in argument order and each
                        // open appends to the session list and recents.
                        for path in documents {
                            if let Err(e) =
                                window::create_window_with_file(&handle, Some(path.clone()), false)
                                    .await
                            {
                                eprintln!("Failed to open window for {path:?}: {e}");
                            }
                        }
                        let _ = menu::rebuild_app_menu(&handle);
                    });
                }
            }

            Ok(())
        })
        .on_window_event(window::on_window_event)
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // Covers app.exit (the Windows Quit item, a quit that waited for
            // editors) and last-window-closed exits. A macOS quit goes straight
            // to RunEvent::Exit; its windows are never closed one by one.
            if matches!(_event, tauri::RunEvent::ExitRequested { .. }) {
                QUITTING.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            // Startup window resolution runs here (not in setup) so any Launch
            // Services file-open delivered via RunEvent::Opened is already known.
            if matches!(_event, tauri::RunEvent::Ready) {
                tauri::async_runtime::spawn(resolve_startup_windows(_app.clone()));
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = _event {
                let paths = urls
                    .iter()
                    .filter_map(|url| paths::resolve_file_path(url.as_ref()))
                    .collect();
                open_requested_documents(_app, paths);
            }
        });
}
