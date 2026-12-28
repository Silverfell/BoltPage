use crate::constants::*;
use crate::prefs;
use base64::Engine;
use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::AppHandle;
#[cfg(not(target_os = "macos"))]
use tauri::Manager;

/// Encode a file path into an Open Recent menu item id.
fn recent_menu_id(path: &str) -> String {
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(path.as_bytes());
    format!("{MENU_RECENT_PREFIX}{encoded}")
}

/// Decode an Open Recent menu item id back to its file path.
/// Returns None for ids that don't carry the prefix or don't decode.
pub(crate) fn decode_recent_menu_id(id: &str) -> Option<String> {
    let encoded = id.strip_prefix(MENU_RECENT_PREFIX)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// Display label for an Open Recent entry: "name (dir)", with the home
/// directory abbreviated to ~.
fn recent_menu_label(file: &prefs::RecentFile) -> String {
    let name = &file.display_name;
    let dir = match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && file.directory.starts_with(&home) => {
            format!("~{}", &file.directory[home.len()..])
        }
        _ => file.directory.clone(),
    };
    if dir.is_empty() {
        name.clone()
    } else {
        format!("{name} ({dir})")
    }
}

/// Rebuild the whole menu, so Open Recent and the Window list are current.
pub(crate) fn rebuild_app_menu(app: &AppHandle) -> tauri::Result<()> {
    // macOS application menu (mirrors HIG: About, Services, Hide, Quit)
    #[cfg(target_os = "macos")]
    let app_menu = SubmenuBuilder::new(app, "BoltPage")
        .item(&MenuItemBuilder::with_id(MENU_ABOUT, "About BoltPage").build(app)?)
        .separator()
        .item(&PredefinedMenuItem::services(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::hide(app, None)?)
        .item(&PredefinedMenuItem::hide_others(app, None)?)
        .item(&PredefinedMenuItem::show_all(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::quit(app, None)?)
        .build()?;

    // File menu (Quit lives in the app menu on macOS)
    #[allow(unused_mut)]
    let mut file_menu_builder = SubmenuBuilder::new(app, "File")
        .item(
            &MenuItemBuilder::with_id(MENU_NEW_FILE, "New File")
                .accelerator("CmdOrCtrl+N")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_NEW_WINDOW, "New Window")
                .accelerator("CmdOrCtrl+Shift+N")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_OPEN, "Open")
                .accelerator("CmdOrCtrl+O")
                .build(app)?,
        )
        .item(&{
            // Rebuilt with the rest of the menu whenever recents change.
            let mut recent_builder = SubmenuBuilder::new(app, "Open Recent");
            let recents = prefs::recent_files(app);
            for file in &recents {
                recent_builder = recent_builder.item(
                    &MenuItemBuilder::with_id(recent_menu_id(&file.path), recent_menu_label(file))
                        .build(app)?,
                );
            }
            if !recents.is_empty() {
                recent_builder = recent_builder.separator();
            }
            recent_builder
                .item(&MenuItemBuilder::with_id(MENU_RECENT_CLEAR, "Clear Menu").build(app)?)
                .build()?
        })
        .item(
            &MenuItemBuilder::with_id(MENU_OPEN_FOLDER, "Open Folder…")
                .accelerator("CmdOrCtrl+Shift+O")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_PRINT, "Print")
                .accelerator("CmdOrCtrl+P")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_EXPORT_HTML, "Export as HTML...")
                .accelerator("CmdOrCtrl+Shift+E")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_EXPORT_PDF, "Export as PDF...")
                .accelerator("CmdOrCtrl+Shift+P")
                .build(app)?,
        )
        .separator()
        .item(
            &MenuItemBuilder::with_id(MENU_CLOSE, "Close Window")
                .accelerator("CmdOrCtrl+W")
                .build(app)?,
        );

    #[cfg(not(target_os = "macos"))]
    {
        file_menu_builder = file_menu_builder.item(
            &MenuItemBuilder::with_id(MENU_QUIT, "Quit")
                .accelerator("CmdOrCtrl+Q")
                .build(app)?,
        );
    }

    let file_menu = file_menu_builder.build()?;

    // Edit menu: predefined items route through the OS responder chain,
    // giving native Undo/Cut/Copy/Paste/Select All with automatic enable/disable.
    // Undo and Redo have no predefined item on Windows. There they are plain
    // items without an accelerator, which would take Ctrl+Z from text fields.
    #[cfg(target_os = "macos")]
    let (undo, redo) = (
        PredefinedMenuItem::undo(app, None)?,
        PredefinedMenuItem::redo(app, None)?,
    );
    #[cfg(not(target_os = "macos"))]
    let (undo, redo) = (
        MenuItemBuilder::with_id(MENU_UNDO, "Undo").build(app)?,
        MenuItemBuilder::with_id(MENU_REDO, "Redo").build(app)?,
    );
    let palette_label = if cfg!(target_os = "macos") {
        "Command Palette…  ⌘K ⌘P"
    } else {
        "Command Palette…  Ctrl+K Ctrl+P"
    };
    let edit_menu = SubmenuBuilder::new(app, "Edit")
        .item(&undo)
        .item(&redo)
        .separator()
        .item(&PredefinedMenuItem::cut(app, None)?)
        .item(&PredefinedMenuItem::copy(app, None)?)
        .item(&PredefinedMenuItem::paste(app, None)?)
        .item(&PredefinedMenuItem::select_all(app, None)?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(MENU_FIND, "Find...")
                .accelerator("CmdOrCtrl+F")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_FIND_NEXT, "Find Next")
                .accelerator("CmdOrCtrl+G")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_FIND_PREV, "Find Previous")
                .accelerator("Shift+CmdOrCtrl+G")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_FIND_USE_SELECTION, "Use Selection for Find")
                .accelerator("CmdOrCtrl+E")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_FIND_REPLACE, "Find and Replace...")
                .accelerator("CmdOrCtrl+Alt+F")
                .build(app)?,
        )
        .separator()
        .item(&MenuItemBuilder::with_id(MENU_COMMAND_PALETTE, palette_label).build(app)?);
    #[cfg(target_os = "macos")]
    let edit_menu = edit_menu.item(
        &SubmenuBuilder::new(app, "Speech")
            .item(&PredefinedMenuItem::start_speaking(app, None)?)
            .item(&PredefinedMenuItem::stop_speaking(app, None)?)
            .build()?,
    );
    let edit_menu = edit_menu.build()?;

    // Format menu: text-editing shortcuts routed through the focused editor
    // window via emit events. Items are globally visible but JS listeners
    // gate on window focus + window-type.
    let format_menu = SubmenuBuilder::new(app, "Format")
        .item(
            &MenuItemBuilder::with_id(MENU_FORMAT_BOLD, "Bold")
                .accelerator("CmdOrCtrl+B")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_FORMAT_ITALIC, "Italic")
                .accelerator("CmdOrCtrl+I")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_FORMAT_LINK, "Insert Link…")
                .accelerator("CmdOrCtrl+Shift+U")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id(MENU_FORMAT_STRIKE, "Strikethrough")
                .accelerator("CmdOrCtrl+Shift+K")
                .build(app)?,
        )
        .build()?;

    // Window menu. macOS lists the open windows itself (see the end of this
    // function); elsewhere the list is built here.
    let window_menu_builder =
        SubmenuBuilder::new(app, "Window").item(&PredefinedMenuItem::minimize(app, None)?);
    #[cfg(target_os = "macos")]
    let window_menu_builder = window_menu_builder
        .item(&PredefinedMenuItem::zoom(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::bring_all_to_front(app, None)?);
    #[cfg(not(target_os = "macos"))]
    let window_menu_builder = {
        let mut builder = window_menu_builder.separator();
        for (label, window) in app.webview_windows() {
            let title = window.title().unwrap_or_else(|_| "Untitled".to_string());
            let window_id = format!("{MENU_WINDOW_PREFIX}{label}");
            builder = builder.item(&MenuItemBuilder::with_id(&window_id, &title).build(app)?);
        }
        builder
    };
    let window_menu = window_menu_builder.build()?;

    // Help menu (About lives in the app menu on macOS)
    #[allow(unused_mut)]
    let mut help_menu_builder = SubmenuBuilder::new(app, "Help");

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        help_menu_builder = help_menu_builder
            .item(&MenuItemBuilder::with_id(MENU_SETUP_CLI, "Setup CLI Access...").build(app)?);
    }

    #[cfg(not(target_os = "macos"))]
    {
        help_menu_builder = help_menu_builder
            .item(&MenuItemBuilder::with_id(MENU_ABOUT, "About BoltPage").build(app)?);
    }

    let help_menu = help_menu_builder.build()?;

    let mut menu_builder = MenuBuilder::new(app);

    #[cfg(target_os = "macos")]
    {
        menu_builder = menu_builder.item(&app_menu);
    }

    let menu = menu_builder
        .item(&file_menu)
        .item(&edit_menu)
        .item(&format_menu)
        .item(&window_menu)
        .item(&help_menu)
        .build()?;
    app.set_menu(menu)?;
    // Only a menu that is already in the menu bar can take this role.
    #[cfg(target_os = "macos")]
    window_menu.set_as_windows_menu_for_nsapp()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_menu_id_round_trips() {
        let path = "/Users/someone/notes/a file with spaces.md";
        let id = recent_menu_id(path);
        assert!(id.starts_with(MENU_RECENT_PREFIX));
        assert_eq!(decode_recent_menu_id(&id), Some(path.to_string()));
        // The Clear id must never decode as a path.
        assert_eq!(decode_recent_menu_id(MENU_RECENT_CLEAR), None);
        assert_eq!(decode_recent_menu_id("other-id"), None);
    }
}
