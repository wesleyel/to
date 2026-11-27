use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{AppError, Result};
use crate::project::{
    archive_file_path, home_file_path, is_todo_board_filename, sidebar_file_path, BoardInfo,
    ARCHIVE_FILE_NAME, HOME_FILE_NAME, ROOT_SCOPE,
};
use crate::todo::{atomic_write, write_task_markdown, Task, TodoList};

pub const HOME_START_MARKER: &str = "<!-- to:home:start -->";
pub const HOME_END_MARKER: &str = "<!-- to:home:end -->";
pub const SIDEBAR_START_MARKER: &str = "<!-- to:sidebar:start -->";
pub const SIDEBAR_END_MARKER: &str = "<!-- to:sidebar:end -->";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeSyncStatus {
    Updated,
    Created,
    SkippedNoHome,
    SkippedNoMarkers,
}

pub struct BoardSnapshot<'a> {
    pub info: &'a BoardInfo,
    pub list: &'a TodoList,
}

pub fn today_iso_date() -> String {
    if let Ok(output) = Command::new("date").arg("+%Y-%m-%d").output() {
        if output.status.success() {
            let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
                return s;
            }
        }
    }
    utc_iso_date_now()
}

fn utc_iso_date_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Append archived tasks (including subtasks and long notes) to `Archive.md` under `## YYYY-MM-DD`.
pub fn append_archive(
    archive_path: &Path,
    scope: &str,
    tasks: &[Task],
    date: &str,
) -> Result<()> {
    if tasks.is_empty() {
        return Ok(());
    }

    if let Some(parent) = archive_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut rendered_block = String::new();
    for task in tasks {
        let mut cloned = task.clone();
        cloned.done = true;
        if scope != ROOT_SCOPE && cloned.indent == 0 {
            let scope_tag = format!("[{scope}] ");
            if !cloned.text.starts_with(&scope_tag) {
                cloned.text = format!("{scope_tag}{}", cloned.text);
            }
        }
        write_task_markdown(&mut rendered_block, &cloned, cloned.indent);
    }

    let date_heading = format!("## {date}");

    if !archive_path.exists() {
        let content = format!("# Archive\n\n{date_heading}\n\n{rendered_block}");
        return atomic_write(archive_path, &content);
    }

    let existing = fs::read_to_string(archive_path)?;
    let updated = insert_under_date_heading(&existing, &date_heading, &rendered_block);
    atomic_write(archive_path, &updated)
}

fn insert_under_date_heading(existing: &str, date_heading: &str, block: &str) -> String {
    let lines: Vec<&str> = existing.lines().collect();
    if let Some(heading_idx) = lines.iter().position(|line| line.trim() == date_heading) {
        // Find end of this date section (next `## ` heading or EOF).
        let section_end = lines
            .iter()
            .enumerate()
            .skip(heading_idx + 1)
            .find(|(_, line)| line.starts_with("## "))
            .map(|(i, _)| i)
            .unwrap_or(lines.len());

        // Strip trailing blank lines right before section_end so we append cleanly.
        let mut insert_line = section_end;
        while insert_line > heading_idx + 1 && lines[insert_line - 1].trim().is_empty() {
            insert_line -= 1;
        }

        let mut out = String::new();
        for line in &lines[..insert_line] {
            out.push_str(line);
            out.push('\n');
        }
        if insert_line == heading_idx + 1 {
            out.push('\n');
        }
        out.push_str(block);
        if section_end < lines.len() {
            out.push('\n');
            for line in &lines[section_end..] {
                out.push_str(line);
                out.push('\n');
            }
        }
        return out;
    }

    // Date heading not yet present: insert right after the top `# ...` header so newest date is on top.
    let first_h2 = lines.iter().position(|line| line.starts_with("## "));
    if let Some(h2_idx) = first_h2 {
        let mut before_end = h2_idx;
        while before_end > 0 && lines[before_end - 1].trim().is_empty() {
            before_end -= 1;
        }
        let mut out = String::new();
        for line in &lines[..before_end] {
            out.push_str(line);
            out.push('\n');
        }
        if before_end > 0 {
            out.push('\n');
        }
        out.push_str(date_heading);
        out.push_str("\n\n");
        out.push_str(block);
        out.push('\n');
        for line in &lines[h2_idx..] {
            out.push_str(line);
            out.push('\n');
        }
        return out;
    }

    let mut out = existing.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(date_heading);
    out.push_str("\n\n");
    out.push_str(block);
    out
}

/// Automatically update `Home.md` (and optionally `_Sidebar.md`) inside `root`.
pub fn sync_home(
    root: &Path,
    boards: &[BoardSnapshot<'_>],
    init_if_missing: bool,
) -> Result<HomeSyncStatus> {
    let home_path = home_file_path(root);
    let generated = render_home_block(root, boards);

    if !home_path.exists() {
        if !init_if_missing {
            return Ok(HomeSyncStatus::SkippedNoHome);
        }
        let content = format!(
            "# Roadmap\n\n{HOME_START_MARKER}\n{generated}{HOME_END_MARKER}\n"
        );
        atomic_write(&home_path, &content)?;
        let _ = sync_sidebar(root, boards)?;
        return Ok(HomeSyncStatus::Created);
    }

    let existing = fs::read_to_string(&home_path)?;
    if let Some(replaced) = replace_marker_block(&existing, HOME_START_MARKER, HOME_END_MARKER, &generated)? {
        atomic_write(&home_path, &replaced)?;
        let _ = sync_sidebar(root, boards)?;
        return Ok(HomeSyncStatus::Updated);
    }

    if !init_if_missing {
        return Ok(HomeSyncStatus::SkippedNoMarkers);
    }

    let mut updated = existing.trim_end().to_string();
    if !updated.is_empty() {
        updated.push_str("\n\n");
    }
    updated.push_str(HOME_START_MARKER);
    updated.push('\n');
    updated.push_str(&generated);
    updated.push_str(HOME_END_MARKER);
    updated.push('\n');
    atomic_write(&home_path, &updated)?;
    let _ = sync_sidebar(root, boards)?;
    Ok(HomeSyncStatus::Updated)
}

/// Update `_Sidebar.md` if it exists and contains `<!-- to:sidebar:start -->` / `<!-- to:sidebar:end -->`.
pub fn sync_sidebar(root: &Path, boards: &[BoardSnapshot<'_>]) -> Result<bool> {
    let sidebar_path = sidebar_file_path(root);
    if !sidebar_path.is_file() {
        return Ok(false);
    }

    let existing = fs::read_to_string(&sidebar_path)?;
    let generated = render_sidebar_block(root, boards)?;
    let Some(replaced) =
        replace_marker_block(&existing, SIDEBAR_START_MARKER, SIDEBAR_END_MARKER, &generated)?
    else {
        return Ok(false);
    };

    atomic_write(&sidebar_path, &replaced)?;
    Ok(true)
}

fn replace_marker_block(
    existing: &str,
    start_marker: &str,
    end_marker: &str,
    generated: &str,
) -> Result<Option<String>> {
    let Some(start_pos) = existing.find(start_marker) else {
        return Ok(None);
    };
    let after_start = start_pos + start_marker.len();
    let Some(rel_end) = existing[after_start..].find(end_marker) else {
        return Err(AppError::InvalidArgs(format!(
            "found `{start_marker}` without matching `{end_marker}`"
        )));
    };
    let end_pos = after_start + rel_end;

    let mut out = String::with_capacity(existing.len() + generated.len());
    out.push_str(&existing[..after_start]);
    out.push('\n');
    out.push_str(generated);
    out.push_str(&existing[end_pos..]);
    Ok(Some(out))
}

fn render_home_block(root: &Path, boards: &[BoardSnapshot<'_>]) -> String {
    let mut out = String::new();
    let single_root = boards.len() == 1 && boards[0].info.scope == ROOT_SCOPE;

    let mut total_open = 0usize;
    let mut total_done = 0usize;
    for board in boards {
        for t in board.list.tasks() {
            if t.done {
                total_done += 1;
            } else {
                total_open += 1;
            }
        }
    }

    if single_root {
        render_single_board_for_home(&mut out, boards[0].list);
    } else {
        for (idx, board) in boards.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            render_scoped_board_for_home(&mut out, root, board);
        }
    }

    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }

    let mut footer_links = Vec::new();
    if single_root {
        footer_links.push("[TODO](TODO)".to_string());
    }
    if archive_file_path(root).is_file() {
        footer_links.push("[Archive](Archive)".to_string());
    }

    if footer_links.is_empty() {
        out.push_str(&format!(
            "> 由 `to` 自动同步 · 未完成 {total_open} 项 · 已完成 {total_done} 项\n"
        ));
    } else {
        out.push_str(&format!(
            "> 由 `to` 自动同步 · 未完成 {total_open} 项 · 已完成 {total_done} 项 · {}\n",
            footer_links.join(" · ")
        ));
    }

    out
}

fn render_single_board_for_home(out: &mut String, list: &TodoList) {
    let mut done_groups: Vec<Vec<&Task>> = Vec::new();
    let sections: Vec<Option<&str>> = if list.sections().is_empty() {
        vec![None]
    } else {
        let mut s = Vec::new();
        if list.tasks().iter().any(|t| t.section.is_none()) {
            s.push(None);
        }
        for sec in list.sections() {
            s.push(Some(sec.as_str()));
        }
        s
    };

    let mut wrote_any_section = false;
    for sec in sections {
        let (open_trees, completed_trees) = partition_section_trees(list, sec);
        done_groups.extend(completed_trees);

        if open_trees.is_empty() {
            continue;
        }
        if wrote_any_section {
            out.push('\n');
        }
        wrote_any_section = true;

        if let Some(sec_name) = sec {
            out.push_str("## ");
            out.push_str(sec_name);
            out.push_str("\n\n");
        }
        for tree in open_trees {
            for task in tree {
                write_wiki_task_markdown(out, task, task.indent);
            }
        }
    }

    if !done_groups.is_empty() {
        if wrote_any_section {
            out.push('\n');
        }
        let done_count = done_groups.len();
        out.push_str("<details>\n");
        out.push_str(&format!("<summary>已完成（{done_count} 项）</summary>\n\n"));
        for tree in done_groups {
            for task in tree {
                write_wiki_task_markdown(out, task, task.indent);
            }
        }
        out.push_str("\n</details>\n");
    }
}

fn render_scoped_board_for_home(out: &mut String, root: &Path, board: &BoardSnapshot<'_>) {
    let heading = board
        .list
        .title()
        .map(|t| t.trim_end_matches(" TODO").trim_end_matches(" 待办").trim())
        .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("TODO"))
        .map(|t| t.to_string())
        .unwrap_or_else(|| board.info.scope.clone());

    let board_page = wiki_page_name(&board.info.path);
    let sibling_docs = find_sibling_design_docs(root, board.info);

    let open_count = board.list.tasks().iter().filter(|t| !t.done).count();
    let done_count = board.list.tasks().iter().filter(|t| t.done).count();

    out.push_str(&format!("## {heading}\n\n"));

    let mut meta_parts = vec![format!("待办：[{board_page}]({board_page})（未完成 {open_count} / 已完成 {done_count}）")];
    if !sibling_docs.is_empty() {
        let links = sibling_docs
            .iter()
            .map(|(title, page)| format!("[{title}]({page})"))
            .collect::<Vec<_>>()
            .join(" · ");
        meta_parts.push(format!("文档：{links}"));
    }
    out.push_str(&format!("{}\n\n", meta_parts.join(" · ")));

    let (open_trees, done_trees) = partition_all_trees(board.list);

    if open_trees.is_empty() {
        out.push_str("_当前无未完成事项。_\n");
    } else {
        let mut last_section: Option<&str> = None;
        for tree in &open_trees {
            let sec = tree[0].section.as_deref();
            if sec != last_section {
                if let Some(sec_name) = sec {
                    if last_section.is_some() {
                        out.push('\n');
                    }
                    out.push_str(&format!("### {sec_name}\n\n"));
                }
                last_section = sec;
            }
            for task in tree {
                write_wiki_task_markdown(out, task, task.indent);
            }
        }
    }

    if !done_trees.is_empty() {
        out.push('\n');
        out.push_str("<details>\n");
        out.push_str(&format!(
            "<summary>已完成记录（{} 项）</summary>\n\n",
            done_trees.len()
        ));
        for tree in done_trees {
            for task in tree {
                write_wiki_task_markdown(out, task, task.indent);
            }
        }
        out.push_str("\n</details>\n");
    }
}

fn partition_section_trees<'a>(
    list: &'a TodoList,
    section: Option<&str>,
) -> (Vec<Vec<&'a Task>>, Vec<Vec<&'a Task>>) {
    let mut open_trees = Vec::new();
    let mut done_trees = Vec::new();
    let tasks = list.tasks();
    let mut i = 0;
    while i < tasks.len() {
        if tasks[i].section.as_deref() != section {
            i += 1;
            continue;
        }
        let end = list.subtree_end(i);
        let slice: Vec<&Task> = tasks[i..end].iter().collect();
        if slice.iter().all(|t| t.done) {
            done_trees.push(slice);
        } else {
            open_trees.push(slice);
        }
        i = end;
    }
    (open_trees, done_trees)
}

fn partition_all_trees<'a>(list: &'a TodoList) -> (Vec<Vec<&'a Task>>, Vec<Vec<&'a Task>>) {
    let mut open_trees = Vec::new();
    let mut done_trees = Vec::new();
    let tasks = list.tasks();
    let mut i = 0;
    while i < tasks.len() {
        let end = list.subtree_end(i);
        let slice: Vec<&Task> = tasks[i..end].iter().collect();
        if slice.iter().all(|t| t.done) {
            done_trees.push(slice);
        } else {
            open_trees.push(slice);
        }
        i = end;
    }
    (open_trees, done_trees)
}

fn write_wiki_task_markdown(out: &mut String, task: &Task, indent: usize) {
    let marker = if task.done { "- [x]" } else { "- [ ]" };
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push_str(marker);
    out.push(' ');
    out.push_str(&task.render_wiki_text());
    out.push('\n');

    let note_prefix = "  ".repeat(indent + 1);
    for note_line in &task.notes {
        if note_line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&note_prefix);
            out.push_str(note_line);
            out.push('\n');
        }
    }
}

fn find_sibling_design_docs(root: &Path, board: &BoardInfo) -> Vec<(String, String)> {
    let Some(dir) = board.path.parent() else {
        return Vec::new();
    };
    // Avoid listing all root files under the root board unless they live in a nested scope dir.
    if dir == root {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut docs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.ends_with(".md")
            || name.starts_with('_')
            || name.starts_with('.')
            || is_todo_board_filename(name)
            || name.eq_ignore_ascii_case(HOME_FILE_NAME)
            || name.eq_ignore_ascii_case(ARCHIVE_FILE_NAME)
        {
            continue;
        }
        let page = wiki_page_name(&path);
        let title = read_md_title(&path).unwrap_or_else(|| page.clone());
        docs.push((title, page));
    }
    docs.sort_by(|a, b| a.1.cmp(&b.1));
    docs
}

fn render_sidebar_block(root: &Path, boards: &[BoardSnapshot<'_>]) -> Result<String> {
    let mut groups: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut archive_docs: Vec<(String, String)> = Vec::new();
    collect_wiki_pages(root, root, &mut groups, &mut archive_docs)?;

    let mut out = String::new();
    out.push_str("**[路线图首页](Home)**\n");

    // Root-level pages first (e.g. Release-Plan, TODO, etc.)
    if let Some(root_pages) = groups.remove("") {
        if !root_pages.is_empty() {
            out.push('\n');
            for (title, page) in root_pages {
                out.push_str(&format!("- [{title}]({page})\n"));
            }
        }
    }

    // Nested directories grouped cleanly.
    for (dir, pages) in groups {
        if pages.is_empty() {
            continue;
        }
        let group_title = boards
            .iter()
            .find(|b| b.info.scope == dir)
            .and_then(|b| b.list.title())
            .map(|t| t.trim_end_matches(" TODO").trim_end_matches(" 待办").trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| dir.clone());
        out.push_str(&format!("\n**{group_title}**\n"));
        for (title, page) in pages {
            out.push_str(&format!("- [{title}]({page})\n"));
        }
    }

    if !archive_docs.is_empty() {
        out.push_str("\n**归档**\n");
        for (title, page) in archive_docs {
            out.push_str(&format!("- [{title}]({page})\n"));
        }
    }

    Ok(out)
}

fn collect_wiki_pages(
    root: &Path,
    dir: &Path,
    groups: &mut BTreeMap<String, Vec<(String, String)>>,
    archive_docs: &mut Vec<(String, String)>,
) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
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

        let ft = entry.file_type()?;
        if ft.is_dir() {
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "target" | "node_modules") {
                continue;
            }
            collect_wiki_pages(root, &path, groups, archive_docs)?;
        } else if ft.is_file() && name.ends_with(".md") {
            if name.eq_ignore_ascii_case(HOME_FILE_NAME) {
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel_dir = rel
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let page = wiki_page_name(&path);
            let title = read_md_title(&path).unwrap_or_else(|| page.clone());

            if rel_dir.eq_ignore_ascii_case("archive")
                || rel_dir.to_ascii_lowercase().starts_with("archive/")
                || name.eq_ignore_ascii_case(ARCHIVE_FILE_NAME)
            {
                archive_docs.push((title, page));
            } else {
                groups.entry(rel_dir).or_default().push((title, page));
            }
        }
    }

    Ok(())
}

pub fn wiki_page_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("TODO")
        .to_string()
}

pub fn read_md_title(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    content
        .lines()
        .find_map(|line| line.trim().strip_prefix("# ").map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("to-wiki-{name}-{unique}"));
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
    fn syncs_home_between_markers_and_preserves_prose() {
        let temp = TempDir::new("home-sync");
        let home = temp.path.join("Home.md");
        fs::write(
            &home,
            "# Flowie 路线图\n\n自定义前言。\n\n<!-- to:home:start -->\n旧内容\n<!-- to:home:end -->\n\n## 维护约定\n保留。\n",
        )
        .unwrap();

        let ios_dir = temp.path.join("ios");
        fs::create_dir_all(&ios_dir).unwrap();
        let ios_todo = ios_dir.join("TODO-ios.md");
        fs::write(&ios_dir.join("iOS-Cross-Platform.md"), "# iOS 原生版\n").unwrap();

        let list = TodoList::parse(
            "# iOS TODO\n\n- [ ] 真机测试 @high #ios\n  详细说明\n- [x] 模拟器验收\n",
        )
        .unwrap();
        let info = BoardInfo {
            scope: "ios".to_string(),
            rel_path: "ios/TODO-ios.md".to_string(),
            path: ios_todo,
        };

        let status = sync_home(&temp.path, &[BoardSnapshot { info: &info, list: &list }], false).unwrap();
        assert_eq!(status, HomeSyncStatus::Updated);

        let updated = fs::read_to_string(&home).unwrap();
        assert!(updated.contains("自定义前言。"));
        assert!(updated.contains("## 维护约定\n保留。"));
        assert!(!updated.contains("旧内容"));
        assert!(updated.contains("[iOS 原生版](iOS-Cross-Platform)"));
        assert!(updated.contains("- [ ] 真机测试 `high` `#ios`"));
        assert!(updated.contains("  详细说明"));
        assert!(updated.contains("<summary>已完成记录（1 项）</summary>"));
        assert!(updated.contains("- [x] 模拟器验收"));
    }

    #[test]
    fn appends_archive_under_same_date_without_duplicating_heading() {
        let temp = TempDir::new("archive");
        let archive = temp.path.join("Archive.md");
        let t1 = TodoList::parse("- [x] task one\n  note one\n").unwrap();
        let t2 = TodoList::parse("- [x] task two\n").unwrap();

        append_archive(&archive, "ios", t1.tasks(), "2026-11-27").unwrap();
        append_archive(&archive, "sync", t2.tasks(), "2026-11-27").unwrap();

        let content = fs::read_to_string(&archive).unwrap();
        assert_eq!(content.matches("## 2026-11-27").count(), 1);
        assert!(content.contains("- [x] [ios] task one"));
        assert!(content.contains("  note one"));
        assert!(content.contains("- [x] [sync] task two"));
    }
}
