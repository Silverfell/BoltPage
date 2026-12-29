//! Messages one window sends to all of them.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::constants::*;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct ScrollSyncPayload {
    pub source: String,
    pub file_path: String,
    pub kind: String,
    pub line: Option<u32>,
    pub percent: Option<f64>,
}

/// Unsaved editor buffer, broadcast on type (debounced in JS) so previews can
/// render ahead of the autosave/watcher roundtrip.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct EditorBufferPayload {
    pub source: String,
    pub file_path: String,
    pub kind: String,
    pub content: String,
}

#[tauri::command]
pub(crate) fn broadcast_editor_buffer(
    app: AppHandle,
    payload: EditorBufferPayload,
) -> Result<(), String> {
    app.emit(EVENT_EDITOR_BUFFER_CHANGED, &payload)
        .map_err(|e| format!("Failed to broadcast editor buffer: {e}"))
}

#[tauri::command]
pub(crate) fn broadcast_theme_change(app: AppHandle, theme: String) -> Result<(), String> {
    app.emit(EVENT_THEME_CHANGED, &theme)
        .map_err(|e| format!("Failed to broadcast theme change: {e}"))?;
    Ok(())
}

#[tauri::command]
pub(crate) fn broadcast_toolbar_density_change(
    app: AppHandle,
    density: String,
) -> Result<(), String> {
    app.emit(EVENT_TOOLBAR_DENSITY_CHANGED, &density)
        .map_err(|e| format!("Failed to broadcast toolbar density change: {e}"))?;
    Ok(())
}

#[tauri::command]
pub(crate) fn broadcast_font_size_change(app: AppHandle, font_size: u16) -> Result<(), String> {
    app.emit(EVENT_FONT_SIZE_CHANGED, &font_size)
        .map_err(|e| format!("Failed to broadcast font size change: {e}"))?;
    Ok(())
}

#[tauri::command]
pub(crate) fn broadcast_scroll_sync(
    app: AppHandle,
    payload: ScrollSyncPayload,
) -> Result<(), String> {
    app.emit(EVENT_SCROLL_SYNC, &payload)
        .map_err(|e| format!("Failed to broadcast scroll sync: {e}"))
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct FontFamilyPayload {
    pub document: Option<String>,
    pub editor: Option<String>,
}

#[tauri::command]
pub(crate) fn broadcast_font_family_change(
    app: AppHandle,
    payload: FontFamilyPayload,
) -> Result<(), String> {
    app.emit(EVENT_FONT_FAMILY_CHANGED, &payload)
        .map_err(|e| format!("Failed to broadcast font family change: {e}"))?;
    Ok(())
}
