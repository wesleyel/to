mod cli;
mod error;
mod export;
mod model;
mod query;
mod table;

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use clap::Parser;
use serde::{Deserialize, Serialize};

use cli::{AddArgs, Cli, DoneArgs, EditArgs, ExportArgs, LsArgs, SubCmd, UndoneArgs};
pub use error::{AppError, Result};
use export::{export_markdown, ExportConfig, ExportFormat, ExportSort, GroupDim};
use model::{
    atomic_write, clean_scope, clean_tags, is_iso_date, parse_metadata, resolve_rel,
    resolve_todo_path, split_note_text, today_iso_date, NotePatch, Priority, Task, TaskPatch,
    TodoList,
};
use query::{filter_indices, QuerySpec, SortBy, StatusFilter};
use table::{render_table, task_to_json, TaskJson};

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AddPayload {
    One(AddItemJson),
    Many(Vec<AddItemJson>),
}

#[derive(Debug, Deserialize)]
struct AddItemJson {
    title: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    priority: Option<Priority>,
    #[serde(default)]
    added: Option<String>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    done_at: Option<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    parent: Option<usize>,
    #[serde(default)]
    subtasks: Vec<AddItemJson>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EditPatchJson {
    title: Option<String>,
    scope: Option<serde_json::Value>,
    tags: Option<Vec<String>>,
    add_tags: Vec<String>,
    rm_tags: Vec<String>,
    priority: Option<serde_json::Value>,
    added: Option<serde_json::Value>,
    note: Option<String>,
    append_note: Option<String>,
    clear_note: bool,
    parent: Option<usize>,
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    let cwd = env::current_dir()?;
    let mut stdout = io::stdout();
    execute(cli, &cwd, &mut stdout)
}

pub fn execute<W: Write>(mut cli: Cli, cwd: &Path, writer: &mut W) -> Result<()> {
    if cli.dir.is_none() {
        if let Some(v) = env::var_os("TO_DIR") {
            if !v.is_empty() {
                cli.dir = Some(PathBuf::from(v));
            }
        }
    }

    let file_ref = cli.file.as_deref();
    let dir_ref = cli.dir.as_deref();
    let json_out = cli.json;

    match cli.command.unwrap_or(SubCmd::Ls(LsArgs::default())) {
        SubCmd::Ls(args) => cmd_ls(cwd, file_ref, dir_ref, args, json_out, writer),
        SubCmd::Show { id } => cmd_show(cwd, file_ref, dir_ref, id, json_out, writer),
        SubCmd::Add(args) => cmd_add(cwd, file_ref, dir_ref, args, json_out, writer),
        SubCmd::Edit(args) => cmd_edit(cwd, file_ref, dir_ref, args, json_out, writer),
        SubCmd::Done(args) => cmd_done(cwd, file_ref, dir_ref, args, json_out, writer),
        SubCmd::Undone(args) => cmd_undone(cwd, file_ref, dir_ref, args, json_out, writer),
        SubCmd::Rm { ids } => cmd_rm(cwd, file_ref, dir_ref, ids, json_out, writer),
        SubCmd::Export(args) => cmd_export(cwd, file_ref, dir_ref, args, json_out, writer),
    }
}

fn read_json_input(cwd: &Path, path: &Path) -> Result<String> {
    if path == Path::new("-") {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf)?;
        Ok(buf)
    } else {
        Ok(fs::read_to_string(resolve_rel(cwd, path))?)
    }
}

fn cmd_ls<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    args: LsArgs,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, false)?;
    let list = TodoList::load(&path)?;

    let mut q = if let Some(ref input_path) = args.input {
        let raw = read_json_input(cwd, input_path)?;
        serde_json::from_str::<QuerySpec>(&raw)?
    } else {
        QuerySpec::default()
    };

    let joined_q = args.query.join(" ");
    if !joined_q.trim().is_empty() {
        q.query = Some(joined_q.trim().to_string());
    }
    if !args.scopes.is_empty() {
        for raw in args.scopes {
            for s in raw.split(',') {
                if !s.trim().is_empty() {
                    q.scopes.push(clean_scope(s)?);
                }
            }
        }
    }
    if !args.tags.is_empty() {
        q.tags.extend(clean_tags(args.tags)?);
    }
    if args.open {
        q.status = StatusFilter::Open;
    } else if args.done {
        q.status = StatusFilter::Done;
    } else if args.all {
        q.status = StatusFilter::All;
    }
    if args.now {
        q.priority = Some(Priority::Now);
    } else if args.later {
        q.priority = Some(Priority::Later);
    } else if let Some(ref raw_p) = args.priority {
        q.priority = Some(Priority::parse(raw_p)?);
    }
    if let Some(s) = args.since {
        if !is_iso_date(&s) {
            return Err(AppError::InvalidArgs(format!(
                "invalid `--since` date `{s}`: expected YYYY-MM-DD"
            )));
        }
        q.since = Some(s);
    }
    if let Some(b) = args.before {
        if !is_iso_date(&b) {
            return Err(AppError::InvalidArgs(format!(
                "invalid `--before` date `{b}`: expected YYYY-MM-DD"
            )));
        }
        q.before = Some(b);
    }
    if let Some(ref raw_sort) = args.sort {
        q.sort = SortBy::parse(raw_sort).map_err(AppError::InvalidArgs)?;
    }
    if args.notes {
        q.show_notes = true;
    }

    let indices = filter_indices(&list, &q);
    if json_out {
        #[derive(Serialize)]
        struct LsResponse<'a> {
            file: String,
            count: usize,
            tasks: Vec<TaskJson<'a>>,
        }
        let tasks: Vec<TaskJson<'_>> = indices.iter().map(|&i| task_to_json(&list, i)).collect();
        let resp = LsResponse {
            file: path.display().to_string(),
            count: tasks.len(),
            tasks,
        };
        writeln!(writer, "{}", serde_json::to_string_pretty(&resp)?)?;
    } else {
        write!(writer, "{}", render_table(&list, &indices, q.show_notes))?;
    }
    Ok(())
}

fn cmd_show<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    id: usize,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, false)?;
    let list = TodoList::load(&path)?;
    let subtree = list.subtree(id)?;
    let zero = id - 1;

    if json_out {
        #[derive(Serialize)]
        struct ShowResponse<'a> {
            task: TaskJson<'a>,
            subtasks: Vec<TaskJson<'a>>,
        }
        let resp = ShowResponse {
            task: task_to_json(&list, zero),
            subtasks: (1..subtree.len())
                .map(|off| task_to_json(&list, zero + off))
                .collect(),
        };
        writeln!(writer, "{}", serde_json::to_string_pretty(&resp)?)?;
        return Ok(());
    }

    let root = &subtree[0];
    writeln!(
        writer,
        "#{} [{}] {}",
        id,
        if root.done {
            "done"
        } else {
            root.horizon().as_str()
        },
        root.text
    )?;
    if let Some(s) = list.effective_scope(zero) {
        writeln!(writer, "  Scope:  {s}")?;
    }
    let tags = list.effective_tags(zero);
    if !tags.is_empty() {
        writeln!(
            writer,
            "  Tags:   {}",
            tags.iter()
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" ")
        )?;
    }
    if let Some(ref d) = root.added {
        writeln!(writer, "  Added:  {d}")?;
    }
    if let Some(ref d) = root.done_at {
        writeln!(writer, "  Done:   {d}")?;
    }
    if !root.notes.is_empty() {
        writeln!(writer, "  Notes:")?;
        for line in &root.notes {
            writeln!(writer, "    {line}")?;
        }
    }
    if subtree.len() > 1 {
        writeln!(writer, "  Subtasks:")?;
        let base_indent = root.indent;
        for (off, child) in subtree.iter().enumerate().skip(1) {
            let rel = child.indent.saturating_sub(base_indent);
            let pad = "  ".repeat(rel);
            let marker = if child.done { "x" } else { "-" };
            writeln!(writer, "  {pad}#{}. {marker} {}", id + off, child.text)?;
            for line in &child.notes {
                if !line.is_empty() {
                    writeln!(writer, "  {pad}    {line}")?;
                }
            }
        }
    }
    Ok(())
}

fn cmd_add<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    args: AddArgs,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, true)?;
    let mut list = if path.is_file() {
        TodoList::load(&path)?
    } else {
        TodoList::default()
    };

    let today = today_iso_date();
    let mut added_ids = Vec::new();

    if let Some(ref input_path) = args.input {
        let raw = read_json_input(cwd, input_path)?;
        let payload: AddPayload = serde_json::from_str(&raw)?;
        let items = match payload {
            AddPayload::One(item) => vec![item],
            AddPayload::Many(many) => many,
        };
        for item in items {
            let parent = item.parent.or(args.parent);
            insert_json_item(&mut list, parent, item, &today, &mut added_ids)?;
        }
    } else {
        let raw_title = args.title.join(" ");
        if raw_title.trim().is_empty() {
            return Err(AppError::InvalidArgs(
                "missing task title (or pass `--input <json>` / `-i -`)".to_string(),
            ));
        }
        let inline = parse_metadata(&raw_title)?;
        let scope = match args.scope {
            Some(ref s) => Some(clean_scope(s)?),
            None => inline.scope,
        };
        let mut tags = inline.tags;
        for t in clean_tags(args.tags)? {
            if !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                tags.push(t);
            }
        }
        let priority = if args.now {
            Some(Priority::Now)
        } else if args.later {
            Some(Priority::Later)
        } else {
            inline.priority
        };
        let added = match args.added {
            Some(d) => {
                if !is_iso_date(&d) {
                    return Err(AppError::InvalidArgs(format!(
                        "invalid `--added` date `{d}`: expected YYYY-MM-DD"
                    )));
                }
                Some(d)
            }
            None => inline.added.or_else(|| Some(today.clone())),
        };
        let done_at = if args.done {
            inline.done_at.or(Some(today))
        } else {
            inline.done_at
        };
        let notes = if args.note.is_empty() {
            Vec::new()
        } else {
            split_note_text(&args.note.join("\n"))
        };

        let task = Task {
            done: args.done,
            text: inline.text,
            indent: 0,
            scope,
            tags,
            priority,
            added,
            done_at,
            notes,
        };
        let new_id = list.add(args.parent, task)?;
        added_ids.push(new_id);
    }

    list.save(&path)?;

    if json_out {
        let tasks: Vec<TaskJson<'_>> = added_ids
            .iter()
            .map(|&id| task_to_json(&list, id - 1))
            .collect();
        writeln!(writer, "{}", serde_json::to_string_pretty(&tasks)?)?;
    } else {
        for id in added_ids {
            let t = list.task(id)?;
            writeln!(writer, "Added #{id}: {}", t.render_line_content())?;
        }
    }
    Ok(())
}

fn insert_json_item(
    list: &mut TodoList,
    parent: Option<usize>,
    item: AddItemJson,
    today: &str,
    added_ids: &mut Vec<usize>,
) -> Result<()> {
    let inline = parse_metadata(&item.title)?;
    let scope = match item.scope {
        Some(s) => Some(clean_scope(&s)?),
        None => inline.scope,
    };
    let mut tags = inline.tags;
    for t in clean_tags(item.tags)? {
        if !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
            tags.push(t);
        }
    }
    let priority = item.priority.or(inline.priority);
    let added = match item.added {
        Some(d) => {
            if !is_iso_date(&d) {
                return Err(AppError::InvalidArgs(format!(
                    "invalid `added` date `{d}`: expected YYYY-MM-DD"
                )));
            }
            Some(d)
        }
        None => inline.added.or_else(|| Some(today.to_string())),
    };
    let done_at = if item.done {
        match item.done_at {
            Some(d) => {
                if !is_iso_date(&d) {
                    return Err(AppError::InvalidArgs(format!(
                        "invalid `done_at` date `{d}`: expected YYYY-MM-DD"
                    )));
                }
                Some(d)
            }
            None => inline.done_at.or_else(|| Some(today.to_string())),
        }
    } else {
        inline.done_at
    };
    let mut notes = if let Some(n) = item.note {
        split_note_text(&n)
    } else {
        Vec::new()
    };
    if !item.notes.is_empty() {
        notes.extend(item.notes);
    }

    let task = Task {
        done: item.done,
        text: inline.text,
        indent: 0,
        scope,
        tags,
        priority,
        added,
        done_at,
        notes,
    };
    let id = list.add(parent, task)?;
    added_ids.push(id);
    for child in item.subtasks {
        insert_json_item(list, Some(id), child, today, added_ids)?;
    }
    Ok(())
}

fn cmd_edit<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    args: EditArgs,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, false)?;
    let mut list = TodoList::load(&path)?;
    let mut patch = TaskPatch::default();
    let mut reparent_to: Option<usize> = None;

    if let Some(ref input_path) = args.input {
        let raw = read_json_input(cwd, input_path)?;
        let j: EditPatchJson = serde_json::from_str(&raw)?;
        patch.text = j.title;
        if let Some(val) = j.scope {
            if val.is_null() {
                patch.scope = Some(None);
            } else if let Some(s) = val.as_str() {
                patch.scope = Some(Some(s.to_string()));
            }
        }
        patch.replace_tags = j.tags;
        patch.add_tags = j.add_tags;
        patch.rm_tags = j.rm_tags;
        if let Some(val) = j.priority {
            if val.is_null() {
                patch.priority = Some(None);
            } else if let Some(p) = val.as_str() {
                patch.priority = Some(Some(Priority::parse(p)?));
            }
        }
        if let Some(val) = j.added {
            if val.is_null() {
                patch.added = Some(None);
            } else if let Some(d) = val.as_str() {
                if !is_iso_date(d) {
                    return Err(AppError::InvalidArgs(format!(
                        "invalid `added` date `{d}`: expected YYYY-MM-DD"
                    )));
                }
                patch.added = Some(Some(d.to_string()));
            }
        }
        if j.clear_note {
            patch.note = NotePatch::Clear;
        } else if let Some(n) = j.note {
            patch.note = NotePatch::Set(split_note_text(&n));
        } else if let Some(n) = j.append_note {
            patch.note = NotePatch::Append(split_note_text(&n));
        }
        reparent_to = j.parent;
    }

    if !args.positional_title.is_empty() {
        patch.text = Some(args.positional_title.join(" "));
    } else if let Some(t) = args.title {
        patch.text = Some(t);
    }

    if let Some(ref s) = args.scope {
        if matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "none" | "clear" | "-"
        ) {
            patch.scope = Some(None);
        } else {
            patch.scope = Some(Some(s.clone()));
        }
    }

    if !args.tags.is_empty() {
        let clear = args.tags.iter().all(|t| {
            matches!(
                t.trim().to_ascii_lowercase().as_str(),
                "none" | "clear" | "-"
            )
        });
        if clear {
            patch.replace_tags = Some(Vec::new());
        } else {
            patch.replace_tags = Some(args.tags);
        }
    }
    if !args.add_tags.is_empty() {
        patch.add_tags.extend(args.add_tags);
    }
    if !args.rm_tags.is_empty() {
        patch.rm_tags.extend(args.rm_tags);
    }

    if args.now {
        patch.priority = Some(Some(Priority::Now));
    } else if args.later {
        patch.priority = Some(Some(Priority::Later));
    } else if args.clear_priority {
        patch.priority = Some(None);
    }

    if args.clear_note {
        patch.note = NotePatch::Clear;
    } else if !args.note.is_empty() {
        patch.note = NotePatch::Set(split_note_text(&args.note.join("\n")));
    } else if !args.append_note.is_empty() {
        patch.note = NotePatch::Append(split_note_text(&args.append_note.join("\n")));
    }

    if let Some(p) = args.parent {
        reparent_to = Some(p);
    }

    let mut final_id = list.edit(args.id, patch)?;
    if let Some(new_parent) = reparent_to {
        final_id = list.reparent(final_id, new_parent)?;
    }

    list.save(&path)?;

    if json_out {
        writeln!(
            writer,
            "{}",
            serde_json::to_string_pretty(&task_to_json(&list, final_id - 1))?
        )?;
    } else {
        writeln!(
            writer,
            "Updated #{final_id}: {}",
            list.task(final_id)?.render_line_content()
        )?;
    }
    Ok(())
}

fn cmd_done<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    args: DoneArgs,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, false)?;
    let mut list = TodoList::load(&path)?;
    let date = match args.date {
        Some(d) => {
            if !is_iso_date(&d) {
                return Err(AppError::InvalidArgs(format!(
                    "invalid `--date` `{d}`: expected YYYY-MM-DD"
                )));
            }
            d
        }
        None => today_iso_date(),
    };
    let note_patch = if !args.note.is_empty() {
        NotePatch::Set(split_note_text(&args.note.join("\n")))
    } else if !args.append_note.is_empty() {
        NotePatch::Append(split_note_text(&args.append_note.join("\n")))
    } else {
        NotePatch::Keep
    };

    let unique = dedup_ids(&args.ids);
    for &id in &unique {
        list.edit(
            id,
            TaskPatch {
                done: Some(true),
                done_at: Some(Some(date.clone())),
                note: note_patch.clone(),
                ..Default::default()
            },
        )?;
    }
    list.save(&path)?;

    if json_out {
        let items: Vec<TaskJson<'_>> = unique
            .iter()
            .map(|&id| task_to_json(&list, id - 1))
            .collect();
        writeln!(writer, "{}", serde_json::to_string_pretty(&items)?)?;
    } else {
        for id in unique {
            writeln!(
                writer,
                "Done #{id}: {}",
                list.task(id)?.render_line_content()
            )?;
        }
    }
    Ok(())
}

fn cmd_undone<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    args: UndoneArgs,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, false)?;
    let mut list = TodoList::load(&path)?;
    let note_patch = if !args.note.is_empty() {
        NotePatch::Set(split_note_text(&args.note.join("\n")))
    } else if !args.append_note.is_empty() {
        NotePatch::Append(split_note_text(&args.append_note.join("\n")))
    } else {
        NotePatch::Keep
    };

    let unique = dedup_ids(&args.ids);
    for &id in &unique {
        list.edit(
            id,
            TaskPatch {
                done: Some(false),
                done_at: Some(None),
                note: note_patch.clone(),
                ..Default::default()
            },
        )?;
    }
    list.save(&path)?;

    if json_out {
        let items: Vec<TaskJson<'_>> = unique
            .iter()
            .map(|&id| task_to_json(&list, id - 1))
            .collect();
        writeln!(writer, "{}", serde_json::to_string_pretty(&items)?)?;
    } else {
        for id in unique {
            writeln!(
                writer,
                "Reopened #{id}: {}",
                list.task(id)?.render_line_content()
            )?;
        }
    }
    Ok(())
}

fn cmd_rm<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    ids: Vec<usize>,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, false)?;
    let mut list = TodoList::load(&path)?;
    let mut unique = dedup_ids(&ids);
    unique.sort_unstable_by(|a, b| b.cmp(a));

    let mut removed = Vec::new();
    for id in unique {
        if id <= list.tasks.len() {
            let chunk = list.remove_subtree(id)?;
            removed.push((id, chunk[0].text.clone(), chunk.len()));
        } else {
            return Err(AppError::InvalidId {
                id,
                len: list.tasks.len(),
            });
        }
    }
    list.save(&path)?;

    if json_out {
        #[derive(Serialize)]
        struct Removed<'a> {
            id: usize,
            title: &'a str,
            count: usize,
        }
        let items: Vec<Removed<'_>> = removed
            .iter()
            .map(|(id, title, count)| Removed {
                id: *id,
                title,
                count: *count,
            })
            .collect();
        writeln!(writer, "{}", serde_json::to_string_pretty(&items)?)?;
    } else {
        for (id, title, count) in removed {
            if count > 1 {
                writeln!(writer, "Removed #{id} (+{} subtasks): {title}", count - 1)?;
            } else {
                writeln!(writer, "Removed #{id}: {title}")?;
            }
        }
    }
    Ok(())
}

fn cmd_export<W: Write>(
    cwd: &Path,
    file_ref: Option<&Path>,
    dir_ref: Option<&Path>,
    args: ExportArgs,
    json_out: bool,
    writer: &mut W,
) -> Result<()> {
    let path = resolve_todo_path(cwd, file_ref, dir_ref, false)?;
    let list = TodoList::load(&path)?;

    let mut cfg = if let Some(ref input_path) = args.input {
        let raw = read_json_input(cwd, input_path)?;
        serde_json::from_str::<ExportConfig>(&raw)?
    } else {
        ExportConfig::default()
    };

    if let Some(out) = args.output {
        cfg.output = Some(out.display().to_string());
    }
    if let Some(ref fmt) = args.format {
        cfg.format = ExportFormat::parse(fmt).map_err(AppError::InvalidArgs)?;
    }
    if let Some(ref grp) = args.group {
        let mut dims = Vec::new();
        for part in grp.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                dims.push(GroupDim::parse(trimmed).map_err(AppError::InvalidArgs)?);
            }
        }
        cfg.group_by = dims;
    }
    if let Some(ref plats) = args.platforms {
        cfg.platforms = plats
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(ref s) = args.sort {
        cfg.sort = ExportSort::parse(s).map_err(AppError::InvalidArgs)?;
    }
    if args.open_only {
        cfg.include_done = false;
    }
    if args.no_summary {
        cfg.summary = false;
    }
    if let Some(t) = args.title {
        cfg.title = t;
    }

    let rendered = export_markdown(&list, &cfg);
    if let Some(ref out_rel) = cfg.output {
        let out_path = resolve_rel(cwd, Path::new(out_rel));
        atomic_write(&out_path, &rendered)?;
        if json_out {
            writeln!(
                writer,
                "{{\"output\": {}, \"tasks\": {}}}",
                serde_json::to_string(&out_path.display().to_string())?,
                list.tasks.len()
            )?;
        } else {
            writeln!(
                writer,
                "Exported {} tasks to {}",
                list.tasks.len(),
                out_path.display()
            )?;
        }
    } else if json_out {
        writeln!(
            writer,
            "{{\"markdown\": {}}}",
            serde_json::to_string(&rendered)?
        )?;
    } else {
        write!(writer, "{rendered}")?;
    }
    Ok(())
}

fn dedup_ids(ids: &[usize]) -> Vec<usize> {
    let mut out = Vec::new();
    for &id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let p = std::env::temp_dir().join(format!("to-v3-{name}-{unique}"));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run_args(cwd: &Path, args: &[&str]) -> Result<String> {
        let argv = std::iter::once("to").chain(args.iter().copied());
        let cli = Cli::try_parse_from(argv).map_err(|e| AppError::InvalidArgs(e.to_string()))?;
        let mut buf = Vec::new();
        execute(cli, cwd, &mut buf)?;
        Ok(String::from_utf8(buf).unwrap())
    }

    #[test]
    fn roundtrips_todo_txt_with_x_prefix_scopes_tags_dates_and_notes() {
        let src = "\
- 加宽圆点点击区域 +editor @now @added(2026-12-03)
  2026-12-03 圆点不放大。
- GPUI 原型 +ios #ios @later @added(2026-12-03)
  - 小屏界面 @added(2026-12-04)
  x 导航历史 @added(2026-12-04) @done(2026-12-04)
x 最小化快捷键 +keymap #mac @added(2026-12-03) @done(2026-12-03)
";
        let list = TodoList::parse(src).unwrap();
        assert_eq!(list.tasks.len(), 5);
        assert_eq!(list.effective_scope(2), Some("ios"));
        assert_eq!(list.effective_scope(3), Some("ios"));
        assert_eq!(list.effective_tags(2), vec!["ios"]);
        assert!(list.tasks[3].done);
        assert_eq!(list.tasks[3].done_at.as_deref(), Some("2026-12-04"));
        assert!(list.tasks[4].done);
        assert_eq!(list.render(), src);
    }

    #[test]
    fn supports_json_batch_add_filter_edit_done_undone_and_gfm_export() {
        let temp = TempDir::new("e2e");
        let json_in = temp.0.join("add.json");
        fs::write(
            &json_in,
            r#"{
  "title": "GPUI 版 iOS 原型",
  "scope": "ios",
  "tags": ["ios"],
  "priority": "later",
  "added": "2026-12-03",
  "note": "2026-12-04 关联 PR #33",
  "subtasks": [
    { "title": "重做小屏界面", "added": "2026-12-04" },
    { "title": "补 VoiceOver", "tags": ["manual"], "added": "2026-12-04" }
  ]
}"#,
        )
        .unwrap();

        run_args(&temp.0, &["add", "-i", json_in.to_str().unwrap()]).unwrap();
        run_args(
            &temp.0,
            &[
                "add",
                "阅读模式",
                "--scope",
                "any-custom-scope",
                "--now",
                "--added",
                "2026-12-04",
            ],
        )
        .unwrap();

        // Filter inherited scope & tag via table and JSON
        let ls_json =
            run_args(&temp.0, &["--json", "ls", "--scope", "ios", "--tag", "ios"]).unwrap();
        assert!(ls_json.contains("\"count\": 3"));
        assert!(ls_json.contains("补 VoiceOver"));

        let ls_table = run_args(&temp.0, &["ls", "--open"]).unwrap();
        assert!(ls_table.contains("any-custom-scope"));
        assert!(ls_table.contains("阅读模式"));

        // Mark subtask #2 done and reopen
        run_args(&temp.0, &["done", "2", "--date", "2026-12-04"]).unwrap();
        let todo_txt = fs::read_to_string(temp.0.join("todo.txt")).unwrap();
        assert!(todo_txt.contains("  x 重做小屏界面 @added(2026-12-04) @done(2026-12-04)"));

        run_args(&temp.0, &["undone", "2"]).unwrap();
        let todo_txt2 = fs::read_to_string(temp.0.join("todo.txt")).unwrap();
        assert!(todo_txt2.contains("  - 重做小屏界面 @added(2026-12-04)\n"));

        // Export to GFM via JSON config
        let export_cfg = temp.0.join("export.json");
        fs::write(
            &export_cfg,
            r#"{
  "output": "wiki/TODO.md",
  "group_by": ["scope", "platform", "horizon"],
  "platforms": ["mac", "ios", "web", "linux"],
  "scopes": {
    "any-custom-scope": "阅读扩展",
    "ios": "iOS"
  }
}"#,
        )
        .unwrap();
        run_args(&temp.0, &["export", "-i", export_cfg.to_str().unwrap()]).unwrap();

        let md = fs::read_to_string(temp.0.join("wiki/TODO.md")).unwrap();
        assert!(md.contains("## any-custom-scope · 阅读扩展"));
        assert!(md.contains("### all"));
        assert!(md.contains("#### 🔥 当前在做"));
        assert!(md.contains("- [ ] 阅读模式 (2026-12-04)"));
        assert!(md.contains("## ios · iOS"));
        assert!(md.contains("  - [ ] 补 VoiceOver `#manual` (2026-12-04)"));

        // Default horizon-only export sorted by scope order
        let horizon_out = run_args(&temp.0, &["export", "--group", "horizon"]).unwrap();
        assert!(horizon_out.contains("## 🔥 当前在做"));
        assert!(horizon_out.contains("## ⏳ 长期计划"));
        assert!(horizon_out.contains("`+any-custom-scope`"));
        assert!(horizon_out.contains("`+ios`"));
    }
}
