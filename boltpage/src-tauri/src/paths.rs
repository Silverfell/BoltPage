//! Path helpers that need nothing else from the app.

use std::fs;
use std::path::{Path, PathBuf};
use url::Url;

fn file_url_to_path(s: &str) -> Option<PathBuf> {
    let url = Url::parse(s).ok()?;
    if url.scheme() == "file" {
        url.to_file_path().ok()
    } else {
        None
    }
}

pub(crate) fn resolve_file_path(input: &str) -> Option<PathBuf> {
    match std::env::current_dir() {
        Ok(cwd) => Some(resolve_file_path_in(input, &cwd)),
        Err(_) => file_url_to_path(input)
            .or_else(|| Some(PathBuf::from(input)).filter(|path| path.is_absolute())),
    }
}

/// `input`, a path or file URL, made absolute against `cwd`.
pub(crate) fn resolve_file_path_in(input: &str, cwd: &Path) -> PathBuf {
    // Joining an absolute path replaces `cwd`.
    file_url_to_path(input).unwrap_or_else(|| cwd.join(input))
}

pub(crate) fn pathbuf_to_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// The canonical path, or `path` as given for a file that does not exist yet.
pub(crate) fn canonical_or_raw(path: &str) -> String {
    fs::canonicalize(path)
        .map(|p| pathbuf_to_string(&p))
        .unwrap_or_else(|_| path.to_string())
}

/// Create `path` as an empty file, with the folders above it.
pub(crate) fn create_empty_file(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create directories: {e}"))?;
    }
    fs::write(path, "").map_err(|e| format!("Failed to create file: {e}"))
}

pub(crate) fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a_canon), Ok(b_canon)) => a_canon == b_canon,
        _ => false,
    }
}

pub(crate) fn event_targets_file(paths: &[PathBuf], target: &Path) -> bool {
    paths.iter().any(|candidate| paths_match(candidate, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_arguments_resolve_against_the_callers_folder() {
        let cwd = std::env::temp_dir();
        let absolute = cwd.join("b.md");
        assert_eq!(resolve_file_path_in("a.md", &cwd), cwd.join("a.md"));
        assert_eq!(
            resolve_file_path_in(absolute.to_str().unwrap(), Path::new("elsewhere")),
            absolute
        );
        assert_eq!(
            resolve_file_path_in(Url::from_file_path(&absolute).unwrap().as_str(), &cwd),
            absolute
        );
    }
}
