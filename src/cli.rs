use std::ffi::OsString;
use std::path::PathBuf;

use crate::error::{AppError, Result};
use crate::project::normalize_scope;
use crate::todo::{clean_label, Priority};

pub const HELP_TEXT: &str = "\
to - Markdown project & roadmap task manager (for humans & agents)

Global options (accepted anywhere):
  -C, --dir <dir>       Use <dir> directly as the `to` root (or set TO_DIR)
  --json                Machine-readable JSON output for agents
  --no-sync             Skip auto-updating Home.md / _Sidebar.md after writes

Usage:
  to [ls] [query] [--scope <scope>] [--section <sec>] [--priority <high|medium|low>]
                  [--label <label>] [--open|--hide-done|--done|--all] [--notes]
      List tasks across root and nested directory scopes.

  to open [query] [filters...]
      Shortcut for `to ls --open` (hide completed tasks).

  to show <ref>
      Show full task details including multi-line notes and subtasks.

  to tree <ref>
      Show a task and its subtree (with notes).

  to next [--scope <scope>]
      Show the first unfinished task.

  to scopes
      List all nested directory boards under the root with open/done counts.

  to root
      Print the resolved `to` root directory and discovered board files.

  to init [dir] [--scope <nested/path>]
      Initialize `TODO.md` (or a nested scope board) with zero side effects.

  to add \"title\" [--scope <scope>] [--parent <ref>] [--section <sec>]
                   [--priority <high|medium|low>] [--label <label>]
                   [--note <text> | --note-file <path>] [--done]
      Add a task or subtask. Use `--note -` to read multi-line notes from stdin.

  to edit [<ref>] [\"new title\"] [--text <t>] [--priority <high|medium|low|none>]
          [--label <l1,l2>] [--add-label <l>] [--rm-label <l>]
          [--note <text> | --note-file <path>] [--append-note <text>] [--clear-note]
          [--section <sec>] [--done | --undone]
      Edit task text/notes/metadata directly from CLI; without flags opens $EDITOR.

  to mv <ref> <position>
  to mv <ref> [--scope <scope>] [--section <sec>]
      Move a task (with its subtasks and notes) by position, section, or scope.

  to done <ref> [ref ...] [--archive]
      Mark task(s) completed; with `--archive`, immediately archive completed subtrees.

  to uncheck <ref> [ref ...]
      Mark task(s) as not completed.

  to rm <ref> [ref ...]
      Remove task(s) along with their subtasks and notes.

  to archive [ref ...] [--scope <scope>] [--file <path>] [--dry-run]
      Move completed top-level subtrees (or specific completed refs) into Archive.md.

  to prune [--scope <scope>]
      Permanently delete completed tasks that have no open subtasks.

  to home [--init]
      Sync Home.md (between `<!-- to:home:start -->` and `<!-- to:home:end -->`)
      and _Sidebar.md (if marked). Use `--init` to add markers if missing.

  to scan [dir] [--scope <scope>]
      Scan git-tracked files for `TODO:` comments and add them.

  to do <ref> [ref ...] [-b <branch> | --create-branch]
      Launch `opencode` for task(s).

Task references (<ref>):
  - Global number: `1`, `5`
  - Scoped ref:    `ios:1`, `sync:2`, `ios/v1:3`, `root:1`

Root discovery:
  1. `-C <dir>` / `--dir <dir>` or `TO_DIR` env var -> uses <dir> directly as root.
  2. Otherwise searches upward for `.to` pointer file (containing target dir, e.g. `docs/roadmap`)
     or `TODO.md`.
";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GlobalOptions {
    pub dir: Option<PathBuf>,
    pub json: bool,
    pub no_sync: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCli {
    pub global: GlobalOptions,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskRef {
    Global(usize),
    Scoped { scope: String, index: usize },
}

impl TaskRef {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if let Some((scope_part, idx_part)) = trimmed.rsplit_once(':') {
            let scope = normalize_scope(scope_part)?;
            let index = idx_part.parse::<usize>().map_err(|_| {
                AppError::InvalidArgs(format!(
                    "invalid task reference `{raw}`: expected `<number>` or `<scope>:<number>`"
                ))
            })?;
            if index == 0 {
                return Err(AppError::InvalidArgs(format!(
                    "task number in `{raw}` must be >= 1"
                )));
            }
            return Ok(Self::Scoped { scope, index });
        }

        let index = trimmed.parse::<usize>().map_err(|_| {
            AppError::InvalidArgs(format!(
                "invalid task reference `{raw}`: expected `<number>` or `<scope>:<number>`"
            ))
        })?;
        if index == 0 {
            return Err(AppError::InvalidArgs(format!(
                "task number `{raw}` must be >= 1"
            )));
        }
        Ok(Self::Global(index))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Open,
    Done,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ListOptions {
    pub query: Option<String>,
    pub scopes: Vec<String>,
    pub section: Option<String>,
    pub priority: Option<Priority>,
    pub labels: Vec<String>,
    pub status: StatusFilter,
    pub show_notes: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteInput {
    Inline(String),
    File(PathBuf),
    Stdin,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EditArgs {
    pub text: Option<String>,
    pub priority: Option<Option<Priority>>,
    pub replace_labels: Option<Vec<String>>,
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub note: Option<NoteInput>,
    pub append_note: Option<NoteInput>,
    pub clear_note: bool,
    pub section: Option<String>,
    pub done: Option<bool>,
}

impl EditArgs {
    pub fn is_empty(&self) -> bool {
        self.text.is_none()
            && self.priority.is_none()
            && self.replace_labels.is_none()
            && self.add_labels.is_empty()
            && self.remove_labels.is_empty()
            && self.note.is_none()
            && self.append_note.is_none()
            && !self.clear_note
            && self.section.is_none()
            && self.done.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditCommand {
    OpenFile { scope: Option<String> },
    Task { target: TaskRef, args: EditArgs },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveTarget {
    Position(usize),
    Location {
        scope: Option<String>,
        section: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Init {
        dir: Option<PathBuf>,
        scope: Option<String>,
    },
    Root,
    Scopes,
    List(ListOptions),
    Show(TaskRef),
    Tree(TaskRef),
    Next {
        scope: Option<String>,
    },
    Add {
        text: String,
        scope: Option<String>,
        parent: Option<TaskRef>,
        section: Option<String>,
        priority: Option<Priority>,
        labels: Vec<String>,
        note: Option<NoteInput>,
        done: bool,
    },
    Edit(EditCommand),
    Move {
        from: TaskRef,
        target: MoveTarget,
    },
    Done {
        targets: Vec<TaskRef>,
        archive: bool,
    },
    Uncheck(Vec<TaskRef>),
    Remove(Vec<TaskRef>),
    Archive {
        targets: Vec<TaskRef>,
        scope: Option<String>,
        file: Option<PathBuf>,
        dry_run: bool,
    },
    Prune {
        scope: Option<String>,
    },
    Home {
        init: bool,
    },
    Scan {
        dir: Option<PathBuf>,
        scope: Option<String>,
    },
    Do {
        targets: Vec<TaskRef>,
        branch_name: Option<String>,
        create_branch: bool,
    },
}

pub fn parse_args<I>(args: I) -> Result<ParsedCli>
where
    I: IntoIterator<Item = OsString>,
{
    let raw_args = args
        .into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|_| AppError::InvalidArgs("arguments must be valid UTF-8".to_string()))
        })
        .collect::<Result<Vec<_>>>()?;

    let (global, remaining) = extract_global_options(&raw_args)?;

    let Some((command, rest)) = remaining.split_first() else {
        return Ok(ParsedCli {
            global,
            command: Command::List(ListOptions::default()),
        });
    };

    let command = match command.as_str() {
        "help" | "-h" | "--help" => Command::Help,
        "init" => parse_init_command(rest)?,
        "root" => expect_no_extra_args(rest, Command::Root)?,
        "scopes" => expect_no_extra_args(rest, Command::Scopes)?,
        "ls" | "list" => parse_list_command(rest, StatusFilter::All)?,
        "open" => parse_list_command(rest, StatusFilter::Open)?,
        "show" => parse_single_ref_command(rest, "show", Command::Show)?,
        "tree" => parse_single_ref_command(rest, "tree", Command::Tree)?,
        "next" => parse_next_command(rest)?,
        "add" => parse_add_command(rest)?,
        "edit" | "set" => parse_edit_command(rest)?,
        "mv" | "move" => parse_move_command(rest)?,
        "done" => parse_done_command(rest)?,
        "uncheck" | "reopen" => parse_refs_command(rest, "uncheck", Command::Uncheck)?,
        "rm" | "remove" => parse_refs_command(rest, "rm", Command::Remove)?,
        "archive" => parse_archive_command(rest)?,
        "prune" => parse_prune_command(rest)?,
        "home" | "sync-home" => parse_home_command(rest)?,
        "scan" => parse_scan_command(rest)?,
        "do" => parse_do_command(rest)?,
        other => {
            return Err(AppError::InvalidArgs(format!(
                "unknown command `{other}`: run `to --help` for usage"
            )))
        }
    };

    Ok(ParsedCli { global, command })
}

fn extract_global_options(args: &[String]) -> Result<(GlobalOptions, Vec<String>)> {
    let mut global = GlobalOptions::default();
    let mut remaining = Vec::with_capacity(args.len());
    let mut i = 0;
    let mut after_double_dash = false;

    while i < args.len() {
        let arg = &args[i];
        if after_double_dash {
            remaining.push(arg.clone());
            i += 1;
            continue;
        }
        if arg == "--" {
            after_double_dash = true;
            remaining.push(arg.clone());
            i += 1;
            continue;
        }
        if arg == "--json" {
            global.json = true;
            i += 1;
            continue;
        }
        if arg == "--no-sync" {
            global.no_sync = true;
            i += 1;
            continue;
        }
        if arg == "-C" || arg == "--dir" {
            let Some(val) = args.get(i + 1) else {
                return Err(AppError::InvalidArgs(format!(
                    "missing directory for `{arg}`: use `{arg} <dir>`"
                )));
            };
            global.dir = Some(PathBuf::from(val));
            i += 2;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--dir=") {
            if val.is_empty() {
                return Err(AppError::InvalidArgs(
                    "directory for `--dir=` cannot be empty".to_string(),
                ));
            }
            global.dir = Some(PathBuf::from(val));
            i += 1;
            continue;
        }
        remaining.push(arg.clone());
        i += 1;
    }

    Ok((global, remaining))
}

fn parse_init_command(rest: &[String]) -> Result<Command> {
    let mut dir = None;
    let mut scope = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" | "-S" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <nested/path>`".to_string(),
                    ));
                };
                scope = Some(normalize_scope(val)?);
                i += 2;
            }
            other if !other.starts_with('-') => {
                if dir.is_some() {
                    return Err(AppError::InvalidArgs(
                        "usage: `to init [dir] [--scope <nested/path>]`".to_string(),
                    ));
                }
                dir = Some(PathBuf::from(other));
                i += 1;
            }
            other => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown option `{other}` for `init`"
                )));
            }
        }
    }
    Ok(Command::Init { dir, scope })
}

fn parse_list_command(rest: &[String], default_status: StatusFilter) -> Result<Command> {
    let mut options = ListOptions {
        status: default_status,
        ..Default::default()
    };
    let mut query_parts = Vec::new();
    let mut i = 0;

    while i < rest.len() {
        match rest[i].as_str() {
            "--priority" | "-P" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing priority: use `--priority <high|medium|low>`".to_string(),
                    ));
                };
                options.priority = Some(Priority::parse(val)?);
                i += 2;
            }
            "--label" | "-l" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing label: use `--label <label>`".to_string(),
                    ));
                };
                append_labels(&mut options.labels, val)?;
                i += 2;
            }
            "--scope" | "-S" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <scope>`".to_string(),
                    ));
                };
                for part in val.split(',') {
                    let s = normalize_scope(part)?;
                    if !options.scopes.contains(&s) {
                        options.scopes.push(s);
                    }
                }
                i += 2;
            }
            "--section" | "-s" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing section: use `--section <name>`".to_string(),
                    ));
                };
                options.section = Some(val.clone());
                i += 2;
            }
            "--open" | "-o" | "--hide-done" => {
                options.status = StatusFilter::Open;
                i += 1;
            }
            "--done" => {
                options.status = StatusFilter::Done;
                i += 1;
            }
            "--all" | "-a" => {
                options.status = StatusFilter::All;
                i += 1;
            }
            "--notes" | "-n" => {
                options.show_notes = true;
                i += 1;
            }
            other => {
                query_parts.push(other.to_string());
                i += 1;
            }
        }
    }

    let query = query_parts.join(" ");
    let query = query.trim();
    if !query.is_empty() {
        options.query = Some(query.to_string());
    }

    Ok(Command::List(options))
}

fn parse_next_command(rest: &[String]) -> Result<Command> {
    let mut scope = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" | "-S" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <scope>`".to_string(),
                    ));
                };
                scope = Some(normalize_scope(val)?);
                i += 2;
            }
            other => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown argument `{other}` for `next`"
                )));
            }
        }
    }
    Ok(Command::Next { scope })
}

fn parse_add_command(rest: &[String]) -> Result<Command> {
    if rest.is_empty() {
        return Err(AppError::InvalidArgs(
            "missing task text: use `to add \"task text\"`".to_string(),
        ));
    }

    let mut scope = None;
    let mut parent = None;
    let mut section = None;
    let mut priority = None;
    let mut labels = Vec::new();
    let mut note = None;
    let mut done = false;
    let mut text_parts = Vec::new();
    let mut i = 0;
    let mut literal = false;

    while i < rest.len() {
        let val = rest[i].as_str();
        if literal {
            text_parts.push(rest[i].clone());
            i += 1;
            continue;
        }
        match val {
            "--" => {
                literal = true;
                i += 1;
            }
            "--scope" | "-S" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <scope>`".to_string(),
                    ));
                };
                scope = Some(normalize_scope(v)?);
                i += 2;
            }
            "--parent" | "-p" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing parent ref: use `--parent <ref>`".to_string(),
                    ));
                };
                parent = Some(TaskRef::parse(v)?);
                i += 2;
            }
            "--section" | "-s" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing section: use `--section <name>`".to_string(),
                    ));
                };
                section = Some(v.clone());
                i += 2;
            }
            "--priority" | "-P" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing priority: use `--priority <high|medium|low>`".to_string(),
                    ));
                };
                priority = Some(Priority::parse(v)?);
                i += 2;
            }
            "--label" | "-l" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing label: use `--label <label>`".to_string(),
                    ));
                };
                append_labels(&mut labels, v)?;
                i += 2;
            }
            "--note" | "-m" | "--desc" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing note text: use `--note <text>` or `--note -`".to_string(),
                    ));
                };
                note = Some(if v == "-" {
                    NoteInput::Stdin
                } else {
                    NoteInput::Inline(v.clone())
                });
                i += 2;
            }
            "--note-file" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing path: use `--note-file <path>`".to_string(),
                    ));
                };
                note = Some(NoteInput::File(PathBuf::from(v)));
                i += 2;
            }
            "--done" => {
                done = true;
                i += 1;
            }
            _ => {
                text_parts.push(rest[i].clone());
                i += 1;
            }
        }
    }

    let text = text_parts.join(" ");
    if text.trim().is_empty() {
        return Err(AppError::EmptyTask);
    }

    Ok(Command::Add {
        text,
        scope,
        parent,
        section,
        priority,
        labels,
        note,
        done,
    })
}

fn parse_edit_command(rest: &[String]) -> Result<Command> {
    if rest.is_empty() {
        return Ok(Command::Edit(EditCommand::OpenFile { scope: None }));
    }

    // `to edit --scope ios` -> open ios board file in $EDITOR.
    if rest.len() == 2 && matches!(rest[0].as_str(), "--scope" | "-S") {
        return Ok(Command::Edit(EditCommand::OpenFile {
            scope: Some(normalize_scope(&rest[1])?),
        }));
    }

    let target = TaskRef::parse(&rest[0])?;
    let mut args = EditArgs::default();
    let mut text_parts = Vec::new();
    let mut i = 1;
    let mut literal = false;

    while i < rest.len() {
        let val = rest[i].as_str();
        if literal {
            text_parts.push(rest[i].clone());
            i += 1;
            continue;
        }
        match val {
            "--" => {
                literal = true;
                i += 1;
            }
            "--text" | "-t" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing text: use `--text <new title>`".to_string(),
                    ));
                };
                args.text = Some(v.clone());
                i += 2;
            }
            "--priority" | "-P" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing priority: use `--priority <high|medium|low|none>`".to_string(),
                    ));
                };
                args.priority = Some(Priority::parse_optional(v)?);
                i += 2;
            }
            "--label" | "-l" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing label: use `--label <l1,l2>` (or `none`)".to_string(),
                    ));
                };
                if matches!(v.to_ascii_lowercase().as_str(), "none" | "clear" | "-") {
                    args.replace_labels = Some(Vec::new());
                } else {
                    let mut list = args.replace_labels.take().unwrap_or_default();
                    append_labels(&mut list, v)?;
                    args.replace_labels = Some(list);
                }
                i += 2;
            }
            "--add-label" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing label: use `--add-label <label>`".to_string(),
                    ));
                };
                append_labels(&mut args.add_labels, v)?;
                i += 2;
            }
            "--rm-label" | "--remove-label" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing label: use `--rm-label <label>`".to_string(),
                    ));
                };
                append_labels(&mut args.remove_labels, v)?;
                i += 2;
            }
            "--note" | "-m" | "--desc" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing note: use `--note <text>` or `--note -`".to_string(),
                    ));
                };
                args.note = Some(if v == "-" {
                    NoteInput::Stdin
                } else {
                    NoteInput::Inline(v.clone())
                });
                i += 2;
            }
            "--note-file" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing path: use `--note-file <path>`".to_string(),
                    ));
                };
                args.note = Some(NoteInput::File(PathBuf::from(v)));
                i += 2;
            }
            "--append-note" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing text: use `--append-note <text>`".to_string(),
                    ));
                };
                args.append_note = Some(if v == "-" {
                    NoteInput::Stdin
                } else {
                    NoteInput::Inline(v.clone())
                });
                i += 2;
            }
            "--clear-note" => {
                args.clear_note = true;
                i += 1;
            }
            "--section" | "-s" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing section: use `--section <name>`".to_string(),
                    ));
                };
                args.section = Some(v.clone());
                i += 2;
            }
            "--done" => {
                args.done = Some(true);
                i += 1;
            }
            "--undone" | "--open" => {
                args.done = Some(false);
                i += 1;
            }
            other if other.starts_with('-') => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown option `{other}` for `edit`"
                )));
            }
            _ => {
                text_parts.push(rest[i].clone());
                i += 1;
            }
        }
    }

    if !text_parts.is_empty() {
        if args.text.is_some() {
            return Err(AppError::InvalidArgs(
                "specify new text either positionally or with `--text`, not both".to_string(),
            ));
        }
        args.text = Some(text_parts.join(" "));
    }

    Ok(Command::Edit(EditCommand::Task { target, args }))
}

fn parse_move_command(rest: &[String]) -> Result<Command> {
    if rest.len() < 2 {
        return Err(AppError::InvalidArgs(
            "usage: `to mv <ref> <position>` or `to mv <ref> [--scope <scope>] [--section <sec>]`"
                .to_string(),
        ));
    }

    let from = TaskRef::parse(&rest[0])?;

    if rest.len() == 2 && !rest[1].starts_with('-') {
        let pos = rest[1].parse::<usize>().map_err(|_| {
            AppError::InvalidArgs(
                "target position must be a positive integer, or use `--section <sec>` / `--scope <scope>`"
                    .to_string(),
            )
        })?;
        return Ok(Command::Move {
            from,
            target: MoveTarget::Position(pos),
        });
    }

    let mut scope = None;
    let mut section = None;
    let mut i = 1;
    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" | "-S" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <scope>`".to_string(),
                    ));
                };
                scope = Some(normalize_scope(v)?);
                i += 2;
            }
            "--section" | "-s" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing section: use `--section <name>`".to_string(),
                    ));
                };
                section = Some(v.clone());
                i += 2;
            }
            other => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown option `{other}` for `mv`"
                )));
            }
        }
    }

    if scope.is_none() && section.is_none() {
        return Err(AppError::InvalidArgs(
            "usage: `to mv <ref> <position>` or `to mv <ref> [--scope <scope>] [--section <sec>]`"
                .to_string(),
        ));
    }

    Ok(Command::Move {
        from,
        target: MoveTarget::Location { scope, section },
    })
}

fn parse_done_command(rest: &[String]) -> Result<Command> {
    let mut targets = Vec::new();
    let mut archive = false;

    for val in rest {
        match val.as_str() {
            "--archive" | "-a" => archive = true,
            other => targets.push(TaskRef::parse(other)?),
        }
    }

    if targets.is_empty() {
        return Err(AppError::InvalidArgs(
            "usage: `to done <ref> [ref ...] [--archive]`".to_string(),
        ));
    }

    Ok(Command::Done { targets, archive })
}

fn parse_archive_command(rest: &[String]) -> Result<Command> {
    let mut targets = Vec::new();
    let mut scope = None;
    let mut file = None;
    let mut dry_run = false;
    let mut i = 0;

    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" | "-S" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <scope>`".to_string(),
                    ));
                };
                scope = Some(normalize_scope(v)?);
                i += 2;
            }
            "--file" | "-f" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing path: use `--file <path>`".to_string(),
                    ));
                };
                file = Some(PathBuf::from(v));
                i += 2;
            }
            "--dry-run" | "-n" => {
                dry_run = true;
                i += 1;
            }
            other if other.starts_with('-') => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown option `{other}` for `archive`"
                )));
            }
            other => {
                targets.push(TaskRef::parse(other)?);
                i += 1;
            }
        }
    }

    Ok(Command::Archive {
        targets,
        scope,
        file,
        dry_run,
    })
}

fn parse_prune_command(rest: &[String]) -> Result<Command> {
    let mut scope = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" | "-S" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <scope>`".to_string(),
                    ));
                };
                scope = Some(normalize_scope(v)?);
                i += 2;
            }
            other => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown argument `{other}` for `prune`"
                )));
            }
        }
    }
    Ok(Command::Prune { scope })
}

fn parse_home_command(rest: &[String]) -> Result<Command> {
    let mut init = false;
    for val in rest {
        match val.as_str() {
            "--init" => init = true,
            other => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown option `{other}` for `home`"
                )));
            }
        }
    }
    Ok(Command::Home { init })
}

fn parse_scan_command(rest: &[String]) -> Result<Command> {
    let mut dir = None;
    let mut scope = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" | "-S" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing scope: use `--scope <scope>`".to_string(),
                    ));
                };
                scope = Some(normalize_scope(v)?);
                i += 2;
            }
            other if !other.starts_with('-') => {
                if dir.is_some() {
                    return Err(AppError::InvalidArgs(
                        "usage: `to scan [dir] [--scope <scope>]`".to_string(),
                    ));
                }
                dir = Some(PathBuf::from(other));
                i += 1;
            }
            other => {
                return Err(AppError::InvalidArgs(format!(
                    "unknown option `{other}` for `scan`"
                )));
            }
        }
    }
    Ok(Command::Scan { dir, scope })
}

fn parse_single_ref_command(
    rest: &[String],
    name: &str,
    constructor: fn(TaskRef) -> Command,
) -> Result<Command> {
    let [raw] = rest else {
        return Err(AppError::InvalidArgs(format!("usage: `to {name} <ref>`")));
    };
    Ok(constructor(TaskRef::parse(raw)?))
}

fn parse_refs_command(
    rest: &[String],
    name: &str,
    constructor: fn(Vec<TaskRef>) -> Command,
) -> Result<Command> {
    if rest.is_empty() {
        return Err(AppError::InvalidArgs(format!(
            "usage: `to {name} <ref> [ref ...]`"
        )));
    }
    let refs = rest
        .iter()
        .map(|v| TaskRef::parse(v))
        .collect::<Result<Vec<_>>>()?;
    Ok(constructor(refs))
}

fn parse_do_command(rest: &[String]) -> Result<Command> {
    if rest.is_empty() {
        return Err(AppError::InvalidArgs(
            "usage: `to do <ref> [ref ...] [-b <branch>|--create-branch]`".to_string(),
        ));
    }

    let mut branch_name = None;
    let mut create_branch = false;
    let mut targets = Vec::new();
    let mut i = 0;

    while i < rest.len() {
        match rest[i].as_str() {
            "-b" | "--branch" => {
                let Some(v) = rest.get(i + 1) else {
                    return Err(AppError::InvalidArgs(
                        "missing branch name for `to do -b`: use `-b <branch-name>`".to_string(),
                    ));
                };
                if v.trim().is_empty() {
                    return Err(AppError::InvalidArgs(
                        "branch name for `to do -b` cannot be empty".to_string(),
                    ));
                }
                branch_name = Some(v.clone());
                i += 2;
            }
            "--create-branch" => {
                create_branch = true;
                i += 1;
            }
            other => {
                targets.push(TaskRef::parse(other)?);
                i += 1;
            }
        }
    }

    if targets.is_empty() {
        return Err(AppError::InvalidArgs(
            "usage: `to do <ref> [ref ...] [-b <branch>|--create-branch]`".to_string(),
        ));
    }

    Ok(Command::Do {
        targets,
        branch_name,
        create_branch,
    })
}

fn append_labels(labels: &mut Vec<String>, value: &str) -> Result<()> {
    for label in value.split(',') {
        let label = clean_label(label)?;
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    Ok(())
}

fn expect_no_extra_args(rest: &[String], command: Command) -> Result<Command> {
    if rest.is_empty() {
        Ok(command)
    } else {
        Err(AppError::InvalidArgs("too many arguments".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_global_options_anywhere() {
        let parsed = parse_args(args(&["open", "--scope", "ios", "-C", "docs/roadmap", "--json"])).unwrap();
        assert_eq!(parsed.global.dir, Some(PathBuf::from("docs/roadmap")));
        assert!(parsed.global.json);
        assert_eq!(
            parsed.command,
            Command::List(ListOptions {
                scopes: vec!["ios".to_string()],
                status: StatusFilter::Open,
                ..Default::default()
            })
        );
    }

    #[test]
    fn parses_scoped_and_global_refs() {
        assert_eq!(TaskRef::parse("3").unwrap(), TaskRef::Global(3));
        assert_eq!(
            TaskRef::parse("ios/v1:2").unwrap(),
            TaskRef::Scoped {
                scope: "ios/v1".to_string(),
                index: 2,
            }
        );
    }

    #[test]
    fn parses_inline_edit_command() {
        let parsed = parse_args(args(&[
            "edit",
            "sync:2",
            "更新协议说明",
            "--priority",
            "none",
            "--add-label",
            "v1.1",
            "--append-note",
            "补充测试向量",
        ]))
        .unwrap();

        match parsed.command {
            Command::Edit(EditCommand::Task { target, args }) => {
                assert_eq!(
                    target,
                    TaskRef::Scoped {
                        scope: "sync".to_string(),
                        index: 2,
                    }
                );
                assert_eq!(args.text.as_deref(), Some("更新协议说明"));
                assert_eq!(args.priority, Some(None));
                assert_eq!(args.add_labels, vec!["v1.1"]);
                assert_eq!(args.append_note, Some(NoteInput::Inline("补充测试向量".to_string())));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn parses_archive_and_home_commands() {
        let parsed = parse_args(args(&["archive", "ios:1", "--dry-run"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::Archive {
                targets: vec![TaskRef::Scoped {
                    scope: "ios".to_string(),
                    index: 1,
                }],
                scope: None,
                file: None,
                dry_run: true,
            }
        );

        let home = parse_args(args(&["home", "--init"])).unwrap();
        assert_eq!(home.command, Command::Home { init: true });
    }
}
