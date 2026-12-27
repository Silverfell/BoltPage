use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, Mutex};
use tokio::time::{sleep, Duration};

use crate::constants::EVENT_FILE_CHANGED;
use crate::io;

// Global file watchers storage with dedup by file path and debounced emits
pub(crate) struct FileWatcherInner {
    watchers: HashMap<String, RecommendedWatcher>,
    /// Stored to keep the channel alive; dropping the sender closes the receiver.
    senders: HashMap<String, mpsc::UnboundedSender<()>>,
    debounce_tasks: HashMap<String, tauri::async_runtime::JoinHandle<()>>,
    subs: HashMap<String, Vec<String>>,
}

pub(crate) struct FileWatchers {
    pub inner: Arc<Mutex<FileWatcherInner>>,
}

impl Default for FileWatchers {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(FileWatcherInner {
                watchers: HashMap::new(),
                senders: HashMap::new(),
                debounce_tasks: HashMap::new(),
                subs: HashMap::new(),
            })),
        }
    }
}

fn is_refresh_relevant_event(kind: &notify::EventKind) -> bool {
    matches!(
        kind,
        notify::EventKind::Modify(_)
            | notify::EventKind::Create(_)
            | notify::EventKind::Remove(_)
            | notify::EventKind::Any
    )
}

fn prune_orphaned_watchers(inner: &mut FileWatcherInner) {
    let mut to_remove = Vec::new();
    for (file, labels) in inner.subs.iter() {
        if labels.is_empty() {
            to_remove.push(file.clone());
        }
    }

    for file in to_remove {
        inner.subs.remove(&file);
        inner.watchers.remove(&file);
        inner.senders.remove(&file);
        if let Some(handle) = inner.debounce_tasks.remove(&file) {
            handle.abort();
        }
    }
}

pub(crate) fn unsubscribe_window_from_all(inner: &mut FileWatcherInner, window_label: &str) {
    for labels in inner.subs.values_mut() {
        labels.retain(|label| label != window_label);
    }
    prune_orphaned_watchers(inner);
}

/// Call `on_change` whenever the document at `path` changes. `real_path` is
/// the file it leads to: for a document opened through a symlink, edits happen
/// in that file's folder and re-pointing the link in the other.
fn watch_file(
    path: PathBuf,
    real_path: PathBuf,
    on_change: impl Fn() + Send + 'static,
) -> Result<RecommendedWatcher, String> {
    let mut folders = vec![path.parent().unwrap_or(&path).to_path_buf()];
    let real_folder = real_path.parent().unwrap_or(&real_path);
    if !io::paths_match(&folders[0], real_folder) {
        folders.push(real_folder.to_path_buf());
    }
    let mut watcher = RecommendedWatcher::new(
        move |res: Result<notify::Event, notify::Error>| {
            if let Ok(event) = res {
                if is_refresh_relevant_event(&event.kind)
                    && (io::event_targets_file(&event.paths, &path)
                        || io::event_targets_file(&event.paths, &real_path))
                {
                    on_change();
                }
            }
        },
        Config::default(),
    )
    .map_err(|e| format!("Failed to create watcher: {e}"))?;
    for folder in &folders {
        watcher
            .watch(folder, RecursiveMode::NonRecursive)
            .map_err(|e| format!("Failed to watch file: {e}"))?;
    }
    Ok(watcher)
}

#[tauri::command]
pub(crate) async fn start_file_watcher(
    app: AppHandle,
    file_path: String,
    window_label: String,
) -> Result<(), String> {
    let real_path = app
        .state::<crate::AppState>()
        .grants
        .authorize(&file_path)?;
    let watchers = app.state::<FileWatchers>();
    let mut inner = watchers.inner.lock().await;
    unsubscribe_window_from_all(&mut inner, &window_label);

    // Register subscription
    let entry = inner.subs.entry(file_path.clone()).or_default();
    if !entry.iter().any(|w| w == &window_label) {
        entry.push(window_label.clone());
    }

    // If watcher already exists for this file, we're done
    if inner.watchers.contains_key(&file_path) {
        return Ok(());
    }

    // Create watcher while holding lock to prevent duplicate creation.
    // Watcher creation is fast (OS notification setup only).
    let (tx, mut rx) = mpsc::unbounded_channel();
    let tx_for_watcher = tx.clone();
    let watcher = watch_file(PathBuf::from(&file_path), real_path, move || {
        let _ = tx_for_watcher.send(());
    })?;

    // Spawn a debounced notifier for this file path
    let app_clone = app.clone();
    let file_key = file_path.clone();
    let handle = tauri::async_runtime::spawn(async move {
        let mut pending_task: Option<tauri::async_runtime::JoinHandle<()>> = None;
        while rx.recv().await.is_some() {
            // Reset debounce timer
            if let Some(h) = pending_task.take() {
                h.abort();
            }
            let app2 = app_clone.clone();
            let file2 = file_key.clone();
            pending_task = Some(tauri::async_runtime::spawn(async move {
                sleep(Duration::from_millis(250)).await;
                // Invalidate any cached HTML for this file
                io::invalidate_cache_for_path(&app2, &file2).await;
                // Every window hears every event, whichever window it is
                // aimed at, so the path tells them whose file changed.
                let _ = app2.emit(EVENT_FILE_CHANGED, &file2);
            }));
        }
    });

    // Store watcher, sender, and debounce task (lock still held)
    inner.watchers.insert(file_path.clone(), watcher);
    inner.senders.insert(file_path.clone(), tx);
    inner.debounce_tasks.insert(file_path.clone(), handle);

    Ok(())
}

#[tauri::command]
pub(crate) async fn stop_file_watcher(app: AppHandle, window_label: String) -> Result<(), String> {
    let watchers = app.state::<FileWatchers>();
    let mut inner = watchers.inner.lock().await;
    unsubscribe_window_from_all(&mut inner, &window_label);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::mpsc::{channel, Receiver};
    use std::time::Duration;

    /// A folder with a document in `real/` and a link to it in `links/`,
    /// watched through the link.
    fn watched_link() -> (PathBuf, RecommendedWatcher, Receiver<()>) {
        let root = std::env::temp_dir().join(format!("boltpage-watch-{}", uuid::Uuid::new_v4()));
        for dir in ["real", "links"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let real = root.join("real/doc.md");
        fs::write(&real, "one").unwrap();
        let link = root.join("links/doc.md");
        symlink(&real, &link).unwrap();

        let (tx, changes) = channel();
        let real = fs::canonicalize(&real).unwrap();
        let watcher = watch_file(link, real, move || {
            let _ = tx.send(());
        })
        .unwrap();
        settle(&changes);
        (root, watcher, changes)
    }

    /// Wait until no more events arrive from what was done so far.
    fn settle(changes: &Receiver<()>) {
        while changes.recv_timeout(Duration::from_millis(700)).is_ok() {}
    }

    fn noticed(changes: &Receiver<()>) -> bool {
        changes.recv_timeout(Duration::from_secs(5)).is_ok()
    }

    #[test]
    fn a_linked_document_is_watched_where_it_really_is() {
        let (root, _watcher, changes) = watched_link();
        let real = root.join("real/doc.md");

        fs::write(&real, "two").unwrap();
        assert!(noticed(&changes), "edited in place");
        settle(&changes);

        // How most editors save: a new file moved over the old one.
        fs::write(root.join("real/doc.tmp"), "three").unwrap();
        fs::rename(root.join("real/doc.tmp"), &real).unwrap();
        assert!(noticed(&changes), "replaced");
        settle(&changes);

        fs::write(root.join("real/other.md"), "x").unwrap();
        assert!(
            changes.recv_timeout(Duration::from_millis(1500)).is_err(),
            "a neighbour is not the document"
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_link_pointed_at_another_file_is_a_change() {
        let (root, _watcher, changes) = watched_link();
        fs::write(root.join("real/next.md"), "next").unwrap();
        let link = root.join("links/doc.md");
        settle(&changes);

        symlink(root.join("real/next.md"), root.join("links/new")).unwrap();
        fs::rename(root.join("links/new"), &link).unwrap();
        assert!(noticed(&changes));

        fs::remove_dir_all(root).unwrap();
    }
}
