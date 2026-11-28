mod cli;
mod error;
mod json;
mod project;
mod scan;
mod todo;
mod wiki;

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

use cli::{
    Command, EditArgs, EditCommand, GlobalOptions, ListOptions, MoveTarget, NextOptions,
    NoteAction, NoteInput, ParsedCli, StatusFilter, TaskRef,
};
pub use error::{AppError, Result};
use project::{
    archive_file_path, discover_boards, ensure_scope_board, init_board, normalize_scope,
    resolve_relative, resolve_root, BoardInfo, ROOT_SCOPE,
};
use scan::scan_project;
use todo::{split_note_text, EditPatch, NoteEdit, Task, TodoList};
use wiki::{append_archive, sync_home, today_iso_date, BoardSnapshot, HomeSyncStatus};

const OPENCODE_AGENT_PROMPT: &str = "\
You are working from the project's `TODO.md` list. Inspect the codebase before making changes, \
complete this task end-to-end in the current repository, run relevant checks when practical, \
and report what changed plus any follow-up work.";

struct LoadedBoard {
    info: BoardInfo,
    list: TodoList,
}

struct Workspace {
    root: PathBuf,
    boards: Vec<LoadedBoard>,
}

impl Workspace {
    fn load(root: PathBuf) -> Result<Self> {
        let board_infos = discover_boards(&root)?;
        let mut boards = Vec::with_capacity(board_infos.len());
        for info in board_infos {
            let list = TodoList::load(&info.path)?;
            boards.push(LoadedBoard { info, list });
        }
        Ok(Self { root, boards })
    }

    fn is_multi_board(&self) -> bool {
        self.boards.len() > 1
            || self
                .boards
                .first()
                .map(|b| b.info.scope != ROOT_SCOPE)
                .unwrap_or(false)
    }

    fn format_ref(&self, board_idx: usize, local_index: usize) -> String {
        if self.is_multi_board() {
            format!("{}:{local_index}", self.boards[board_idx].info.scope)
        } else {
            local_index.to_string()
        }
    }

    fn global_index(&self, board_idx: usize, local_index: usize) -> usize {
        let before: usize = self.boards[..board_idx]
            .iter()
            .map(|b| b.list.tasks().len())
            .sum();
        before + local_index
    }

    fn total_tasks(&self) -> usize {
        self.boards.iter().map(|b| b.list.tasks().len()).sum()
    }

    fn find_board_by_scope(&self, scope: &str) -> Option<usize> {
        self.boards
            .iter()
            .position(|b| b.info.scope.eq_ignore_ascii_case(scope))
    }

    fn ensure_board_for_scope(&mut self, scope: &str) -> Result<usize> {
        let scope = normalize_scope(scope)?;
        if let Some(idx) = self.find_board_by_scope(&scope) {
            return Ok(idx);
        }
        let info = ensure_scope_board(&self.root, &scope)?;
        let list = TodoList::load(&info.path)?;
        self.boards.push(LoadedBoard { info, list });
        self.boards.sort_by(|a, b| {
            let a_root = a.info.scope == ROOT_SCOPE;
            let b_root = b.info.scope == ROOT_SCOPE;
            match (a_root, b_root) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                _ => a
                    .info
                    .scope
                    .cmp(&b.info.scope)
                    .then(a.info.rel_path.cmp(&b.info.rel_path)),
            }
        });
        Ok(self
            .find_board_by_scope(&scope)
            .expect("newly added board must exist"))
    }

    fn resolve_ref(&self, target: &TaskRef) -> Result<(usize, usize)> {
        match target {
            TaskRef::Scoped { scope, index } => {
                let Some(board_idx) = self.find_board_by_scope(scope) else {
                    return Err(AppError::InvalidArgs(format!(
                        "unknown scope `{scope}`; run `to scopes` to see available scopes"
                    )));
                };
                let _ = self.boards[board_idx].list.task(*index)?;
                Ok((board_idx, *index))
            }
            TaskRef::Global(global) => {
                let total = self.total_tasks();
                if *global == 0 || *global > total {
                    return Err(AppError::InvalidTaskIndex {
                        index: *global,
                        len: total,
                    });
                }
                let mut offset = 0usize;
                for (board_idx, board) in self.boards.iter().enumerate() {
                    let len = board.list.tasks().len();
                    if *global <= offset + len {
                        return Ok((board_idx, *global - offset));
                    }
                    offset += len;
                }
                Err(AppError::InvalidTaskIndex {
                    index: *global,
                    len: total,
                })
            }
        }
    }

    fn save_board(&self, board_idx: usize) -> Result<()> {
        let board = &self.boards[board_idx];
        board.list.save(&board.info.path)
    }

    fn snapshots(&self) -> Vec<BoardSnapshot<'_>> {
        self.boards
            .iter()
            .map(|b| BoardSnapshot {
                info: &b.info,
                list: &b.list,
            })
            .collect()
    }

    fn maybe_sync_home(&self, no_sync: bool) -> Result<HomeSyncStatus> {
        if no_sync {
            return Ok(HomeSyncStatus::SkippedNoHome);
        }
        let snaps = self.snapshots();
        sync_home(&self.root, &snaps, false)
    }
}

pub fn run() -> Result<()> {
    let mut parsed = cli::parse_args(env::args_os().skip(1))?;
    if parsed.global.dir.is_none() {
        if let Some(env_dir) = env::var_os("TO_DIR") {
            if !env_dir.is_empty() {
                parsed.global.dir = Some(PathBuf::from(env_dir));
            }
        }
    }

    let cwd = env::current_dir()?;
    let mut stdout = io::stdout();
    let use_color = !parsed.global.json && stdout.is_terminal() && env::var_os("NO_COLOR").is_none();
    execute(
        parsed,
        &cwd,
        &mut stdout,
        use_color,
        launch_opencode,
        switch_to_task_branch,
    )
}

fn execute<W, F, G>(
    parsed: ParsedCli,
    cwd: &Path,
    writer: &mut W,
    use_color: bool,
    mut run_opencode: F,
    mut switch_branch: G,
) -> Result<()>
where
    W: Write,
    F: FnMut(&Path, &str) -> Result<()>,
    G: FnMut(&Path, &str) -> Result<String>,
{
    let GlobalOptions {
        dir: explicit_dir,
        json: json_out,
        no_sync,
    } = parsed.global;

    match parsed.command {
        Command::Help(help_text) => {
            writer.write_all(help_text.as_bytes())?;
        }
        Command::Init { dir, scope } => {
            let target = dir.as_deref().or(explicit_dir.as_deref());
            let (root, path) = init_board(cwd, target, scope.as_deref())?;
            if json_out {
                writeln!(
                    writer,
                    "{{\"root\": {}, \"file\": {}}}",
                    json::escape_str(&root.display().to_string()),
                    json::escape_str(&path.display().to_string())
                )?;
            } else {
                writeln!(
                    writer,
                    "{} {}",
                    styled(use_color, "1;34", "Initialized"),
                    path.display()
                )?;
            }
        }
        other => {
            let root = resolve_root(cwd, explicit_dir.as_deref())?;
            let mut ws = Workspace::load(root)?;

            match other {
                Command::Root => {
                    if json_out {
                        let files: Vec<String> = ws
                            .boards
                            .iter()
                            .map(|b| {
                                format!(
                                    "{{\"scope\": {}, \"rel_path\": {}, \"path\": {}}}",
                                    json::escape_str(&b.info.scope),
                                    json::escape_str(&b.info.rel_path),
                                    json::escape_str(&b.info.path.display().to_string())
                                )
                            })
                            .collect();
                        writeln!(
                            writer,
                            "{{\n  \"root\": {},\n  \"boards\": {}\n}}",
                            json::escape_str(&ws.root.display().to_string()),
                            json::obj_array(&files)
                        )?;
                    } else {
                        writeln!(writer, "{}", ws.root.display())?;
                        for b in &ws.boards {
                            writeln!(writer, "  [{}] {}", b.info.scope, b.info.rel_path)?;
                        }
                    }
                }
                Command::Scopes => {
                    write_scopes(writer, &ws, json_out, use_color)?;
                }
                Command::List(options) => {
                    write_task_list(writer, &ws, &options, json_out, use_color)?;
                }
                Command::Show(target) => {
                    let (board_idx, local_idx) = ws.resolve_ref(&target)?;
                    write_task_detail(writer, &ws, board_idx, local_idx, json_out, use_color)?;
                }
                Command::Tree(target) => {
                    let (board_idx, local_idx) = ws.resolve_ref(&target)?;
                    write_task_tree(writer, &ws, board_idx, local_idx, json_out, use_color)?;
                }
                Command::Next(options) => {
                    write_next_task(writer, &ws, &options, json_out, use_color)?;
                }
                Command::Add {
                    text,
                    scope,
                    parent,
                    section,
                    priority,
                    labels,
                    note,
                    done,
                } => {
                    let notes = match note {
                        Some(input) => split_note_text(&resolve_note_input(cwd, &input)?),
                        None => Vec::new(),
                    };

                    let (board_idx, local_idx) = if let Some(parent_ref) = parent {
                        let (b_idx, p_idx) = ws.resolve_ref(&parent_ref)?;
                        if let Some(ref explicit_scope) = scope {
                            let parent_scope = &ws.boards[b_idx].info.scope;
                            if !parent_scope.eq_ignore_ascii_case(explicit_scope) {
                                return Err(AppError::InvalidArgs(format!(
                                    "parent task lives in scope `{parent_scope}`, which conflicts with `--scope {explicit_scope}`"
                                )));
                            }
                        }
                        if section.is_some() {
                            return Err(AppError::InvalidArgs(
                                "cannot combine `--parent` with `--section` (subtasks inherit their parent's section)"
                                    .to_string(),
                            ));
                        }
                        let new_idx = ws.boards[b_idx].list.add_child_with_details(
                            p_idx, text, priority, labels, notes, done,
                        )?;
                        (b_idx, new_idx)
                    } else {
                        let target_scope = match scope {
                            Some(s) => s,
                            None => ws
                                .boards
                                .first()
                                .map(|b| b.info.scope.clone())
                                .unwrap_or_else(|| ROOT_SCOPE.to_string()),
                        };
                        let b_idx = ws.ensure_board_for_scope(&target_scope)?;
                        let new_idx = ws.boards[b_idx].list.add_with_details(
                            text, priority, labels, section, notes, done,
                        )?;
                        (b_idx, new_idx)
                    };

                    ws.save_board(board_idx)?;
                    ws.maybe_sync_home(no_sync)?;

                    let task_ref = ws.format_ref(board_idx, local_idx);
                    let task = ws.boards[board_idx].list.task(local_idx)?;
                    if json_out {
                        writeln!(
                            writer,
                            "{}",
                            task_to_json(&ws, board_idx, local_idx, task)
                        )?;
                    } else {
                        writeln!(
                            writer,
                            "{} task {task_ref}: {}",
                            styled(use_color, "36", "Added"),
                            task.render_text()
                        )?;
                    }
                }
                Command::Edit(edit_cmd) => match edit_cmd {
                    EditCommand::OpenFile { scope } => {
                        let board_idx = match scope {
                            Some(ref s) => ws.find_board_by_scope(s).ok_or_else(|| {
                                AppError::InvalidArgs(format!("unknown scope `{s}`"))
                            })?,
                            None => 0,
                        };
                        let path = ws.boards[board_idx].info.path.clone();
                        open_in_editor(&path)?;
                        // Reload and sync Home after manual edit.
                        ws.boards[board_idx].list = TodoList::load(&path)?;
                        ws.maybe_sync_home(no_sync)?;
                        if json_out {
                            writeln!(
                                writer,
                                "{{\"opened\": {}}}",
                                json::escape_str(&path.display().to_string())
                            )?;
                        } else {
                            writeln!(
                                writer,
                                "{} {}",
                                styled(use_color, "36", "Opened"),
                                path.display()
                            )?;
                        }
                    }
                    EditCommand::Task { target, args } => {
                        let (board_idx, local_idx) = ws.resolve_ref(&target)?;
                        let new_local_idx = if args.is_empty() {
                            edit_single_task_in_editor(&mut ws.boards[board_idx].list, local_idx)?
                        } else {
                            let patch = build_edit_patch(cwd, args)?;
                            ws.boards[board_idx].list.edit_task(local_idx, patch)?
                        };

                        ws.save_board(board_idx)?;
                        ws.maybe_sync_home(no_sync)?;

                        let task_ref = ws.format_ref(board_idx, new_local_idx);
                        let task = ws.boards[board_idx].list.task(new_local_idx)?;
                        if json_out {
                            writeln!(
                                writer,
                                "{}",
                                task_to_json(&ws, board_idx, new_local_idx, task)
                            )?;
                        } else {
                            writeln!(
                                writer,
                                "{} task {task_ref}: {}",
                                styled(use_color, "36", "Updated"),
                                task.render_text()
                            )?;
                        }
                    }
                },
                Command::Move { from, target } => {
                    let (src_board, src_local) = ws.resolve_ref(&from)?;
                    let from_ref_str = ws.format_ref(src_board, src_local);

                    let (dst_board, dst_local, rendered_text) = match target {
                        MoveTarget::Position(pos) => {
                            let rendered = ws.boards[src_board].list.task(src_local)?.render_text();
                            ws.boards[src_board].list.move_task(src_local, pos)?;
                            ws.save_board(src_board)?;
                            let final_pos = pos.min(ws.boards[src_board].list.tasks().len());
                            (src_board, final_pos, rendered)
                        }
                        MoveTarget::Location { scope, section } => {
                            let target_scope = scope.unwrap_or_else(|| {
                                ws.boards[src_board].info.scope.clone()
                            });
                            if target_scope.eq_ignore_ascii_case(&ws.boards[src_board].info.scope) {
                                let sec = section.ok_or_else(|| {
                                    AppError::InvalidArgs(
                                        "specify `--section <sec>` or a different `--scope <scope>`"
                                            .to_string(),
                                    )
                                })?;
                                let rendered =
                                    ws.boards[src_board].list.task(src_local)?.render_text();
                                let new_idx = ws.boards[src_board]
                                    .list
                                    .move_task_to_section(src_local, &sec)?;
                                ws.save_board(src_board)?;
                                (src_board, new_idx, rendered)
                            } else {
                                // Cross-scope move: remove subtree from source board and insert into destination board.
                                let src_scope_name = ws.boards[src_board].info.scope.clone();
                                let segment = ws.boards[src_board].list.remove_subtree(src_local)?;
                                let rendered = segment[0].render_text();
                                let dst_idx = ws.ensure_board_for_scope(&target_scope)?;
                                let new_local =
                                    ws.boards[dst_idx].list.insert_subtree(section, segment)?;
                                // Save both boards cleanly (re-lookup src_board after sort).
                                let src_after = ws
                                    .find_board_by_scope(&src_scope_name)
                                    .expect("source board still exists");
                                ws.save_board(src_after)?;
                                ws.save_board(dst_idx)?;
                                (dst_idx, new_local, rendered)
                            }
                        }
                    };

                    ws.maybe_sync_home(no_sync)?;
                    let to_ref_str = ws.format_ref(dst_board, dst_local);
                    if json_out {
                        writeln!(
                            writer,
                            "{{\"from\": {}, \"to\": {}, \"text\": {}}}",
                            json::escape_str(&from_ref_str),
                            json::escape_str(&to_ref_str),
                            json::escape_str(&rendered_text)
                        )?;
                    } else {
                        writeln!(
                            writer,
                            "{} task {from_ref_str} -> {to_ref_str}: {rendered_text}",
                            styled(use_color, "36", "Moved")
                        )?;
                    }
                }
                Command::Done {
                    targets,
                    archive,
                    note_action,
                } => {
                    let resolved = resolve_unique_refs(&ws, &targets)?;
                    let note_edit = resolve_note_action(cwd, note_action)?;
                    let mut completed = Vec::new();
                    let mut dirty_boards = HashSet::new();

                    for &(b_idx, local_idx) in &resolved {
                        if !matches!(note_edit, NoteEdit::Keep) {
                            ws.boards[b_idx].list.edit_task(
                                local_idx,
                                EditPatch {
                                    note: note_edit.clone(),
                                    done: Some(true),
                                    ..Default::default()
                                },
                            )?;
                        } else {
                            ws.boards[b_idx].list.mark_done(local_idx)?;
                        }
                        let task_text = ws.boards[b_idx].list.task(local_idx)?.render_text();
                        let ref_str = ws.format_ref(b_idx, local_idx);
                        completed.push((b_idx, local_idx, ref_str, task_text));
                        dirty_boards.insert(b_idx);
                    }

                    let mut archived_count = 0usize;
                    if archive {
                        let archive_path = archive_file_path(&ws.root);
                        let date = today_iso_date();
                        // Group indices per board.
                        let mut by_board: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
                        for &(b_idx, local_idx) in &resolved {
                            by_board.entry(b_idx).or_default().push(local_idx);
                        }
                        for (b_idx, indices) in by_board {
                            let scope = ws.boards[b_idx].info.scope.clone();
                            let extracted =
                                ws.boards[b_idx].list.extract_archivable_indices(&indices)?;
                            archived_count += extracted.len();
                            append_archive(&archive_path, &scope, &extracted, &date)?;
                            dirty_boards.insert(b_idx);
                        }
                    }

                    for b_idx in dirty_boards {
                        ws.save_board(b_idx)?;
                    }
                    ws.maybe_sync_home(no_sync)?;

                    if json_out {
                        let items: Vec<String> = completed
                            .iter()
                            .map(|(_, _, r, t)| {
                                format!(
                                    "{{\"ref\": {}, \"text\": {}}}",
                                    json::escape_str(r),
                                    json::escape_str(t)
                                )
                            })
                            .collect();
                        writeln!(
                            writer,
                            "{{\"completed\": {}, \"archived\": {archived_count}}}",
                            json::obj_array(&items)
                        )?;
                    } else {
                        for (_, _, ref_str, task_text) in completed {
                            writeln!(
                                writer,
                                "{} task {ref_str}: {task_text}",
                                styled(use_color, "32", "Completed")
                            )?;
                        }
                        if archived_count > 0 {
                            writeln!(
                                writer,
                                "{} {archived_count} task{} to {}",
                                styled(use_color, "36", "Archived"),
                                if archived_count == 1 { "" } else { "s" },
                                archive_file_path(&ws.root).display()
                            )?;
                        }
                    }
                }
                Command::Uncheck {
                    targets,
                    note_action,
                } => {
                    let resolved = resolve_unique_refs(&ws, &targets)?;
                    let note_edit = resolve_note_action(cwd, note_action)?;
                    let mut unchecked = Vec::new();
                    let mut dirty_boards = HashSet::new();

                    for &(b_idx, local_idx) in &resolved {
                        if !matches!(note_edit, NoteEdit::Keep) {
                            ws.boards[b_idx].list.edit_task(
                                local_idx,
                                EditPatch {
                                    note: note_edit.clone(),
                                    done: Some(false),
                                    ..Default::default()
                                },
                            )?;
                        } else {
                            ws.boards[b_idx].list.mark_undone(local_idx)?;
                        }
                        let task_text = ws.boards[b_idx].list.task(local_idx)?.render_text();
                        let ref_str = ws.format_ref(b_idx, local_idx);
                        unchecked.push((ref_str, task_text));
                        dirty_boards.insert(b_idx);
                    }

                    for b_idx in dirty_boards {
                        ws.save_board(b_idx)?;
                    }
                    ws.maybe_sync_home(no_sync)?;

                    if json_out {
                        let items: Vec<String> = unchecked
                            .iter()
                            .map(|(r, t)| {
                                format!(
                                    "{{\"ref\": {}, \"text\": {}}}",
                                    json::escape_str(r),
                                    json::escape_str(t)
                                )
                            })
                            .collect();
                        writeln!(writer, "{{\"unchecked\": {}}}", json::obj_array(&items))?;
                    } else {
                        for (ref_str, task_text) in unchecked {
                            writeln!(
                                writer,
                                "{} task {ref_str}: {task_text}",
                                styled(use_color, "33", "Unchecked")
                            )?;
                        }
                    }
                }
                Command::Remove(targets) => {
                    let resolved = resolve_unique_refs(&ws, &targets)?;
                    let mut by_board: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
                    for (b_idx, local_idx) in resolved {
                        by_board.entry(b_idx).or_default().push(local_idx);
                    }

                    let mut removed_msgs = Vec::new();
                    for (b_idx, mut indices) in by_board {
                        indices.sort_unstable_by(|a, b| b.cmp(a));
                        for local_idx in indices {
                            if local_idx <= ws.boards[b_idx].list.tasks().len() {
                                let ref_str = ws.format_ref(b_idx, local_idx);
                                let removed = ws.boards[b_idx].list.remove_subtree(local_idx)?;
                                removed_msgs.push((ref_str, removed[0].render_text(), removed.len()));
                            }
                        }
                        ws.save_board(b_idx)?;
                    }
                    ws.maybe_sync_home(no_sync)?;

                    if json_out {
                        let items: Vec<String> = removed_msgs
                            .iter()
                            .map(|(r, t, count)| {
                                format!(
                                    "{{\"ref\": {}, \"text\": {}, \"removed_count\": {count}}}",
                                    json::escape_str(r),
                                    json::escape_str(t)
                                )
                            })
                            .collect();
                        writeln!(writer, "{{\"removed\": {}}}", json::obj_array(&items))?;
                    } else {
                        for (ref_str, text, count) in removed_msgs {
                            if count > 1 {
                                writeln!(
                                    writer,
                                    "{} task {ref_str} (+{} subtasks): {text}",
                                    styled(use_color, "31", "Removed"),
                                    count - 1
                                )?;
                            } else {
                                writeln!(
                                    writer,
                                    "{} task {ref_str}: {text}",
                                    styled(use_color, "31", "Removed")
                                )?;
                            }
                        }
                    }
                }
                Command::Archive {
                    targets,
                    scope,
                    file,
                    dry_run,
                } => {
                    let archive_path = match file {
                        Some(p) => resolve_relative(&ws.root, &p),
                        None => archive_file_path(&ws.root),
                    };
                    let date = today_iso_date();

                    let mut total_archived = 0usize;
                    let mut preview_items: Vec<(String, String)> = Vec::new();
                    let mut dirty_boards = Vec::new();

                    if !targets.is_empty() {
                        let resolved = resolve_unique_refs(&ws, &targets)?;
                        let mut by_board: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
                        for (b_idx, local_idx) in resolved {
                            by_board.entry(b_idx).or_default().push(local_idx);
                        }
                        for (b_idx, indices) in by_board {
                            let b_scope = ws.boards[b_idx].info.scope.clone();
                            if dry_run {
                                // Validate without mutating.
                                let mut cloned = ws.boards[b_idx].list.clone();
                                let extracted = cloned.extract_archivable_indices(&indices)?;
                                for t in &extracted {
                                    preview_items.push((b_scope.clone(), t.render_text()));
                                }
                                total_archived += extracted.len();
                            } else {
                                let extracted =
                                    ws.boards[b_idx].list.extract_archivable_indices(&indices)?;
                                for t in &extracted {
                                    preview_items.push((b_scope.clone(), t.render_text()));
                                }
                                total_archived += extracted.len();
                                append_archive(&archive_path, &b_scope, &extracted, &date)?;
                                dirty_boards.push(b_idx);
                            }
                        }
                    } else {
                        for b_idx in 0..ws.boards.len() {
                            if let Some(ref filter_scope) = scope {
                                if !ws.boards[b_idx]
                                    .info
                                    .scope
                                    .eq_ignore_ascii_case(filter_scope)
                                {
                                    continue;
                                }
                            }
                            let b_scope = ws.boards[b_idx].info.scope.clone();
                            if dry_run {
                                let mut cloned = ws.boards[b_idx].list.clone();
                                let extracted = cloned.extract_auto_archivable();
                                for t in &extracted {
                                    preview_items.push((b_scope.clone(), t.render_text()));
                                }
                                total_archived += extracted.len();
                            } else {
                                let extracted = ws.boards[b_idx].list.extract_auto_archivable();
                                if !extracted.is_empty() {
                                    for t in &extracted {
                                        preview_items.push((b_scope.clone(), t.render_text()));
                                    }
                                    total_archived += extracted.len();
                                    append_archive(&archive_path, &b_scope, &extracted, &date)?;
                                    dirty_boards.push(b_idx);
                                }
                            }
                        }
                    }

                    if !dry_run && !dirty_boards.is_empty() {
                        for b_idx in dirty_boards {
                            ws.save_board(b_idx)?;
                        }
                        ws.maybe_sync_home(no_sync)?;
                    }

                    if json_out {
                        let items: Vec<String> = preview_items
                            .iter()
                            .map(|(s, t)| {
                                format!(
                                    "{{\"scope\": {}, \"text\": {}}}",
                                    json::escape_str(s),
                                    json::escape_str(t)
                                )
                            })
                            .collect();
                        writeln!(
                            writer,
                            "{{\"dry_run\": {dry_run}, \"archived_count\": {total_archived}, \"file\": {}, \"tasks\": {}}}",
                            json::escape_str(&archive_path.display().to_string()),
                            json::obj_array(&items)
                        )?;
                    } else if total_archived == 0 {
                        writeln!(writer, "No completed top-level tasks ready to archive.")?;
                    } else if dry_run {
                        writeln!(
                            writer,
                            "{} would archive {total_archived} task{} to {}:",
                            styled(use_color, "33", "[dry-run]"),
                            if total_archived == 1 { "" } else { "s" },
                            archive_path.display()
                        )?;
                        for (s, t) in preview_items {
                            writeln!(writer, "  [{s}] {t}")?;
                        }
                    } else {
                        writeln!(
                            writer,
                            "{} {total_archived} completed task{} to {}",
                            styled(use_color, "32", "Archived"),
                            if total_archived == 1 { "" } else { "s" },
                            archive_path.display()
                        )?;
                    }
                }
                Command::Prune { scope } => {
                    let mut pruned = 0usize;
                    let mut dirty = Vec::new();
                    for b_idx in 0..ws.boards.len() {
                        if let Some(ref s) = scope {
                            if !ws.boards[b_idx].info.scope.eq_ignore_ascii_case(s) {
                                continue;
                            }
                        }
                        let n = ws.boards[b_idx].list.prune_completed();
                        if n > 0 {
                            pruned += n;
                            dirty.push(b_idx);
                        }
                    }
                    for b_idx in dirty {
                        ws.save_board(b_idx)?;
                    }
                    if pruned > 0 {
                        ws.maybe_sync_home(no_sync)?;
                    }
                    if json_out {
                        writeln!(writer, "{{\"pruned\": {pruned}}}")?;
                    } else if pruned == 0 {
                        writeln!(writer, "No completed tasks to prune.")?;
                    } else {
                        writeln!(
                            writer,
                            "{} {pruned} completed task{}.",
                            styled(use_color, "31", "Pruned"),
                            if pruned == 1 { "" } else { "s" }
                        )?;
                    }
                }
                Command::Home { init } => {
                    let snaps = ws.snapshots();
                    let status = sync_home(&ws.root, &snaps, init)?;
                    let home_path = project::home_file_path(&ws.root);
                    if json_out {
                        let status_str = match status {
                            HomeSyncStatus::Updated => "updated",
                            HomeSyncStatus::Created => "created",
                            HomeSyncStatus::SkippedNoHome => "missing",
                            HomeSyncStatus::SkippedNoMarkers => "no_markers",
                        };
                        writeln!(
                            writer,
                            "{{\"status\": {}, \"file\": {}}}",
                            json::escape_str(status_str),
                            json::escape_str(&home_path.display().to_string())
                        )?;
                    } else {
                        match status {
                            HomeSyncStatus::Updated => writeln!(
                                writer,
                                "{} {}",
                                styled(use_color, "32", "Synced Home:"),
                                home_path.display()
                            )?,
                            HomeSyncStatus::Created => writeln!(
                                writer,
                                "{} {}",
                                styled(use_color, "32", "Created Home:"),
                                home_path.display()
                            )?,
                            HomeSyncStatus::SkippedNoHome => writeln!(
                                writer,
                                "No Home.md found at {}. Run `to home --init` to create it.",
                                home_path.display()
                            )?,
                            HomeSyncStatus::SkippedNoMarkers => writeln!(
                                writer,
                                "Home.md exists at {} but lacks `{}` / `{}` markers. Run `to home --init` to append them.",
                                home_path.display(),
                                wiki::HOME_START_MARKER,
                                wiki::HOME_END_MARKER
                            )?,
                        }
                    }
                }
                Command::Scan { dir, scope } => {
                    let scan_root = match dir {
                        Some(d) => resolve_relative(cwd, &d),
                        None => ws.root.clone(),
                    };
                    let scanned_tasks = scan_project(&scan_root)?;
                    let target_scope = scope.unwrap_or_else(|| {
                        ws.boards
                            .first()
                            .map(|b| b.info.scope.clone())
                            .unwrap_or_else(|| ROOT_SCOPE.to_string())
                    });
                    let board_idx = ws.ensure_board_for_scope(&target_scope)?;
                    let mut existing: HashSet<String> = ws.boards[board_idx]
                        .list
                        .tasks()
                        .iter()
                        .map(|t| t.text.clone())
                        .collect();
                    let mut added = 0usize;
                    for task in scanned_tasks {
                        if existing.insert(task.clone()) {
                            ws.boards[board_idx].list.add(task)?;
                            added += 1;
                        }
                    }
                    if added > 0 {
                        ws.save_board(board_idx)?;
                        ws.maybe_sync_home(no_sync)?;
                    }
                    if json_out {
                        writeln!(writer, "{{\"added\": {added}}}")?;
                    } else if added == 0 {
                        writeln!(writer, "No new TODO comments found in git-tracked files.")?;
                    } else {
                        writeln!(
                            writer,
                            "{} {added} task{} from git-tracked TODO comments.",
                            styled(use_color, "36", "Added"),
                            if added == 1 { "" } else { "s" }
                        )?;
                    }
                }
                Command::Do {
                    targets,
                    branch_name,
                    create_branch,
                } => {
                    let resolved = resolve_unique_refs(&ws, &targets)?;
                    let refs: Vec<String> = resolved
                        .iter()
                        .map(|&(b, i)| ws.format_ref(b, i))
                        .collect();
                    let prompt = build_opencode_prompt(&refs);
                    let branch_name = if create_branch {
                        Some(auto_task_branch_name(&ws, &resolved)?)
                    } else {
                        branch_name
                    };

                    if let Some(branch_name) = branch_name.as_deref() {
                        let branch_name = switch_branch(&ws.root, branch_name)?;
                        writeln!(
                            writer,
                            "{} {}",
                            styled(use_color, "35", "Switched to branch"),
                            branch_name
                        )?;
                    }

                    run_opencode(&ws.root, &prompt)?;
                    for (&(b_idx, local_idx), ref_str) in resolved.iter().zip(refs.iter()) {
                        let task = ws.boards[b_idx].list.task(local_idx)?.render_text();
                        writeln!(
                            writer,
                            "{} task {ref_str}: {task}",
                            styled(use_color, "34", "Spawned agent for")
                        )?;
                    }
                }
                Command::Help(_) | Command::Init { .. } => unreachable!("handled above"),
            }
        }
    }

    Ok(())
}

fn resolve_unique_refs(ws: &Workspace, targets: &[TaskRef]) -> Result<Vec<(usize, usize)>> {
    let mut out = Vec::new();
    for target in targets {
        let pair = ws.resolve_ref(target)?;
        if !out.contains(&pair) {
            out.push(pair);
        }
    }
    Ok(out)
}

fn resolve_note_input(cwd: &Path, input: &NoteInput) -> Result<String> {
    match input {
        NoteInput::Inline(text) => Ok(text.clone()),
        NoteInput::File(path) => {
            let full = resolve_relative(cwd, path);
            Ok(fs::read_to_string(full)?)
        }
        NoteInput::Stdin => {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            Ok(buf)
        }
    }
}

fn resolve_note_action(cwd: &Path, action: Option<NoteAction>) -> Result<NoteEdit> {
    match action {
        None => Ok(NoteEdit::Keep),
        Some(NoteAction::Clear) => Ok(NoteEdit::Clear),
        Some(NoteAction::Set(input)) => {
            Ok(NoteEdit::Set(split_note_text(&resolve_note_input(cwd, &input)?)))
        }
        Some(NoteAction::Append(input)) => Ok(NoteEdit::Append(split_note_text(
            &resolve_note_input(cwd, &input)?,
        ))),
    }
}

fn build_edit_patch(cwd: &Path, args: EditArgs) -> Result<EditPatch> {
    let note = resolve_note_action(cwd, args.note_action)?;

    Ok(EditPatch {
        text: args.text,
        priority: args.priority,
        replace_labels: args.replace_labels,
        add_labels: args.add_labels,
        remove_labels: args.remove_labels,
        note,
        done: args.done,
        section: args.section,
    })
}

fn edit_single_task_in_editor(list: &mut TodoList, index: usize) -> Result<usize> {
    let task = list.task(index)?.clone();
    let mut draft = String::new();
    draft.push_str(&task.text);
    draft.push('\n');
    if !task.notes.is_empty() {
        draft.push('\n');
        for line in &task.notes {
            draft.push_str(line);
            draft.push('\n');
        }
    }

    let tmp_path = env::temp_dir().join(format!("to-edit-{}-{index}.md", std::process::id()));
    fs::write(&tmp_path, &draft)?;
    let edit_result = open_in_editor(&tmp_path);
    let edited = fs::read_to_string(&tmp_path);
    let _ = fs::remove_file(&tmp_path);
    edit_result?;
    let edited = edited?;

    let mut lines = edited.lines();
    let new_title = lines
        .by_ref()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .ok_or(AppError::EmptyTask)?;
    let rest: Vec<String> = lines.map(|l| l.trim_end().to_string()).collect();

    list.edit_task(
        index,
        EditPatch {
            text: Some(new_title),
            note: NoteEdit::Set(rest),
            ..Default::default()
        },
    )
}

fn write_scopes<W: Write>(
    writer: &mut W,
    ws: &Workspace,
    json_out: bool,
    use_color: bool,
) -> Result<()> {
    if json_out {
        let items: Vec<String> = ws
            .boards
            .iter()
            .map(|b| {
                let open = b.list.tasks().iter().filter(|t| !t.done).count();
                let done = b.list.tasks().iter().filter(|t| t.done).count();
                format!(
                    "{{\"scope\": {}, \"title\": {}, \"rel_path\": {}, \"open\": {open}, \"done\": {done}}}",
                    json::escape_str(&b.info.scope),
                    json::opt_str(b.list.title()),
                    json::escape_str(&b.info.rel_path)
                )
            })
            .collect();
        writeln!(
            writer,
            "{{\n  \"root\": {},\n  \"scopes\": {}\n}}",
            json::escape_str(&ws.root.display().to_string()),
            json::obj_array(&items)
        )?;
        return Ok(());
    }

    writeln!(
        writer,
        "{}",
        styled(
            use_color,
            "1;34",
            &format!("Scopes in {}", ws.root.display())
        )
    )?;
    for b in &ws.boards {
        let open = b.list.tasks().iter().filter(|t| !t.done).count();
        let done = b.list.tasks().iter().filter(|t| t.done).count();
        writeln!(
            writer,
            "  {:<18} {}  (open: {}, done: {})",
            styled(use_color, "36", &b.info.scope),
            b.info.rel_path,
            open,
            done
        )?;
    }
    Ok(())
}

fn write_task_list<W: Write>(
    writer: &mut W,
    ws: &Workspace,
    options: &ListOptions,
    json_out: bool,
    use_color: bool,
) -> Result<()> {
    let query = options.query.as_ref().map(|q| q.to_lowercase());
    let sec_filter = options.section.as_ref().map(|s| s.to_lowercase());
    let has_filters = query.is_some()
        || !options.scopes.is_empty()
        || sec_filter.is_some()
        || options.priority.is_some()
        || !options.labels.is_empty()
        || options.status != StatusFilter::All;

    let mut matched_json = Vec::new();
    let mut matches = 0usize;
    let mut open = 0usize;
    let mut done = 0usize;

    if !json_out {
        writeln!(
            writer,
            "{}",
            styled(
                use_color,
                "1;34",
                &format!("Tasks from {}", ws.root.display())
            )
        )?;
        if ws.total_tasks() == 0 {
            writeln!(
                writer,
                "No tasks yet. Run `to add \"task text\"` or `to scan`."
            )?;
            return Ok(());
        }
        if let Some(q) = &options.query {
            writeln!(writer, "{} \"{q}\"", styled(use_color, "36", "Filter:"))?;
        }
        if !options.scopes.is_empty() {
            writeln!(
                writer,
                "{} {}",
                styled(use_color, "36", "Scopes:"),
                options.scopes.join(", ")
            )?;
        }
        if let Some(s) = &options.section {
            writeln!(writer, "{} {s}", styled(use_color, "36", "Section:"))?;
        }
        if let Some(p) = options.priority {
            writeln!(writer, "{} {}", styled(use_color, "36", "Priority:"), p.as_str())?;
        }
        if !options.labels.is_empty() {
            writeln!(
                writer,
                "{} {}",
                styled(use_color, "36", "Labels:"),
                options
                    .labels
                    .iter()
                    .map(|l| format!("#{l}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
        if options.status != StatusFilter::All {
            writeln!(
                writer,
                "{} {}",
                styled(use_color, "36", "Status:"),
                match options.status {
                    StatusFilter::Open => "open",
                    StatusFilter::Done => "done",
                    StatusFilter::All => "all",
                }
            )?;
        }
    }

    let multi = ws.is_multi_board();

    for (board_idx, board) in ws.boards.iter().enumerate() {
        if !options.scopes.is_empty()
            && !options
                .scopes
                .iter()
                .any(|s| board.info.scope.eq_ignore_ascii_case(s))
        {
            continue;
        }

        let mut board_header_printed = false;
        let mut last_section: Option<&str> = None;

        for (i, task) in board.list.tasks().iter().enumerate() {
            let local_idx = i + 1;
            let matches_status = match options.status {
                StatusFilter::All => true,
                StatusFilter::Open => !task.done || board.list.has_open_descendant(i),
                StatusFilter::Done => task.done,
            };
            let matches_query = query
                .as_ref()
                .map(|q| {
                    task.text.to_lowercase().contains(q)
                        || task.notes.iter().any(|n| n.to_lowercase().contains(q))
                })
                .unwrap_or(true);
            let matches_section = sec_filter
                .as_ref()
                .map(|s| {
                    task.section
                        .as_deref()
                        .map(|ts| ts.to_lowercase().contains(s))
                        .unwrap_or(false)
                })
                .unwrap_or(true);
            let matches_priority = options
                .priority
                .map(|p| task.priority == Some(p))
                .unwrap_or(true);
            let matches_labels = options
                .labels
                .iter()
                .all(|l| task.labels.contains(l));

            if !(matches_status
                && matches_query
                && matches_section
                && matches_priority
                && matches_labels)
            {
                continue;
            }

            matches += 1;
            if task.done {
                done += 1;
            } else {
                open += 1;
            }

            if json_out {
                matched_json.push(task_to_json(ws, board_idx, local_idx, task));
                continue;
            }

            if multi && !board_header_printed {
                writeln!(
                    writer,
                    "\n{}",
                    styled(
                        use_color,
                        "1;36",
                        &format!("== {} ({}) ==", board.info.scope, board.info.rel_path)
                    )
                )?;
                board_header_printed = true;
            }

            if task.section.as_deref() != last_section {
                if let Some(sec) = task.section.as_deref() {
                    writeln!(writer, "{}", styled(use_color, "35", &format!("## {sec}")))?;
                }
                last_section = task.section.as_deref();
            }

            let ref_label = ws.format_ref(board_idx, local_idx);
            let note_badge = if !options.show_notes && !task.notes.is_empty() {
                format!(" {}", styled(use_color, "90", "[note]"))
            } else {
                String::new()
            };

            writeln!(
                writer,
                "{ref_label}. {} {}{}{note_badge}",
                task_marker(task.done, use_color),
                "  ".repeat(task.indent),
                task.render_text()
            )?;

            if options.show_notes && !task.notes.is_empty() {
                let pad = format!("{}      ", "  ".repeat(task.indent));
                for line in &task.notes {
                    if line.is_empty() {
                        writeln!(writer)?;
                    } else {
                        writeln!(writer, "{pad}{}", styled(use_color, "90", line))?;
                    }
                }
            }
        }
    }

    if json_out {
        writeln!(
            writer,
            "{{\n  \"root\": {},\n  \"matches\": {matches},\n  \"open\": {open},\n  \"done\": {done},\n  \"tasks\": {}\n}}",
            json::escape_str(&ws.root.display().to_string()),
            json::obj_array(&matched_json)
        )?;
        return Ok(());
    }

    if has_filters {
        if matches == 0 {
            writeln!(writer, "No matching tasks.")?;
        }
        writeln!(
            writer,
            "{} {}  {} {}  {} {}",
            styled(use_color, "36", "Matches:"),
            matches,
            styled(use_color, "33", "Open:"),
            open,
            styled(use_color, "32", "Done:"),
            done
        )?;
    } else {
        writeln!(
            writer,
            "{} {}  {} {}",
            styled(use_color, "33", "Open:"),
            open,
            styled(use_color, "32", "Done:"),
            done
        )?;
    }

    Ok(())
}

fn write_task_detail<W: Write>(
    writer: &mut W,
    ws: &Workspace,
    board_idx: usize,
    local_idx: usize,
    json_out: bool,
    use_color: bool,
) -> Result<()> {
    let board = &ws.boards[board_idx];
    let subtree = board.list.subtree(local_idx)?;
    let root_task = &subtree[0];

    if json_out {
        let children: Vec<String> = subtree
            .iter()
            .enumerate()
            .skip(1)
            .map(|(offset, t)| task_to_json(ws, board_idx, local_idx + offset, t))
            .collect();
        writeln!(
            writer,
            "{{\n  \"task\": {},\n  \"subtasks\": {}\n}}",
            task_to_json(ws, board_idx, local_idx, root_task),
            json::obj_array(&children)
        )?;
        return Ok(());
    }

    let ref_str = ws.format_ref(board_idx, local_idx);
    writeln!(
        writer,
        "{} {} {}",
        styled(use_color, "1;34", &format!("Task {ref_str}")),
        task_marker(root_task.done, use_color),
        root_task.render_text()
    )?;
    writeln!(
        writer,
        "  Scope:   {} ({})",
        board.info.scope, board.info.rel_path
    )?;
    if let Some(sec) = &root_task.section {
        writeln!(writer, "  Section: {sec}")?;
    }
    if !root_task.notes.is_empty() {
        writeln!(writer, "  Notes:")?;
        for line in &root_task.notes {
            if line.is_empty() {
                writeln!(writer)?;
            } else {
                writeln!(writer, "    {line}")?;
            }
        }
    }
    if subtree.len() > 1 {
        writeln!(writer, "  Subtasks:")?;
        let base_indent = root_task.indent;
        for (offset, child) in subtree.iter().enumerate().skip(1) {
            let child_ref = ws.format_ref(board_idx, local_idx + offset);
            let rel = child.indent.saturating_sub(base_indent);
            writeln!(
                writer,
                "    {child_ref}. {} {}{}",
                task_marker(child.done, use_color),
                "  ".repeat(rel.saturating_sub(1)),
                child.render_text()
            )?;
            for line in &child.notes {
                if !line.is_empty() {
                    writeln!(
                        writer,
                        "        {}{}",
                        "  ".repeat(rel.saturating_sub(1)),
                        styled(use_color, "90", line)
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn write_task_tree<W: Write>(
    writer: &mut W,
    ws: &Workspace,
    board_idx: usize,
    local_idx: usize,
    json_out: bool,
    use_color: bool,
) -> Result<()> {
    let tasks = ws.boards[board_idx].list.subtree(local_idx)?;
    if json_out {
        let items: Vec<String> = tasks
            .iter()
            .enumerate()
            .map(|(offset, t)| task_to_json(ws, board_idx, local_idx + offset, t))
            .collect();
        writeln!(writer, "{}", json::obj_array(&items))?;
        return Ok(());
    }

    let base_indent = tasks[0].indent;
    for (offset, task) in tasks.iter().enumerate() {
        let r = ws.format_ref(board_idx, local_idx + offset);
        let rel = task.indent.saturating_sub(base_indent);
        writeln!(
            writer,
            "{r}. {} {}{}",
            task_marker(task.done, use_color),
            "  ".repeat(rel),
            task.render_text()
        )?;
        for line in &task.notes {
            if line.is_empty() {
                writeln!(writer)?;
            } else {
                writeln!(
                    writer,
                    "      {}{}",
                    "  ".repeat(rel),
                    styled(use_color, "90", line)
                )?;
            }
        }
    }
    Ok(())
}

fn write_next_task<W: Write>(
    writer: &mut W,
    ws: &Workspace,
    options: &NextOptions,
    json_out: bool,
    use_color: bool,
) -> Result<()> {
    let scope = options.scope.as_deref();
    if let Some(s) = scope {
        if ws.find_board_by_scope(s).is_none() {
            return Err(AppError::InvalidArgs(format!(
                "unknown scope `{s}`; run `to scopes` to see available scopes"
            )));
        }
    }

    let sec_filter = options.section.as_deref().map(|s| s.to_lowercase());
    let has_extra_filters =
        sec_filter.is_some() || options.priority.is_some() || !options.labels.is_empty();

    for (board_idx, board) in ws.boards.iter().enumerate() {
        if let Some(s) = scope {
            if !board.info.scope.eq_ignore_ascii_case(s) {
                continue;
            }
        }
        if !has_extra_filters {
            if let Some((local_idx, task)) = board.list.next_open_task() {
                if json_out {
                    writeln!(writer, "{}", task_to_json(ws, board_idx, local_idx, task))?;
                } else {
                    let r = ws.format_ref(board_idx, local_idx);
                    writeln!(
                        writer,
                        "{} {r}. {}",
                        styled(use_color, "33", "Next task:"),
                        task.render_text()
                    )?;
                    if let Some(first_note) = task.notes.first() {
                        writeln!(writer, "  {}", styled(use_color, "90", first_note))?;
                    }
                }
                return Ok(());
            }
            continue;
        }
        for (i, task) in board.list.tasks().iter().enumerate() {
            if task.done {
                continue;
            }
            if let Some(ref sf) = sec_filter {
                let matches_sec = task
                    .section
                    .as_deref()
                    .map(|ts| ts.to_lowercase().contains(sf))
                    .unwrap_or(false);
                if !matches_sec {
                    continue;
                }
            }
            if let Some(p) = options.priority {
                if task.priority != Some(p) {
                    continue;
                }
            }
            if !options.labels.iter().all(|l| task.labels.contains(l)) {
                continue;
            }

            let local_idx = i + 1;
            if json_out {
                writeln!(writer, "{}", task_to_json(ws, board_idx, local_idx, task))?;
            } else {
                let r = ws.format_ref(board_idx, local_idx);
                writeln!(
                    writer,
                    "{} {r}. {}",
                    styled(use_color, "33", "Next task:"),
                    task.render_text()
                )?;
                if let Some(first_note) = task.notes.first() {
                    writeln!(writer, "  {}", styled(use_color, "90", first_note))?;
                }
            }
            return Ok(());
        }
    }

    if json_out {
        writeln!(writer, "null")?;
    } else if has_extra_filters {
        writeln!(writer, "No matching open tasks.")?;
    } else {
        writeln!(
            writer,
            "{}",
            styled(use_color, "32", "All tasks are complete.")
        )?;
    }
    Ok(())
}

fn task_to_json(ws: &Workspace, board_idx: usize, local_idx: usize, task: &Task) -> String {
    let board = &ws.boards[board_idx];
    let ref_str = ws.format_ref(board_idx, local_idx);
    let global_idx = ws.global_index(board_idx, local_idx);
    format!(
        "{{\n  \"ref\": {},\n  \"scope\": {},\n  \"file\": {},\n  \"local_index\": {local_idx},\n  \"global_index\": {global_idx},\n  \"done\": {},\n  \"indent\": {},\n  \"section\": {},\n  \"text\": {},\n  \"priority\": {},\n  \"labels\": {},\n  \"notes\": {}\n}}",
        json::escape_str(&ref_str),
        json::escape_str(&board.info.scope),
        json::escape_str(&board.info.rel_path),
        task.done,
        task.indent,
        json::opt_str(task.section.as_deref()),
        json::escape_str(&task.text),
        json::opt_str(task.priority.map(|p| p.as_str())),
        json::str_array(&task.labels),
        json::str_array(&task.notes)
    )
}

fn build_opencode_prompt(refs: &[String]) -> String {
    let task_refs = refs.join(" ");
    format!(
        "do all the tasks that are numbered {task_refs} use `to` for seeing todo\n\n{OPENCODE_AGENT_PROMPT}"
    )
}

fn auto_task_branch_name(ws: &Workspace, resolved: &[(usize, usize)]) -> Result<String> {
    let slug = if resolved.len() == 1 {
        let (b_idx, local_idx) = resolved[0];
        let task = ws.boards[b_idx].list.task(local_idx)?;
        let slug = slugify_task_text(&task.text);
        if slug.is_empty() {
            format!("task-{local_idx}")
        } else {
            slug
        }
    } else {
        let refs = resolved
            .iter()
            .map(|&(b, i)| ws.format_ref(b, i).replace([':', '/'], "-"))
            .collect::<Vec<_>>()
            .join("-");
        format!("tasks-{refs}")
    };

    Ok(format!("feature/{slug}"))
}

fn slugify_task_text(text: &str) -> String {
    let mut slug = String::new();
    let mut last_was_dash = false;
    for character in text.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash && !slug.is_empty() {
            slug.push('-');
            last_was_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug
}

fn launch_opencode(project_root: &Path, prompt: &str) -> Result<()> {
    let status = ProcessCommand::new("opencode")
        .arg("--prompt")
        .arg(prompt)
        .current_dir(project_root)
        .status()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => {
                AppError::CommandFailed("`opencode` was not found in PATH".to_string())
            }
            _ => AppError::CommandFailed(format!("failed to launch `opencode`: {error}")),
        })?;

    if status.success() {
        Ok(())
    } else {
        Err(AppError::CommandFailed(format!(
            "`opencode --prompt ...` exited with status {status}"
        )))
    }
}

fn open_in_editor(path: &Path) -> Result<()> {
    let editor = env::var_os("EDITOR")
        .or_else(|| env::var_os("VISUAL"))
        .ok_or_else(|| {
            AppError::InvalidArgs(
                "set $EDITOR (or $VISUAL) for interactive editing, or pass CLI flags like `--text`, `--update-note`, `--append-note` (run `to edit --help`)"
                    .to_string(),
            )
        })?;

    let editor_str = editor.to_string_lossy();
    let bin_name = Path::new(editor_str.split_whitespace().next().unwrap_or(""))
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if (!io::stdin().is_terminal() || !io::stdout().is_terminal())
        && matches!(
            bin_name,
            "vi" | "vim" | "nvim" | "view" | "nano" | "pico" | "emacs" | "hx" | "helix" | "micro" | "kak"
        )
    {
        return Err(AppError::InvalidArgs(format!(
            "cannot open interactive editor `{bin_name}` without a TTY; pass CLI flags like `to edit <ref> --text ...` or `--update-note ...` (run `to edit --help`)"
        )));
    }

    let status = ProcessCommand::new(&editor)
        .arg(path)
        .status()
        .map_err(|error| {
            AppError::CommandFailed(format!(
                "failed to launch editor `{}`: {error}",
                editor.to_string_lossy()
            ))
        })?;

    if status.success() {
        Ok(())
    } else {
        Err(AppError::CommandFailed(format!(
            "editor `{}` exited with status {status}",
            editor.to_string_lossy()
        )))
    }
}

fn switch_to_task_branch(project_root: &Path, branch_name: &str) -> Result<String> {
    if git_branch_exists(project_root, branch_name)? {
        run_git_command(
            project_root,
            &["checkout", branch_name],
            &format!("failed to switch to branch `{branch_name}`"),
        )?;
    } else {
        run_git_command(
            project_root,
            &["checkout", "-b", branch_name],
            &format!("failed to create branch `{branch_name}`"),
        )?;
    }
    Ok(branch_name.to_string())
}

fn git_branch_exists(project_root: &Path, branch_name: &str) -> Result<bool> {
    let output = ProcessCommand::new("git")
        .arg("-C")
        .arg(project_root)
        .arg("branch")
        .arg("--list")
        .arg("--format=%(refname:short)")
        .arg(branch_name)
        .output()?;

    if !output.status.success() {
        return Err(AppError::GitCommandFailed(format!(
            "failed to inspect git branches: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.trim() == branch_name))
}

fn run_git_command(project_root: &Path, args: &[&str], failure_message: &str) -> Result<()> {
    let output = ProcessCommand::new("git")
        .arg("-C")
        .arg(project_root)
        .args(args)
        .output()?;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.is_empty() {
        Err(AppError::GitCommandFailed(format!(
            "{failure_message}: git exited with status {}",
            output.status
        )))
    } else {
        Err(AppError::GitCommandFailed(format!(
            "{failure_message}: {stderr}"
        )))
    }
}

fn task_marker(done: bool, use_color: bool) -> String {
    if done {
        styled(use_color, "32", "[x]")
    } else {
        styled(use_color, "33", "[ ]")
    }
}

fn styled(use_color: bool, code: &str, text: &str) -> String {
    if use_color {
        format!("\u{1b}[{code}m{text}\u{1b}[0m")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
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
            let path = std::env::temp_dir().join(format!("to-lib-{name}-{unique}"));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn run_cli(cwd: &Path, argv: &[&str]) -> Result<String> {
        let parsed = cli::parse_args(argv.iter().map(OsString::from))?;
        let mut out = Vec::new();
        execute(
            parsed,
            cwd,
            &mut out,
            false,
            |_root, _prompt| Ok(()),
            |_root, branch| Ok(branch.to_string()),
        )?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[test]
    fn full_nested_wiki_workflow_for_agents() {
        let temp = TempDir::new("nested-workflow");
        let wiki = temp.path.join("docs/roadmap");

        // 1. Init with zero side effects directly targeting docs/roadmap
        run_cli(&temp.path, &["init", "docs/roadmap"]).unwrap();
        assert!(wiki.join("TODO.md").is_file());
        assert!(!temp.path.join("CLAUDE.md").exists());
        assert!(!temp.path.join("AGENTS.md").exists());

        // Set up `.to` pointer in main repo root
        fs::write(temp.path.join(".to"), "docs/roadmap\n").unwrap();

        // Create Home.md with markers
        fs::write(
            wiki.join("Home.md"),
            "# Flowie 路线图\n\n<!-- to:home:start -->\n<!-- to:home:end -->\n",
        )
        .unwrap();

        // 2. Add nested scope tasks with long notes & --done historical entry
        run_cli(
            &temp.path,
            &[
                "add",
                "CloudKit 真机联调",
                "--scope",
                "ios",
                "--priority",
                "high",
                "--label",
                "manual,sync",
                "--note",
                "需要两台设备在 Development 环境测试。\n验证同天日记不重复。",
            ],
        )
        .unwrap();
        run_cli(
            &temp.path,
            &[
                "add",
                "UIKit 大纲页落地",
                "--scope",
                "ios",
                "--done",
                "--note",
                "已在模拟器验收通过，12 层嵌套显示正常。",
            ],
        )
        .unwrap();

        // 3. Edit text and append note inline
        run_cli(
            &temp.path,
            &[
                "edit",
                "ios:1",
                "CloudKit Mac + iPhone 真机联调",
                "--append-note",
                "验证换账户场景。",
            ],
        )
        .unwrap();

        // 4. `to open` hides completed tasks
        let open_out = run_cli(&temp.path, &["open", "--scope", "ios"]).unwrap();
        assert!(open_out.contains("CloudKit Mac + iPhone 真机联调"));
        assert!(!open_out.contains("UIKit 大纲页落地"));

        // 5. `to show` displays full notes
        let show_out = run_cli(&temp.path, &["show", "ios:1"]).unwrap();
        assert!(show_out.contains("验证同天日记不重复。"));
        assert!(show_out.contains("验证换账户场景。"));

        // 6. `--json` output works cleanly for agents
        let json_out = run_cli(&temp.path, &["ls", "--scope", "ios", "--json"]).unwrap();
        assert!(json_out.contains("\"ref\": \"ios:1\""));
        assert!(json_out.contains("\"notes\": [\"需要两台设备在 Development 环境测试。\""));

        // 7. Home.md was auto-synced!
        let home = fs::read_to_string(wiki.join("Home.md")).unwrap();
        assert!(home.contains("CloudKit Mac + iPhone 真机联调"));
        assert!(home.contains("<summary>已完成记录（1 项）</summary>"));
        assert!(home.contains("UIKit 大纲页落地"));

        // 8. Archive moves completed top-level items to Archive.md and updates Home.md
        run_cli(&temp.path, &["archive", "--scope", "ios"]).unwrap();
        let archive = fs::read_to_string(wiki.join("Archive.md")).unwrap();
        assert!(archive.contains("UIKit 大纲页落地"));
        assert!(archive.contains("已在模拟器验收通过"));

        let ios_todo = fs::read_to_string(wiki.join("ios/TODO-ios.md")).unwrap();
        assert!(!ios_todo.contains("UIKit 大纲页落地"));
        assert!(ios_todo.contains("CloudKit Mac + iPhone 真机联调"));

        let home_after = fs::read_to_string(wiki.join("Home.md")).unwrap();
        assert!(home_after.contains("[Archive](Archive)"));
    }

    #[test]
    fn cross_scope_move_preserves_subtree_and_notes() {
        let temp = TempDir::new("cross-scope-move");
        run_cli(&temp.path, &["init"]).unwrap();
        run_cli(
            &temp.path,
            &["add", "Epic A", "--scope", "sync", "--note", "epic note"],
        )
        .unwrap();
        run_cli(
            &temp.path,
            &["add", "Child A1", "--parent", "sync:1", "--note", "child note"],
        )
        .unwrap();

        run_cli(&temp.path, &["mv", "sync:1", "--scope", "ios/v1"]).unwrap();

        let sync_md = fs::read_to_string(temp.path.join("sync/TODO-sync.md")).unwrap();
        assert!(!sync_md.contains("Epic A"));

        let ios_md = fs::read_to_string(temp.path.join("ios/v1/TODO-ios-v1.md")).unwrap();
        assert!(ios_md.contains("- [ ] Epic A"));
        assert!(ios_md.contains("  epic note"));
        assert!(ios_md.contains("  - [ ] Child A1"));
        assert!(ios_md.contains("    child note"));
    }

    #[test]
    fn add_help_prints_usage_and_never_creates_help_task() {
        let temp = TempDir::new("add-help-safe");
        // Works even before `to init`
        let help_before_init = run_cli(&temp.path, &["add", "--help"]).unwrap();
        assert!(help_before_init.contains("Usage: to add"));

        // Works after `to init` without mutating `TODO.md`
        run_cli(&temp.path, &["init"]).unwrap();
        let before = fs::read_to_string(temp.path.join("TODO.md")).unwrap();
        let help_out = run_cli(&temp.path, &["add", "--help"]).unwrap();
        assert!(help_out.contains("Usage: to add"));
        let after = fs::read_to_string(temp.path.join("TODO.md")).unwrap();
        assert_eq!(before, after);
        assert!(!after.contains("--help"));
    }

    #[test]
    fn update_note_workflows_across_edit_note_and_done() {
        let temp = TempDir::new("update-note-e2e");
        run_cli(&temp.path, &["init"]).unwrap();
        run_cli(
            &temp.path,
            &["add", "Parser migration", "--note", "old note"],
        )
        .unwrap();

        // 1. `to edit <ref> --update-note` replaces the note cleanly (including hyphen bullets)
        run_cli(
            &temp.path,
            &[
                "edit",
                "1",
                "--update-note",
                "- switched to clap\n- subcommand --help works",
            ],
        )
        .unwrap();
        let show1 = run_cli(&temp.path, &["show", "1"]).unwrap();
        assert!(!show1.contains("old note"));
        assert!(show1.contains("- switched to clap"));
        assert!(show1.contains("- subcommand --help works"));

        // 2. `to note <ref> --append` appends to existing note
        run_cli(&temp.path, &["note", "1", "--append", "- tests added"]).unwrap();
        let show2 = run_cli(&temp.path, &["show", "1"]).unwrap();
        assert!(show2.contains("- switched to clap"));
        assert!(show2.contains("- tests added"));

        // 3. `to done <ref> --update-note ... --archive` updates note and archives it
        run_cli(
            &temp.path,
            &[
                "done",
                "1",
                "--update-note",
                "Shipped and verified.",
                "--archive",
            ],
        )
        .unwrap();

        let archive = fs::read_to_string(temp.path.join("Archive.md")).unwrap();
        assert!(archive.contains("- [x] Parser migration"));
        assert!(archive.contains("  Shipped and verified."));
        assert!(!archive.contains("switched to clap"));
    }
}
