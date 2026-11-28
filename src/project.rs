use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::error::{AppError, Result};

pub const TODO_FILE_NAME: &str = "TODO.md";
pub const HOME_FILE_NAME: &str = "Home.md";
pub const ARCHIVE_FILE_NAME: &str = "Archive.md";
pub const SIDEBAR_FILE_NAME: &str = "_Sidebar.md";
pub const POINTER_FILE_NAME: &str = ".to";
pub const ROOT_SCOPE: &str = "root";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardInfo {
    /// Logical scope name: "root" for root `TODO.md`, or nested dir path like "ios", "ios/v1".
    pub scope: String,
    /// Relative path from `root` using `/` separators, e.g. "TODO.md" or "ios/TODO-ios.md".
    pub rel_path: String,
    /// Absolute path on disk.
    pub path: PathBuf,
}

pub fn todo_file_path(root: &Path) -> PathBuf {
    root.join(TODO_FILE_NAME)
}

pub fn home_file_path(root: &Path) -> PathBuf {
    root.join(HOME_FILE_NAME)
}

pub fn archive_file_path(root: &Path) -> PathBuf {
    root.join(ARCHIVE_FILE_NAME)
}

pub fn sidebar_file_path(root: &Path) -> PathBuf {
    root.join(SIDEBAR_FILE_NAME)
}

/// Normalize a user-supplied scope like "ios/v1/" or "sync" and reject traversal.
pub fn normalize_scope(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(ROOT_SCOPE) || trimmed == "." {
        return Ok(ROOT_SCOPE.to_string());
    }

    let mut parts = Vec::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.starts_with('.') || s.starts_with('_') {
                    return Err(AppError::InvalidArgs(format!(
                        "scope segment `{s}` cannot start with `.` or `_`"
                    )));
                }
                parts.push(s.into_owned());
            }
            Component::CurDir => {}
            _ => {
                return Err(AppError::InvalidArgs(format!(
                    "invalid scope path `{raw}`: must be a relative nested directory path"
                )));
            }
        }
    }

    if parts.is_empty() {
        return Ok(ROOT_SCOPE.to_string());
    }
    Ok(parts.join("/"))
}

/// Compute the canonical file path for a scope inside `root`.
/// - `root` -> `<root>/TODO.md`
/// - `ios` -> `<root>/ios/TODO-ios.md`
/// - `ios/v1` -> `<root>/ios/v1/TODO-ios-v1.md`
///
/// Using `TODO-<slug>.md` guarantees unique filenames across nested directories (GitHub Wiki safe).
pub fn board_path_for_scope(root: &Path, scope: &str) -> Result<PathBuf> {
    let scope = normalize_scope(scope)?;
    if scope == ROOT_SCOPE {
        return Ok(todo_file_path(root));
    }
    let slug = scope.replace('/', "-");
    Ok(root.join(&scope).join(format!("TODO-{slug}.md")))
}

/// Check if a filename is a markdown todo board file.
pub fn is_todo_board_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".md") {
        return false;
    }
    if lower == "todo.md" {
        return true;
    }
    if lower.starts_with("todo-") || lower.ends_with("-todo.md") || lower.ends_with(".todo.md") {
        return true;
    }
    false
}

/// Discover all markdown todo boards under `root` (including nested subdirectories).
/// Skips hidden directories (`.git`, etc.), underscore directories (`_private`), `archive`, `target`, `node_modules`.
pub fn discover_boards(root: &Path) -> Result<Vec<BoardInfo>> {
    let mut files = Vec::new();
    collect_board_files(root, root, &mut files)?;

    // Count how many board files exist per relative directory to disambiguate if needed.
    let mut dir_counts = std::collections::HashMap::<String, usize>::new();
    for rel in &files {
        let dir = rel_dir_string(rel);
        *dir_counts.entry(dir).or_insert(0) += 1;
    }

    let mut boards = Vec::with_capacity(files.len());
    for rel in files {
        let dir = rel_dir_string(&rel);
        let file_name = rel
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(TODO_FILE_NAME);
        let scope = if dir.is_empty() {
            if file_name.eq_ignore_ascii_case(TODO_FILE_NAME) {
                ROOT_SCOPE.to_string()
            } else {
                strip_todo_affixes(file_name)
            }
        } else if dir_counts.get(&dir).copied().unwrap_or(0) == 1 {
            dir.clone()
        } else {
            let suffix = strip_todo_affixes(file_name);
            if suffix == ROOT_SCOPE || suffix.eq_ignore_ascii_case(&dir.replace('/', "-")) {
                dir.clone()
            } else {
                format!("{dir}/{suffix}")
            }
        };

        let rel_path = rel.to_string_lossy().replace('\\', "/");
        boards.push(BoardInfo {
            scope,
            rel_path,
            path: root.join(&rel),
        });
    }

    boards.sort_by(|a, b| {
        let a_is_root = a.scope == ROOT_SCOPE;
        let b_is_root = b.scope == ROOT_SCOPE;
        match (a_is_root, b_is_root) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.scope.cmp(&b.scope).then(a.rel_path.cmp(&b.rel_path)),
        }
    });

    Ok(boards)
}

fn collect_board_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(AppError::Io(err)),
    };

    let mut sorted = Vec::new();
    for entry in entries {
        sorted.push(entry?);
    }
    sorted.sort_by_key(|e| e.file_name());

    for entry in sorted {
        let path = entry.path();
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };

        if name.starts_with('.') || name.starts_with('_') {
            continue;
        }

        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "archive" | "target" | "node_modules") {
                continue;
            }
            collect_board_files(root, &path, out)?;
        } else if file_type.is_file() && is_todo_board_filename(name) {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            out.push(rel);
        }
    }

    Ok(())
}

fn rel_dir_string(rel: &Path) -> String {
    rel.parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn strip_todo_affixes(file_name: &str) -> String {
    let stem = file_name
        .strip_suffix(".md")
        .or_else(|| file_name.strip_suffix(".MD"))
        .unwrap_or(file_name);
    let lower = stem.to_ascii_lowercase();
    let cleaned = if let Some(rest) = lower.strip_prefix("todo-") {
        &stem[stem.len() - rest.len()..]
    } else if let Some(rest) = lower.strip_suffix("-todo") {
        &stem[..rest.len()]
    } else if let Some(rest) = lower.strip_suffix(".todo") {
        &stem[..rest.len()]
    } else {
        stem
    };
    let cleaned = cleaned.trim_matches(|c| c == '-' || c == '_' || c == '.');
    if cleaned.is_empty() {
        ROOT_SCOPE.to_string()
    } else {
        cleaned.to_ascii_lowercase()
    }
}

fn dir_has_any_board(dir: &Path) -> bool {
    if todo_file_path(dir).is_file() {
        return true;
    }
    discover_boards(dir)
        .map(|boards| !boards.is_empty())
        .unwrap_or(false)
}

/// Resolve the `to` root directory directly from target dir, `.to` pointer, or nearest ancestor.
///
/// - If `explicit_dir` is provided (`-C <dir>` or `TO_DIR`), that directory is used
///   directly as the root without walking parent directories.
/// - Otherwise, walk upward from `start`:
///   - If `<dir>/.to` exists, its target path (resolved relative to `<dir>`) is used
///     directly as the root.
///   - If `<dir>/TODO.md` exists (or `<dir>` contains nested boards when directly in `start`),
///     `<dir>` is the root.
pub fn resolve_root(start: &Path, explicit_dir: Option<&Path>) -> Result<PathBuf> {
    if let Some(dir) = explicit_dir {
        let resolved = resolve_relative(start, dir);
        if !resolved.is_dir() {
            return Err(AppError::InvalidTargetDir(resolved));
        }
        if !dir_has_any_board(&resolved) {
            return Err(AppError::TodoNotFound(resolved));
        }
        return Ok(resolved);
    }

    let mut current = start.to_path_buf();
    let mut is_start = true;
    loop {
        let pointer = current.join(POINTER_FILE_NAME);
        if pointer.is_file() {
            let target = read_pointer_dir(&pointer, &current)?;
            if !target.is_dir() {
                return Err(AppError::InvalidTargetDir(target));
            }
            if !dir_has_any_board(&target) {
                return Err(AppError::TodoNotFound(target));
            }
            return Ok(target);
        }

        if todo_file_path(&current).is_file() {
            return Ok(current);
        }

        // If the starting directory itself has nested boards (e.g. only `sync/TODO-sync.md`),
        // treat `start` as the root when no parent `.to` or `TODO.md` claims it.
        if is_start {
            is_start = false;
            if let Ok(boards) = discover_boards(&current) {
                if !boards.is_empty() {
                    // Prefer an ancestor `.to` or `TODO.md` if `start` is actually a nested scope
                    // inside a parent root!
                    if let Some(ancestor_root) = find_ancestor_root(&current) {
                        return Ok(ancestor_root);
                    }
                    return Ok(current);
                }
            }
        }

        if !current.pop() {
            return Err(AppError::TodoNotFound(start.to_path_buf()));
        }
    }
}

fn find_ancestor_root(dir: &Path) -> Option<PathBuf> {
    let mut ancestor = dir.parent()?.to_path_buf();
    loop {
        let pointer = ancestor.join(POINTER_FILE_NAME);
        if pointer.is_file() {
            if let Ok(target) = read_pointer_dir(&pointer, &ancestor) {
                if target.is_dir() && dir_has_any_board(&target) {
                    return Some(target);
                }
            }
        }
        if todo_file_path(&ancestor).is_file() {
            return Some(ancestor);
        }
        if !ancestor.pop() {
            return None;
        }
    }
}

/// Initialize `<target_dir>/TODO.md` (or a nested scope file) with ZERO side effects.
/// Never touches `CLAUDE.md`, `AGENTS.md`, or any other file.
pub fn init_board(
    start: &Path,
    target_dir: Option<&Path>,
    scope: Option<&str>,
) -> Result<(PathBuf, PathBuf)> {
    let root = match target_dir {
        Some(dir) => resolve_relative(start, dir),
        None => start.to_path_buf(),
    };

    if !root.exists() {
        fs::create_dir_all(&root)?;
    } else if !root.is_dir() {
        return Err(AppError::InvalidTargetDir(root));
    }

    let scope = match scope {
        Some(s) => normalize_scope(s)?,
        None => ROOT_SCOPE.to_string(),
    };

    let path = board_path_for_scope(&root, &scope)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    if !path.exists() {
        let heading = if scope == ROOT_SCOPE {
            "# TODO\n".to_string()
        } else {
            format!("# {scope} TODO\n")
        };
        fs::write(&path, heading)?;
    }

    Ok((root, path))
}

/// Ensure a board exists for `scope` inside an existing `root` (creating nested dir & file if needed).
pub fn ensure_scope_board(root: &Path, scope: &str) -> Result<BoardInfo> {
    let scope = normalize_scope(scope)?;
    let boards = discover_boards(root)?;
    if let Some(existing) = boards
        .into_iter()
        .find(|b| b.scope.eq_ignore_ascii_case(&scope))
    {
        return Ok(existing);
    }

    let path = board_path_for_scope(root, &scope)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if !path.exists() {
        let heading = if scope == ROOT_SCOPE {
            "# TODO\n".to_string()
        } else {
            format!("# {scope} TODO\n")
        };
        fs::write(&path, heading)?;
    }

    let rel_path = path
        .strip_prefix(root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");

    Ok(BoardInfo {
        scope,
        rel_path,
        path,
    })
}

pub fn resolve_relative(base: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    }
}

fn read_pointer_dir(pointer_path: &Path, base_dir: &Path) -> Result<PathBuf> {
    let contents = fs::read_to_string(pointer_path)?;
    for raw in contents.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let value = if let Some((key, val)) = line.split_once('=') {
            if key.trim().eq_ignore_ascii_case("dir") || key.trim().eq_ignore_ascii_case("root") {
                val.trim().trim_matches('"').trim_matches('\'')
            } else {
                continue;
            }
        } else {
            line.trim_matches('"').trim_matches('\'')
        };

        if !value.is_empty() {
            return Ok(resolve_relative(base_dir, Path::new(value)));
        }
    }

    Err(AppError::InvalidArgs(format!(
        "pointer file {} is empty; write the target directory path (e.g. `docs/roadmap`)",
        pointer_path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("to-proj-{name}-{unique}"));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn discovers_nested_boards_and_skips_private_and_archive() {
        let temp = TempDir::new("nested");
        fs::write(temp.path.join("TODO.md"), "- [ ] root task\n").unwrap();
        fs::create_dir_all(temp.path.join("sync")).unwrap();
        fs::write(temp.path.join("sync/TODO-sync.md"), "- [ ] sync task\n").unwrap();
        fs::create_dir_all(temp.path.join("ios/v1")).unwrap();
        fs::write(temp.path.join("ios/v1/TODO-ios-v1.md"), "- [ ] ios task\n").unwrap();
        fs::create_dir_all(temp.path.join("_private")).unwrap();
        fs::write(temp.path.join("_private/TODO.md"), "- [ ] secret\n").unwrap();
        fs::create_dir_all(temp.path.join("archive")).unwrap();
        fs::write(temp.path.join("archive/TODO.md"), "- [x] old\n").unwrap();

        let boards = discover_boards(&temp.path).unwrap();
        let scopes: Vec<&str> = boards.iter().map(|b| b.scope.as_str()).collect();
        assert_eq!(scopes, vec!["root", "ios/v1", "sync"]);
    }

    #[test]
    fn finds_parent_root_when_invoked_inside_nested_scope() {
        let temp = TempDir::new("inside-nested");
        fs::write(temp.path.join("TODO.md"), "- [ ] root\n").unwrap();
        let ios = temp.path.join("ios");
        fs::create_dir_all(&ios).unwrap();
        fs::write(ios.join("TODO-ios.md"), "- [ ] ios\n").unwrap();

        let root = resolve_root(&ios, None).unwrap();
        assert_eq!(root, temp.path);
    }

    #[test]
    fn explicit_dir_targets_directly_without_walking_up() {
        let temp = TempDir::new("explicit-no-walk");
        let parent = temp.path.join("workspace");
        let child = parent.join("sub");
        fs::create_dir_all(&child).unwrap();
        fs::write(parent.join("TODO.md"), "- [ ] parent task\n").unwrap();

        let err = resolve_root(&parent, Some(Path::new("sub"))).unwrap_err();
        assert!(matches!(err, AppError::TodoNotFound(_)));
    }

    #[test]
    fn pointer_file_targets_directory_as_root() {
        let temp = TempDir::new("pointer");
        let repo = temp.path.join("flowie");
        let roadmap = repo.join("docs").join("roadmap");
        let nested = repo.join("crates").join("core");
        fs::create_dir_all(&roadmap).unwrap();
        fs::create_dir_all(&nested).unwrap();
        fs::write(repo.join(".to"), "docs/roadmap\n").unwrap();
        fs::create_dir_all(roadmap.join("ios")).unwrap();
        fs::write(roadmap.join("ios/TODO-ios.md"), "- [ ] ship ios\n").unwrap();

        let root = resolve_root(&nested, None).unwrap();
        assert_eq!(root, roadmap);
    }

    #[test]
    fn init_has_zero_side_effects() {
        let temp = TempDir::new("init-clean");
        let (root, path) = init_board(&temp.path, Some(Path::new("docs/roadmap")), Some("ios/v1")).unwrap();
        assert_eq!(root, temp.path.join("docs/roadmap"));
        assert_eq!(path, temp.path.join("docs/roadmap/ios/v1/TODO-ios-v1.md"));
        assert!(path.is_file());
        assert!(!temp.path.join("CLAUDE.md").exists());
        assert!(!temp.path.join("AGENTS.md").exists());
        assert!(!root.join("CLAUDE.md").exists());
        assert!(!root.join("AGENTS.md").exists());
    }
}
