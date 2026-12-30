use base64::Engine;
use lru::LruCache;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager};

use crate::constants::EVENT_FILE_CHANGED;
use crate::paths::pathbuf_to_string;
use crate::AppState;

/// Ask where to save a file. `filters` are names with their extensions; the
/// first extension completes a name typed without one.
pub(crate) async fn pick_save_path(
    app: &AppHandle,
    filters: &'static [(&str, &[&str])],
) -> Result<Option<PathBuf>, String> {
    use tauri_plugin_dialog::DialogExt;

    let app = app.clone();
    let picked = off_main_thread(move || {
        let dialog = filters
            .iter()
            .fold(app.dialog().file(), |dialog, (name, extensions)| {
                dialog.add_filter(*name, extensions)
            });
        Ok(dialog.blocking_save_file())
    })
    .await?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let mut path = picked
        .into_path()
        .map_err(|e| format!("Failed to resolve path: {e}"))?;
    if path.extension().is_none() {
        path.set_extension(filters[0].1[0]);
    }
    Ok(Some(path))
}

/// Resolve a relative link clicked in the preview and grant access to the
/// target so the subsequent open passes authorization. Returns the canonical
/// absolute path to open.
#[tauri::command]
pub(crate) fn resolve_doc_link(
    app: AppHandle,
    base: String,
    href: String,
) -> Result<String, String> {
    let grants = &app.state::<AppState>().grants;
    let canonical =
        grants.authorize_relative(&base, &href, &crate::workspace::WORKSPACE_EXTENSIONS)?;
    let canonical_str = pathbuf_to_string(&canonical);
    grants.grant_path(&canonical_str);
    Ok(canonical_str)
}

// --- Document assets (local images) ---

/// Extensions embeddable as data: URIs in the preview and HTML export.
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif",
];

/// Refuse to embed images beyond this size; data URIs inflate by ~33% and
/// travel over IPC.
const MAX_ASSET_BYTES: u64 = 20 * 1024 * 1024;

fn mime_for_ext(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct DocAsset {
    pub mime: String,
    pub data_b64: String,
}

/// Validate + read an image referenced by a document. Blocking (fs reads);
/// call from spawn_blocking in async contexts.
pub(crate) fn doc_asset_payload(
    app: &AppHandle,
    base: &str,
    src: &str,
) -> Result<(String, String), String> {
    let canonical =
        app.state::<AppState>()
            .grants
            .authorize_relative(base, src, IMAGE_EXTENSIONS)?;
    let meta = fs::metadata(&canonical).map_err(|e| format!("Failed to stat image: {e}"))?;
    if meta.len() > MAX_ASSET_BYTES {
        return Err("Image exceeds the 20 MB embed limit".to_string());
    }
    let ext = canonical
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    let bytes = fs::read(&canonical).map_err(|e| format!("Failed to read image: {e}"))?;
    Ok((
        mime_for_ext(&ext).to_string(),
        base64::engine::general_purpose::STANDARD.encode(bytes),
    ))
}

#[tauri::command]
pub(crate) async fn load_doc_asset(
    app: AppHandle,
    base: String,
    src: String,
) -> Result<DocAsset, String> {
    off_main_thread(move || {
        doc_asset_payload(&app, &base, &src).map(|(mime, data_b64)| DocAsset { mime, data_b64 })
    })
    .await
}

// --- Cache ---

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey {
    pub path: String,
    pub size: u64,
    pub mtime_secs: u64,
}

fn remove_cache_entries_for_path(cache: &mut LruCache<CacheKey, String>, file_path: &str) {
    let keys_to_remove: Vec<CacheKey> = cache
        .iter()
        .filter(|(k, _)| k.path == file_path)
        .map(|(k, _)| k.clone())
        .collect();

    for key in keys_to_remove {
        cache.pop(&key);
    }
}

pub(crate) async fn invalidate_cache_for_path(app: &AppHandle, file_path: &str) {
    if let Some(state) = app.try_state::<AppState>() {
        let mut cache = state.html_cache.write().await;
        remove_cache_entries_for_path(&mut cache, file_path);
    }
}

// --- Atomic write ---

#[cfg(not(target_os = "windows"))]
fn replace_file_atomically(temp_path: &Path, target_path: &Path) -> Result<(), String> {
    fs::rename(temp_path, target_path).map_err(|e| format!("Failed to replace file: {e}"))
}

#[cfg(target_os = "windows")]
fn replace_file_atomically(temp_path: &Path, target_path: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn encode_wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    let temp_wide = encode_wide(temp_path.as_os_str());
    let target_wide = encode_wide(target_path.as_os_str());
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    let success = unsafe { MoveFileExW(temp_wide.as_ptr(), target_wide.as_ptr(), flags) };
    if success != 0 {
        Ok(())
    } else {
        Err(format!(
            "Failed to replace file: {}",
            std::io::Error::last_os_error()
        ))
    }
}

/// Give the replacement file what a fresh file lacks: the extended attributes
/// (Finder tags and comments), the access list and the creation date.
#[cfg(target_os = "macos")]
fn copy_file_identity(from: &Path, to: &Path, to_file: &fs::File, metadata: &fs::Metadata) {
    use std::ffi::CString;
    use std::os::macos::fs::FileTimesExt;
    use std::os::unix::ffi::OsStrExt;

    if let (Ok(from), Ok(to)) = (
        CString::new(from.as_os_str().as_bytes()),
        CString::new(to.as_os_str().as_bytes()),
    ) {
        // SAFETY: both paths are NUL-terminated and outlive the call; a null
        // state is what copyfile(3) takes for a one-off copy.
        let status = unsafe {
            libc::copyfile(
                from.as_ptr(),
                to.as_ptr(),
                std::ptr::null_mut(),
                libc::COPYFILE_XATTR | libc::COPYFILE_ACL,
            )
        };
        // Not every volume stores these; the text still has to be saved.
        if status != 0 {
            eprintln!(
                "Failed to copy file attributes: {}",
                std::io::Error::last_os_error()
            );
        }
    }
    if let Ok(created) = metadata.created() {
        let _ = to_file.set_times(fs::FileTimes::new().set_created(created));
    }
}

fn atomic_write_file(path: &Path, content: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Cannot write file without a parent directory".to_string())?;
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "Cannot write file with a non-UTF-8 name".to_string())?;
    let metadata = fs::metadata(path).map_err(|e| format!("Failed to stat file: {e}"))?;

    // Replacing a hard-linked file would split it from its other names, so it
    // is written in place, giving up the all-or-nothing replace.
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&metadata) > 1 {
        return fs::write(path, content).map_err(|e| format!("Failed to write file: {e}"));
    }

    let temp_path = parent.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));

    let result = (|| -> Result<(), String> {
        let mut temp_file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
            .map_err(|e| format!("Failed to create temp file: {e}"))?;
        temp_file
            .write_all(content.as_bytes())
            .map_err(|e| format!("Failed to write temp file: {e}"))?;
        #[cfg(target_os = "macos")]
        copy_file_identity(path, &temp_path, &temp_file, &metadata);
        temp_file
            .sync_all()
            .map_err(|e| format!("Failed to flush temp file: {e}"))?;
        drop(temp_file);

        fs::set_permissions(&temp_path, metadata.permissions())
            .map_err(|e| format!("Failed to preserve file permissions: {e}"))?;
        replace_file_atomically(&temp_path, path)?;

        if let Ok(parent_dir) = fs::File::open(parent) {
            let _ = parent_dir.sync_all();
        }

        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }

    result
}

// --- Tauri commands: file I/O ---

/// Held while a save writes. A file with several hard links is written in
/// place, and a read halfway through would return part of the text.
static SAVING: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn read_text(path: &Path) -> Result<String, String> {
    let _no_save = SAVING.read().expect("save lock poisoned");
    fs::read_to_string(path).map_err(|e| format!("Failed to read file: {e}"))
}

/// Run `work` on a blocking thread, so a large file or a slow disk does not
/// freeze every window.
pub(crate) async fn off_main_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| format!("Join error: {e}"))?
}

#[tauri::command]
pub(crate) async fn read_file(app: AppHandle, path: String) -> Result<String, String> {
    let canonical = app.state::<AppState>().grants.authorize(&path)?;
    off_main_thread(move || read_text(&canonical)).await
}

#[tauri::command]
pub(crate) async fn read_file_bytes_b64(app: AppHandle, path: String) -> Result<String, String> {
    let canonical = app.state::<AppState>().grants.authorize(&path)?;
    off_main_thread(move || {
        fs::read(&canonical)
            .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))
            .map_err(|e| format!("Failed to read file bytes: {e}"))
    })
    .await
}

/// Write `content` over an existing file. False, with nothing written, when
/// the file no longer holds `expected`: another program changed it.
fn replace_text(path: &Path, content: &str, expected: Option<&str>) -> Result<bool, String> {
    if !path.exists() {
        return Err("File does not exist. Use create to make new files.".to_string());
    }
    let _saving = SAVING.write().expect("save lock poisoned");
    if let Some(expected) = expected {
        let current = fs::read(path).map_err(|e| format!("Failed to read file: {e}"))?;
        if current != expected.as_bytes() {
            return Ok(false);
        }
    }
    atomic_write_file(path, content)?;
    Ok(true)
}

#[tauri::command]
pub(crate) async fn write_file(
    app: AppHandle,
    path: String,
    content: String,
    expected: Option<String>,
) -> Result<bool, String> {
    let canonical = app.state::<AppState>().grants.authorize(&path)?;
    let written =
        off_main_thread(move || replace_text(&canonical, &content, expected.as_deref())).await?;
    if !written {
        return Ok(false);
    }
    invalidate_cache_for_path(&app, &path).await;
    // At once, where the watcher takes a moment and may miss a network volume.
    let _ = app.emit(EVENT_FILE_CHANGED, &path);
    Ok(true)
}

#[tauri::command]
pub(crate) fn is_writable(app: AppHandle, path: String) -> Result<bool, String> {
    let canonical = app.state::<AppState>().grants.authorize(&path)?;
    match fs::OpenOptions::new().write(true).open(&canonical) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Ok(false),
        Err(e) => Err(format!("Failed to check writability: {e}")),
    }
}

#[tauri::command]
pub(crate) async fn format_json_pretty(content: String) -> Result<String, String> {
    off_main_thread(move || markrust_core::format_json(&content)).await
}

// --- Tauri commands: rendering ---

/// Render an unsaved editor buffer. `kind` is one of the frontend's KIND_*
/// names, each of which is also a file extension of that kind.
#[tauri::command]
pub(crate) async fn render_buffer_to_html(kind: String, content: String) -> Result<String, String> {
    let kind = markrust_core::Kind::from_extension(&kind)
        .ok_or_else(|| format!("Unsupported document kind: {kind}"))?;
    off_main_thread(move || markrust_core::render(kind, &content)).await
}

#[tauri::command]
pub(crate) async fn render_file_to_html(app: AppHandle, path: String) -> Result<String, String> {
    use std::time::UNIX_EPOCH;

    let read_path = app.state::<AppState>().grants.authorize(&path)?;

    let ext = Path::new(&path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let kind = markrust_core::Kind::from_extension(ext)
        .ok_or_else(|| format!("Unsupported file extension: .{}", ext.to_lowercase()))?;

    let (size, mtime_secs, raw_content) = off_main_thread(move || {
        let meta = fs::metadata(&read_path).map_err(|e| format!("Failed to stat file: {e}"))?;
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Ok((meta.len(), mtime_secs, read_text(&read_path)?))
    })
    .await?;

    let key = CacheKey {
        path: path.clone(),
        size,
        mtime_secs,
    };

    if let Some(state) = app.try_state::<AppState>() {
        let mut cache = state.html_cache.write().await;
        if let Some(cached) = cache.get(&key).cloned() {
            return Ok(cached);
        }
    }

    let html = off_main_thread(move || markrust_core::render(kind, &raw_content)).await?;

    if let Some(state) = app.try_state::<AppState>() {
        let mut cache = state.html_cache.write().await;
        cache.put(key, html.clone());
    }

    Ok(html)
}

// --- Pasted images ---

const MAX_PASTED_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// Sniff the pasted payload's real format from magic bytes; the extension the
/// file gets on disk comes from here, never from the caller-supplied mime.
fn sniff_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Save a clipboard image next to the document (`assets/img-<uuid8>.<ext>`)
/// and return the relative path to insert into the markdown.
#[tauri::command]
pub(crate) async fn save_clipboard_image(
    app: AppHandle,
    doc_path: String,
    data_b64: String,
) -> Result<String, String> {
    app.state::<AppState>().grants.authorize(&doc_path)?;
    let doc = PathBuf::from(&doc_path);
    let ext_ok = doc
        .extension()
        .and_then(|e| e.to_str())
        .and_then(markrust_core::Kind::from_extension)
        == Some(markrust_core::Kind::Markdown);
    if !ext_ok {
        return Err("Images can only be pasted into Markdown files".to_string());
    }
    if !doc.is_file() {
        return Err("Document does not exist on disk".to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_b64)
        .map_err(|e| format!("Invalid image data: {e}"))?;
    if bytes.len() > MAX_PASTED_IMAGE_BYTES {
        return Err("Pasted image exceeds the 10 MB limit".to_string());
    }
    let Some(img_ext) = sniff_image_ext(&bytes) else {
        return Err("Unsupported clipboard image format (PNG/JPEG/GIF/WebP)".to_string());
    };
    let parent = doc
        .parent()
        .ok_or_else(|| "Document has no parent directory".to_string())?
        .to_path_buf();
    off_main_thread(move || {
        let assets = parent.join("assets");
        fs::create_dir_all(&assets).map_err(|e| format!("Failed to create assets folder: {e}"))?;
        // A few attempts in case of a uuid-prefix collision; create_new never
        // clobbers an existing file.
        for _ in 0..4 {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let name = format!("img-{}.{img_ext}", &id[..8]);
            let target = assets.join(&name);
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
            {
                Ok(mut f) => {
                    f.write_all(&bytes)
                        .map_err(|e| format!("Failed to write image: {e}"))?;
                    return Ok(format!("assets/{name}"));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Failed to create image file: {e}")),
            }
        }
        Err("Failed to allocate an image filename".to_string())
    })
    .await
}

// --- Tests ---

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::num::NonZeroUsize;

    fn unique_temp_dir() -> PathBuf {
        let dir = env::temp_dir().join(format!("boltpage-tests-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn remove_cache_entries_for_path_removes_all_versions() {
        let mut cache = LruCache::new(NonZeroUsize::new(8).unwrap());
        let key_a1 = CacheKey {
            path: "/tmp/a.md".to_string(),
            size: 10,
            mtime_secs: 1,
        };
        let key_a2 = CacheKey {
            path: "/tmp/a.md".to_string(),
            size: 11,
            mtime_secs: 2,
        };
        let key_b = CacheKey {
            path: "/tmp/b.md".to_string(),
            size: 20,
            mtime_secs: 1,
        };

        cache.put(key_a1.clone(), "old".to_string());
        cache.put(key_a2.clone(), "new".to_string());
        cache.put(key_b.clone(), "other".to_string());

        remove_cache_entries_for_path(&mut cache, "/tmp/a.md");

        assert!(cache.get(&key_a1).is_none());
        assert!(cache.get(&key_a2).is_none());
        assert_eq!(cache.get(&key_b).cloned(), Some("other".to_string()));
    }

    #[test]
    fn sniff_image_ext_recognizes_formats() {
        assert_eq!(
            sniff_image_ext(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00]),
            Some("png")
        );
        assert_eq!(sniff_image_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(sniff_image_ext(b"GIF89a..."), Some("gif"));
        assert_eq!(
            sniff_image_ext(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some("webp")
        );
        assert_eq!(sniff_image_ext(b"plain text"), None);
        assert_eq!(sniff_image_ext(b""), None);
        // Truncated RIFF header must not panic.
        assert_eq!(sniff_image_ext(b"RIFF\x00\x00"), None);
    }

    #[test]
    fn replace_text_refuses_when_the_file_changed() {
        let dir = unique_temp_dir();
        let path = dir.join("a.md");
        fs::write(&path, "other").unwrap();
        assert_eq!(replace_text(&path, "mine", Some("original")), Ok(false));
        assert_eq!(fs::read_to_string(&path).unwrap(), "other");
        fs::write(&path, [0xff, 0xfe]).unwrap();
        assert_eq!(replace_text(&path, "mine", Some("original")), Ok(false));
        assert_eq!(replace_text(&path, "mine", None), Ok(true));
        assert_eq!(replace_text(&path, "mine 2", Some("mine")), Ok(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine 2");
        fs::remove_dir_all(&dir).unwrap();
        assert!(replace_text(&path, "mine", None).is_err());
    }

    #[test]
    fn atomic_write_file_replaces_contents() {
        let dir = unique_temp_dir();
        let path = dir.join("sample.md");
        fs::write(&path, "before").unwrap();

        atomic_write_file(&path, "after").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "after");

        let leftovers: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|value| value.path()))
            .filter(|candidate| {
                candidate
                    .file_name()
                    .and_then(|value| value.to_str())
                    .map(|value| value.contains(".tmp"))
                    .unwrap_or(false)
            })
            .collect();
        assert!(leftovers.is_empty());

        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_hard_links_together() {
        let dir = unique_temp_dir();
        let (path, other) = (dir.join("a.md"), dir.join("b.md"));
        fs::write(&path, "before").unwrap();
        fs::hard_link(&path, &other).unwrap();

        atomic_write_file(&path, "after").unwrap();

        assert_eq!(fs::read_to_string(&other).unwrap(), "after");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn saving_keeps_finder_tags_and_creation_date() {
        use std::os::macos::fs::FileTimesExt;
        use std::process::Command;
        use std::time::{Duration, SystemTime};

        const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
        let dir = unique_temp_dir();
        let path = dir.join("tagged.md");
        fs::write(&path, "before").unwrap();
        let created = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_times(fs::FileTimes::new().set_created(created))
            .unwrap();
        let xattr = |args: &[&str]| {
            let out = Command::new("xattr").args(args).arg(&path).output();
            String::from_utf8(out.unwrap().stdout).unwrap()
        };
        xattr(&["-w", TAGS, "red"]);

        atomic_write_file(&path, "after").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "after");
        assert_eq!(xattr(&["-p", TAGS]).trim(), "red");
        let metadata = fs::metadata(&path).unwrap();
        assert_eq!(metadata.created().unwrap(), created);
        // A save is still a modification.
        assert!(metadata.modified().unwrap().elapsed().unwrap() < Duration::from_secs(60));
        fs::remove_dir_all(dir).unwrap();
    }
}
