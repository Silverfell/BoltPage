//! The stylesheets the preview asks for: syntax colours and the user's own.

use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[tauri::command]
pub(crate) fn get_syntax_css(theme: String) -> Result<String, String> {
    markrust_core::get_syntax_theme_css(&theme)
        .ok_or_else(|| "Failed to generate syntax CSS".to_string())
}

// --- Custom preview CSS ---

const CUSTOM_CSS_FILE: &str = "custom.css";
const CUSTOM_CSS_TEMPLATE: &str = "/* BoltPage custom preview CSS.\n\
   Loaded after the theme styles in every preview window and included in\n\
   HTML export. Scope rules to one theme with [data-theme=\"dark\"] /\n\
   [data-theme=\"drac\"] selectors, or write bare selectors for all themes.\n\
   Reloaded whenever a preview window regains focus. */\n";

fn custom_css_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Failed to resolve config dir: {e}"))?;
    Ok(dir.join(CUSTOM_CSS_FILE))
}

/// The user's custom stylesheet; empty when none has been written yet.
#[tauri::command]
pub(crate) fn get_custom_css(app: AppHandle) -> Result<String, String> {
    let path = custom_css_path(&app)?;
    match fs::read_to_string(&path) {
        Ok(css) => Ok(css),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("Failed to read custom CSS: {e}")),
    }
}

/// Create the custom stylesheet from a commented template if missing, then
/// open it in the system's default editor.
#[tauri::command]
pub(crate) fn open_custom_css(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;

    let path = custom_css_path(&app)?;
    if !path.exists() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        fs::write(&path, CUSTOM_CSS_TEMPLATE)
            .map_err(|e| format!("Failed to create custom CSS: {e}"))?;
    }
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("Failed to open custom CSS: {e}"))
}
