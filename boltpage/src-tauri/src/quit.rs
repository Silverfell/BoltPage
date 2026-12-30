//! Quitting waits for editors with unsaved text. Cmd+Q, Dock > Quit and
//! logout end a macOS app without closing its windows, and the Windows Quit
//! item exits outright, so either would drop what autosave has not written
//! yet. A quit first closes the editors that hold unsaved text, which saves
//! them (or asks, when saving fails), and happens once the last one is gone.

use std::collections::HashSet;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};

use crate::io::off_main_thread;
use crate::AppState;

#[derive(Default)]
struct State {
    /// Labels of the editors holding text that is not on disk.
    unsaved: HashSet<String>,
    /// The editors a quit is waiting for; none when no quit is under way.
    waiting: HashSet<String>,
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
        state.waiting = state.unsaved.clone();
        state.waiting.iter().cloned().collect()
    }

    /// The user kept an editor open: the quit is off.
    fn cancel(&self) {
        self.0.lock().unwrap().waiting.clear();
    }

    /// A window was destroyed. True when it was the last one a quit waited
    /// for; another editor may hold unsaved text by now, so ask again.
    pub(crate) fn window_gone(&self, label: &str) -> bool {
        let mut state = self.0.lock().unwrap();
        state.unsaved.remove(label);
        state.waiting.remove(label) && state.waiting.is_empty()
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

/// Quit as soon as no editor holds unsaved text: the Quit item of the menu on
/// Windows, and its shortcut, which the pages handle.
#[tauri::command]
pub(crate) fn quit_app(app: AppHandle) {
    if ready_to_quit(&app) {
        app.exit(0);
    }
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

/// Why a closing editor still holds unsaved text.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Unsaved {
    /// Writing the file failed.
    Failed,
    /// Another program changed the file meanwhile.
    Conflict,
}

impl Unsaved {
    const DISCARD: &'static str = "Discard Changes";
    const KEEP: &'static str = "Keep Editing";

    fn question(self, name: &str) -> String {
        match self {
            Self::Failed => format!(
                "“{name}” could not be saved. Closing it discards the changes that are not on disk."
            ),
            Self::Conflict => format!(
                "Another program changed “{name}”. Overwriting it with your text drops that change; closing without saving drops yours."
            ),
        }
    }

    fn save_label(self) -> &'static str {
        match self {
            Self::Failed => "Try Again",
            Self::Conflict => "Overwrite",
        }
    }

    /// Only a click on Discard Changes may give the text up.
    fn choice(self, answer: &MessageDialogResult) -> CloseChoice {
        match answer {
            MessageDialogResult::Custom(label) if label == self.save_label() => CloseChoice::Retry,
            MessageDialogResult::Custom(label) if label == Self::DISCARD => CloseChoice::Discard,
            _ => CloseChoice::Keep,
        }
    }
}

/// What to do with a closing editor that holds unsaved text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CloseChoice {
    Retry,
    Discard,
    Keep,
}

/// Ask what to do with an editor that is closing with unsaved text. Keeping it
/// calls off a waiting quit.
#[tauri::command]
pub(crate) async fn ask_unsaved_close(
    app: AppHandle,
    window: tauri::WebviewWindow,
    reason: Unsaved,
) -> Result<CloseChoice, String> {
    let state = app.state::<AppState>();
    let name = state
        .windows
        .file_of(window.label())
        .as_deref()
        .map(std::path::Path::new)
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "This document".to_string());
    let _ = window.set_focus();
    let dialog = app
        .dialog()
        .message(reason.question(&name))
        .title("Close without saving?")
        .kind(MessageDialogKind::Warning)
        // Return presses the first button, and a dialog closed without an
        // answer counts as the last one.
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            reason.save_label().to_string(),
            Unsaved::DISCARD.to_string(),
            Unsaved::KEEP.to_string(),
        ))
        .parent(&window);
    let answer = off_main_thread(move || Ok(dialog.blocking_show_with_result())).await?;
    let choice = reason.choice(&answer);
    if choice == CloseChoice::Keep {
        state.quit.cancel();
    }
    Ok(choice)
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
    fn text_typed_during_a_quit_is_asked_about_and_leaves_nothing_armed() {
        let quit = QuitGate::default();
        quit.set_unsaved("a", true);
        assert_eq!(quit.request(), ["a"]);
        quit.set_unsaved("b", true);
        assert!(quit.window_gone("a"));
        // The caller asks again, which now waits for b.
        assert_eq!(quit.request(), ["b"]);
        quit.cancel();
        quit.set_unsaved("b", false);
        assert!(!quit.window_gone("viewer"));
        assert!(!quit.window_gone("b"));
    }

    #[test]
    fn keeping_an_editor_calls_the_quit_off() {
        let quit = QuitGate::default();
        quit.set_unsaved("e1", true);
        quit.request();
        quit.cancel();
        assert!(!quit.window_gone("e1"));
    }

    #[test]
    fn only_discard_changes_gives_the_text_up() {
        let answer = |reason: Unsaved, label: &str| {
            reason.choice(&MessageDialogResult::Custom(label.to_string()))
        };
        for (reason, save) in [
            (Unsaved::Failed, "Try Again"),
            (Unsaved::Conflict, "Overwrite"),
        ] {
            assert_eq!(answer(reason, save), CloseChoice::Retry);
            assert_eq!(answer(reason, "Discard Changes"), CloseChoice::Discard);
            assert_eq!(answer(reason, "Keep Editing"), CloseChoice::Keep);
        }
        for unlabelled in [
            MessageDialogResult::Cancel,
            MessageDialogResult::No,
            MessageDialogResult::Yes,
            MessageDialogResult::Ok,
        ] {
            assert_eq!(Unsaved::Failed.choice(&unlabelled), CloseChoice::Keep);
        }
    }
}
