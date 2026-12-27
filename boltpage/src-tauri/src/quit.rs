//! Quitting waits for editors with unsaved text. Cmd+Q, Dock > Quit and
//! logout end a macOS app without closing its windows, and the Windows Quit
//! item exits outright, so either would drop what autosave has not written
//! yet. A quit first closes the editors that hold unsaved text, which saves
//! them (or asks, when saving fails), and happens once the last one is gone.

use std::collections::HashSet;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

use crate::AppState;

#[derive(Default)]
struct State {
    /// Labels of the editors holding text that is not on disk.
    unsaved: HashSet<String>,
    /// A quit is waiting for them to close.
    quitting: bool,
}

#[derive(Default)]
pub(crate) struct QuitGate(Mutex<State>);

impl QuitGate {
    fn set_unsaved(&self, label: &str, unsaved: bool) {
        let mut state = self.0.lock().unwrap();
        if unsaved {
            state.unsaved.insert(label.to_string());
        } else {
            state.unsaved.remove(label);
        }
    }

    /// Ask to quit. Returns the editors that must close first; none means the
    /// app may quit now.
    fn request(&self) -> Vec<String> {
        let mut state = self.0.lock().unwrap();
        state.quitting = !state.unsaved.is_empty();
        state.unsaved.iter().cloned().collect()
    }

    /// The user kept an editor open: the quit is off.
    fn cancel(&self) {
        self.0.lock().unwrap().quitting = false;
    }

    /// A window was destroyed. True when a waiting quit can go ahead.
    pub(crate) fn window_gone(&self, label: &str) -> bool {
        let mut state = self.0.lock().unwrap();
        state.unsaved.remove(label);
        state.quitting && state.unsaved.is_empty()
    }
}

/// True when the app may quit now. Otherwise the editors holding unsaved text
/// have been asked to close, and the app exits once they have.
pub(crate) fn ready_to_quit(app: &AppHandle) -> bool {
    let waiting = app.state::<AppState>().quit.request();
    for label in &waiting {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.close();
        }
    }
    waiting.is_empty()
}

/// Answer `applicationShouldTerminate:`, the one question every macOS quit
/// asks. tao's app delegate does not implement it, so it is added here.
#[cfg(target_os = "macos")]
pub(crate) fn hook_app_termination(app: AppHandle) {
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{class, ffi, msg_send, sel};
    use std::sync::OnceLock;

    static APP: OnceLock<AppHandle> = OnceLock::new();

    extern "C-unwind" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        // NSApplicationTerminateReply
        const CANCEL: usize = 0;
        const NOW: usize = 1;
        match APP.get() {
            Some(app) if !ready_to_quit(app) => CANCEL,
            _ => NOW,
        }
    }

    if APP.set(app).is_err() {
        return;
    }
    // SAFETY: called on the main thread once the app delegate exists. The
    // type encoding matches the function: an unsigned word returned, then
    // self, _cmd and one object.
    unsafe {
        let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![ns_app, delegate];
        let Some(delegate) = delegate.as_ref() else {
            return;
        };
        let imp = std::mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        ffi::class_addMethod(
            std::ptr::from_ref(delegate.class()).cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        );
    }
}

/// The editor in `window` now holds text that is not on disk, or no longer
/// does.
#[tauri::command]
pub(crate) fn set_unsaved(app: AppHandle, window: tauri::Window, unsaved: bool) {
    app.state::<AppState>()
        .quit
        .set_unsaved(window.label(), unsaved);
}

/// Ask whether to close an editor whose text could not be saved. True means
/// discard it; anything else keeps the window and calls off a waiting quit.
#[tauri::command]
pub(crate) async fn confirm_discard(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<bool, String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    const DISCARD: &str = "Discard Changes";
    const KEEP: &str = "Keep Editing";
    // The first button is what Return presses on macOS, and a dialog closed
    // without an answer counts as the second one on Windows: Keep has to be
    // first there and second here.
    const KEEP_FIRST: bool = cfg!(target_os = "macos");

    let state = app.state::<AppState>();
    let name = state
        .windows
        .file_of(window.label())
        .as_deref()
        .map(std::path::Path::new)
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "This document".to_string());
    let (first, second) = if KEEP_FIRST {
        (KEEP, DISCARD)
    } else {
        (DISCARD, KEEP)
    };
    let _ = window.set_focus();
    let dialog = app
        .dialog()
        .message(format!(
            "“{name}” could not be saved. Closing it discards the changes that are not on disk."
        ))
        .title("Close without saving?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            first.to_string(),
            second.to_string(),
        ))
        .parent(&window);
    let chose_first = tauri::async_runtime::spawn_blocking(move || dialog.blocking_show())
        .await
        .map_err(|e| format!("Join error: {e}"))?;
    let discard = chose_first != KEEP_FIRST;
    if !discard {
        state.quit.cancel();
    }
    Ok(discard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quits_at_once_when_everything_is_saved() {
        let quit = QuitGate::default();
        quit.set_unsaved("e1", true);
        quit.set_unsaved("e1", false);
        assert!(quit.request().is_empty());
        // Nothing waits, so a window closing later must not end the app.
        assert!(!quit.window_gone("e1"));
    }

    #[test]
    fn waits_for_the_last_unsaved_editor() {
        let quit = QuitGate::default();
        quit.set_unsaved("e1", true);
        quit.set_unsaved("e2", true);
        assert_eq!(quit.request().len(), 2);
        assert!(!quit.window_gone("e1"));
        assert!(!quit.window_gone("viewer"));
        // Saved while closing, then gone.
        quit.set_unsaved("e2", false);
        assert!(quit.window_gone("e2"));
    }

    #[test]
    fn keeping_an_editor_calls_the_quit_off() {
        let quit = QuitGate::default();
        quit.set_unsaved("e1", true);
        quit.request();
        quit.cancel();
        assert!(!quit.window_gone("e1"));
    }
}
