use std::ffi::OsString;
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{Args, ColorChoice, CommandFactory, FromArgMatches, Parser, Subcommand};

use crate::error::{AppError, Result};
use crate::project::normalize_scope;
use crate::todo::{clean_label, Priority};

const AFTER_HELP: &str = "\
Task references (<ref>):
  Global number:  1, 5
  Scoped ref:     ios:1, sync:2, ios/v1:3, root:1

Notes quick reference:
  to add \"title\" --note \"details\"              # Add task with initial note (`-` for stdin)
  to edit <ref> --update-note \"new note\"       # Replace existing note (alias: --note, -m)
  to edit <ref> --append-note \"more details\"   # Append to existing note (alias: --add-note)
  to edit <ref> --clear-note                   # Remove task note
  to note <ref> \"new note\" [-a | -c | -f FILE] # Dedicated note command
  to done <ref> --append-note \"verified\"       # Complete task and update/append note

Root discovery:
  1. `-C <dir>` / `--dir <dir>` or `TO_DIR` env var -> uses <dir> directly as root.
  2. Nearest ancestor `.to` pointer file (e.g. `docs/roadmap`) or `TODO.md`.";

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

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NextOptions {
    pub scope: Option<String>,
    pub section: Option<String>,
    pub priority: Option<Priority>,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteInput {
    Inline(String),
    File(PathBuf),
    Stdin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteAction {
    Set(NoteInput),
    Append(NoteInput),
    Clear,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EditArgs {
    pub text: Option<String>,
    pub priority: Option<Option<Priority>>,
    pub replace_labels: Option<Vec<String>>,
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub note_action: Option<NoteAction>,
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
            && self.note_action.is_none()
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
    Help(String),
    Init {
        dir: Option<PathBuf>,
        scope: Option<String>,
    },
    Root,
    Scopes,
    List(ListOptions),
    Show(TaskRef),
    Tree(TaskRef),
    Next(NextOptions),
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
        note_action: Option<NoteAction>,
    },
    Uncheck {
        targets: Vec<TaskRef>,
        note_action: Option<NoteAction>,
    },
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

#[derive(Parser, Debug)]
#[command(
    name = "to",
    version = env!("CARGO_PKG_VERSION"),
    about = "Markdown project & roadmap task manager (for humans & AI agents)",
    after_help = AFTER_HELP,
    subcommand_precedence_over_arg = true
)]
struct Cli {
    #[command(flatten)]
    global: GlobalCliArgs,

    #[command(subcommand)]
    command: Option<CliSubcommand>,
}

#[derive(Args, Debug, Default, Clone)]
struct GlobalCliArgs {
    /// Use <DIR> directly as the `to` root (or set TO_DIR)
    #[arg(
        id = "root_dir",
        short = 'C',
        long = "dir",
        global = true,
        value_name = "DIR",
        help_heading = "Global Options"
    )]
    dir: Option<String>,

    /// Machine-readable JSON output for agents and scripts
    #[arg(long = "json", global = true, help_heading = "Global Options")]
    json: bool,

    /// Skip auto-updating Home.md / _Sidebar.md after writes
    #[arg(long = "no-sync", global = true, help_heading = "Global Options")]
    no_sync: bool,
}

#[derive(Subcommand, Debug)]
enum CliSubcommand {
    /// Initialize `TODO.md` (or a nested scope board) with zero side effects
    Init(InitCliArgs),

    /// Print the resolved `to` root directory and discovered board files
    Root,

    /// List all discovered scopes under the root with open/done counts
    #[command(alias = "boards")]
    Scopes,

    /// List tasks across root and nested directory scopes
    #[command(visible_alias = "list")]
    Ls(ListCliArgs),

    /// Shortcut for `to ls --open` (hide completed tasks)
    Open(ListCliArgs),

    /// Show full task details including multi-line notes and subtasks
    #[command(aliases = ["view", "get", "info"])]
    Show(SingleRefCliArgs),

    /// Show a task and its subtree (with notes)
    Tree(SingleRefCliArgs),

    /// Show the first unfinished task
    Next(NextCliArgs),

    /// Add a task or subtask
    #[command(
        aliases = ["new", "create"],
        after_help = "\
Examples:
  to add \"Implement streaming responses\" --priority high --label backend,api
  to add \"Write integration tests\" --parent ios:1 --note \"Cover offline mode\"
  cat spec.md | to add \"Ship v2 sync\" --scope sync --note -"
    )]
    Add(AddCliArgs),

    /// Edit task text, notes, or metadata from CLI (without flags opens $EDITOR)
    #[command(
        visible_aliases = ["set", "update"],
        after_help = "\
Examples:
  to edit ios:1 \"New task title\" --priority high
  to edit ios:1 --update-note \"Replaced multi-line note\"
  to edit ios:1 --append-note \"Verified on iPhone 16\"
  to edit ios:1 --clear-note
  cat notes.md | to edit ios:1 --update-note -"
    )]
    Edit(EditCliArgs),

    /// Set, update, append, or clear a task's note directly
    #[command(
        visible_alias = "update-note",
        aliases = ["notes", "set-note"],
        after_help = "\
Examples:
  to note ios:1 \"Replaced note text\"
  to note ios:1 --append \"Additional context\"
  to note ios:1 --file design.md
  to note ios:1 --clear
  cat notes.md | to note ios:1 -"
    )]
    Note(NoteCliArgs),

    /// Move a task (with its subtasks and notes) by position, section, or scope
    #[command(visible_alias = "move")]
    Mv(MoveCliArgs),

    /// Mark task(s) completed (optionally update note or archive immediately)
    #[command(aliases = ["check", "complete"])]
    Done(DoneCliArgs),

    /// Reopen completed task(s)
    #[command(visible_alias = "reopen", alias = "undone")]
    Uncheck(UncheckCliArgs),

    /// Remove task(s) along with their subtasks and notes
    #[command(visible_alias = "remove", alias = "delete")]
    Rm(MultiRefCliArgs),

    /// Move completed top-level subtrees (or specific completed refs) into Archive.md
    Archive(ArchiveCliArgs),

    /// Permanently delete completed tasks that have no open subtasks
    Prune(PruneCliArgs),

    /// Sync Home.md and _Sidebar.md between `to` markers
    #[command(alias = "sync-home")]
    Home(HomeCliArgs),

    /// Scan git-tracked files for `TODO:` comments and add them
    Scan(ScanCliArgs),

    /// Launch `opencode` agent for task(s)
    Do(DoCliArgs),
}

#[derive(Args, Debug)]
struct InitCliArgs {
    /// Target directory to initialize (defaults to current directory or `-C <dir>`)
    #[arg(value_name = "DIR")]
    target_dir: Option<PathBuf>,

    /// Nested scope path (e.g. `ios` or `ios/v1`)
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scope: Option<String>,
}

#[derive(Args, Debug, Default)]
struct ListCliArgs {
    /// Filter tasks containing query text (matches title and notes)
    #[arg(value_name = "QUERY")]
    query: Vec<String>,

    /// Filter by scope(s), comma-separated or repeatable
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scopes: Vec<String>,

    /// Filter by `## Section` name (substring, case-insensitive)
    #[arg(short = 's', long = "section", value_name = "SECTION")]
    section: Option<String>,

    /// Filter by priority (`high`, `medium`, `low`)
    #[arg(short = 'P', long = "priority", value_name = "PRIORITY")]
    priority: Option<String>,

    /// Filter by label(s), comma-separated or repeatable
    #[arg(
        short = 'l',
        long = "label",
        aliases = ["labels", "tag", "tags"],
        value_name = "LABEL"
    )]
    labels: Vec<String>,

    /// Show only open tasks (and open subtasks' parents)
    #[arg(
        short = 'o',
        long = "open",
        visible_alias = "hide-done",
        aliases = ["pending", "todo"],
        conflicts_with_all = ["done", "all"]
    )]
    open: bool,

    /// Show only completed tasks
    #[arg(
        long = "done",
        aliases = ["completed", "closed"],
        conflicts_with_all = ["open", "all"]
    )]
    done: bool,

    /// Show both open and completed tasks
    #[arg(short = 'a', long = "all", conflicts_with_all = ["open", "done"])]
    all: bool,

    /// Display task notes inline in list output
    #[arg(short = 'n', long = "notes", alias = "show-notes")]
    notes: bool,
}

#[derive(Args, Debug)]
struct SingleRefCliArgs {
    /// Task reference (`<number>` or `<scope>:<number>`, e.g. `1`, `ios:2`)
    #[arg(value_name = "REF")]
    target: String,
}

#[derive(Args, Debug)]
struct MultiRefCliArgs {
    /// One or more task references (`<number>` or `<scope>:<number>`)
    #[arg(value_name = "REF", required = true)]
    targets: Vec<String>,
}

#[derive(Args, Debug)]
struct NextCliArgs {
    /// Restrict to a specific scope
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scope: Option<String>,

    /// Restrict to a `## Section` (substring, case-insensitive)
    #[arg(short = 's', long = "section", value_name = "SECTION")]
    section: Option<String>,

    /// Restrict to a priority (`high`, `medium`, `low`)
    #[arg(short = 'P', long = "priority", value_name = "PRIORITY")]
    priority: Option<String>,

    /// Restrict to tasks matching label(s)
    #[arg(
        short = 'l',
        long = "label",
        aliases = ["labels", "tag", "tags"],
        value_name = "LABEL"
    )]
    labels: Vec<String>,
}

#[derive(Args, Debug)]
struct AddCliArgs {
    /// Task title (single line; put multi-line details in `--note`)
    #[arg(value_name = "TEXT", required = true)]
    text: Vec<String>,

    /// Target scope board (creates nested board if needed, e.g. `ios`, `ios/v1`)
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scope: Option<String>,

    /// Add as a subtask under `<REF>` (e.g. `1`, `ios:2`)
    #[arg(short = 'p', long = "parent", value_name = "REF")]
    parent: Option<String>,

    /// Target `## Section` heading (created if missing)
    #[arg(short = 's', long = "section", value_name = "SECTION")]
    section: Option<String>,

    /// Task priority (`high`, `medium`, `low`)
    #[arg(short = 'P', long = "priority", value_name = "PRIORITY")]
    priority: Option<String>,

    /// Label(s), comma-separated or repeatable (`#` prefix optional)
    #[arg(
        short = 'l',
        long = "label",
        aliases = ["labels", "tag", "tags"],
        value_name = "LABEL"
    )]
    labels: Vec<String>,

    /// Multi-line task note (`-` reads from stdin; repeat `-m` to join lines)
    #[arg(
        short = 'm',
        long = "note",
        visible_alias = "update-note",
        aliases = ["notes", "set-note", "append-note", "add-note", "desc", "description", "body"],
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with = "note_file"
    )]
    note: Vec<String>,

    /// Load multi-line task note from a file
    #[arg(
        long = "note-file",
        visible_alias = "update-note-file",
        aliases = ["notes-file", "body-file", "append-note-file"],
        value_name = "PATH",
        conflicts_with = "note"
    )]
    note_file: Option<PathBuf>,

    /// Create task already marked as completed (`[x]`)
    #[arg(long = "done")]
    done: bool,
}

#[derive(Args, Debug, Default, Clone)]
struct NoteMutationCliArgs {
    /// Replace/set task note (`-` reads from stdin; repeat `-m` to join lines)
    #[arg(
        short = 'm',
        long = "note",
        visible_alias = "update-note",
        aliases = ["notes", "set-note", "replace-note", "desc", "description", "body"],
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with_all = ["note_file", "append_note", "append_note_file", "clear_note"]
    )]
    note: Vec<String>,

    /// Replace/set task note from a file
    #[arg(
        long = "note-file",
        visible_alias = "update-note-file",
        aliases = ["notes-file", "set-note-file", "body-file"],
        value_name = "PATH",
        conflicts_with_all = ["note", "append_note", "append_note_file", "clear_note"]
    )]
    note_file: Option<PathBuf>,

    /// Append text to existing task note (`-` reads from stdin; repeatable)
    #[arg(
        long = "append-note",
        visible_alias = "add-note",
        aliases = ["append-notes"],
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with_all = ["note", "note_file", "append_note_file", "clear_note"]
    )]
    append_note: Vec<String>,

    /// Append contents of a file to existing task note
    #[arg(
        long = "append-note-file",
        aliases = ["add-note-file"],
        value_name = "PATH",
        conflicts_with_all = ["note", "note_file", "append_note", "clear_note"]
    )]
    append_note_file: Option<PathBuf>,

    /// Remove all notes from the task
    #[arg(
        long = "clear-note",
        aliases = ["rm-note", "remove-note", "delete-note", "clear-notes", "no-note"],
        conflicts_with_all = ["note", "note_file", "append_note", "append_note_file"]
    )]
    clear_note: bool,
}

impl NoteMutationCliArgs {
    fn into_action(self) -> Result<Option<NoteAction>> {
        if self.clear_note {
            return Ok(Some(NoteAction::Clear));
        }
        if let Some(path) = self.note_file {
            return Ok(Some(NoteAction::Set(NoteInput::File(path))));
        }
        if !self.note.is_empty() {
            return Ok(Some(NoteAction::Set(inline_vec_to_note_input(
                self.note, "--note",
            )?)));
        }
        if let Some(path) = self.append_note_file {
            return Ok(Some(NoteAction::Append(NoteInput::File(path))));
        }
        if !self.append_note.is_empty() {
            return Ok(Some(NoteAction::Append(inline_vec_to_note_input(
                self.append_note,
                "--append-note",
            )?)));
        }
        Ok(None)
    }
}

#[derive(Args, Debug)]
struct EditCliArgs {
    /// Task reference (e.g. `1`, `ios:2`). Omit to open board file in $EDITOR.
    #[arg(value_name = "REF")]
    target: Option<String>,

    /// New task title (alternative to `--text`)
    #[arg(value_name = "NEW_TITLE", conflicts_with = "text")]
    positional_text: Vec<String>,

    /// Open `<SCOPE>` board file in $EDITOR (when `<REF>` is omitted)
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scope: Option<String>,

    /// Set new task title explicitly
    #[arg(
        short = 't',
        long = "text",
        alias = "title",
        value_name = "TEXT",
        allow_hyphen_values = true
    )]
    text: Option<String>,

    /// Set priority (`high`, `medium`, `low`, or `none`/`clear`/`-` to remove)
    #[arg(short = 'P', long = "priority", value_name = "PRIORITY")]
    priority: Option<String>,

    /// Replace all labels (`l1,l2`, or `none`/`clear`/`-` to remove all)
    #[arg(
        short = 'l',
        long = "label",
        aliases = ["labels", "set-label", "set-labels"],
        value_name = "LABELS"
    )]
    labels: Vec<String>,

    /// Add label(s) without removing existing ones
    #[arg(
        long = "add-label",
        aliases = ["add-labels", "add-tag"],
        value_name = "LABEL"
    )]
    add_labels: Vec<String>,

    /// Remove specific label(s)
    #[arg(
        long = "rm-label",
        visible_alias = "remove-label",
        aliases = ["rm-labels", "remove-labels", "rm-tag"],
        value_name = "LABEL"
    )]
    rm_labels: Vec<String>,

    #[command(flatten)]
    note_mutation: NoteMutationCliArgs,

    /// Move task to `## Section` within its board
    #[arg(short = 's', long = "section", value_name = "SECTION")]
    section: Option<String>,

    /// Mark task as completed
    #[arg(long = "done", conflicts_with = "undone")]
    done: bool,

    /// Mark task as open / not completed
    #[arg(
        long = "undone",
        visible_alias = "open",
        alias = "reopen",
        conflicts_with = "done"
    )]
    undone: bool,
}

#[derive(Args, Debug)]
struct NoteCliArgs {
    /// Task reference (e.g. `1`, `ios:2`)
    #[arg(value_name = "REF")]
    target: String,

    /// Note text (`-` reads from stdin). Omit when using `--file` or `--clear`.
    #[arg(
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with_all = ["note", "file", "append_note", "append_note_file", "clear"]
    )]
    positional_text: Vec<String>,

    /// Append to existing note instead of replacing it
    #[arg(
        short = 'a',
        long = "append",
        conflicts_with_all = ["note", "append_note", "append_note_file", "clear"]
    )]
    append: bool,

    /// Replace/set task note (`-` reads from stdin; repeatable)
    #[arg(
        short = 'm',
        long = "note",
        visible_alias = "update-note",
        aliases = ["notes", "set-note", "replace-note", "desc", "description", "body"],
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with_all = ["file", "append_note", "append_note_file", "clear"]
    )]
    note: Vec<String>,

    /// Read note text from a file (replaces note unless `--append` is also set)
    #[arg(
        short = 'f',
        long = "file",
        visible_alias = "note-file",
        aliases = ["update-note-file", "notes-file", "body-file"],
        value_name = "PATH",
        conflicts_with_all = ["note", "append_note", "append_note_file", "clear"]
    )]
    file: Option<PathBuf>,

    /// Append text to existing task note (`-` reads from stdin; repeatable)
    #[arg(
        long = "append-note",
        visible_alias = "add-note",
        aliases = ["append-notes"],
        value_name = "TEXT",
        allow_hyphen_values = true,
        conflicts_with_all = ["note", "file", "append_note_file", "clear"]
    )]
    append_note: Vec<String>,

    /// Append contents of a file to existing task note
    #[arg(
        long = "append-note-file",
        aliases = ["add-note-file"],
        value_name = "PATH",
        conflicts_with_all = ["note", "file", "append_note", "clear"]
    )]
    append_note_file: Option<PathBuf>,

    /// Clear all notes on the task
    #[arg(
        short = 'c',
        long = "clear",
        visible_alias = "clear-note",
        aliases = ["rm-note", "remove-note", "delete-note", "clear-notes", "no-note"],
        conflicts_with_all = ["note", "file", "append_note", "append_note_file"]
    )]
    clear: bool,
}

#[derive(Args, Debug)]
struct MoveCliArgs {
    /// Task reference to move (e.g. `1`, `ios:2`)
    #[arg(value_name = "REF")]
    from: String,

    /// 1-based position within the same board
    #[arg(value_name = "POSITION", conflicts_with_all = ["scope", "section"])]
    position: Option<usize>,

    /// Destination scope board (e.g. `ios`, `ios/v1`, `root`)
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scope: Option<String>,

    /// Destination `## Section` heading
    #[arg(short = 's', long = "section", value_name = "SECTION")]
    section: Option<String>,
}

#[derive(Args, Debug)]
struct DoneCliArgs {
    /// Task reference(s) to mark completed
    #[arg(value_name = "REF", required = true)]
    targets: Vec<String>,

    /// Immediately archive completed subtrees into Archive.md
    #[arg(short = 'a', long = "archive")]
    archive: bool,

    #[command(flatten)]
    note_mutation: NoteMutationCliArgs,
}

#[derive(Args, Debug)]
struct UncheckCliArgs {
    /// Task reference(s) to reopen
    #[arg(value_name = "REF", required = true)]
    targets: Vec<String>,

    #[command(flatten)]
    note_mutation: NoteMutationCliArgs,
}

#[derive(Args, Debug)]
struct ArchiveCliArgs {
    /// Specific completed task reference(s) to archive (omit to auto-archive completed top-level trees)
    #[arg(value_name = "REF")]
    targets: Vec<String>,

    /// Restrict auto-archiving to a specific scope
    #[arg(short = 'S', long = "scope", value_name = "SCOPE", conflicts_with = "targets")]
    scope: Option<String>,

    /// Custom archive Markdown file path (defaults to `<root>/Archive.md`)
    #[arg(short = 'f', long = "file", value_name = "PATH")]
    file: Option<PathBuf>,

    /// Preview tasks that would be archived without modifying files
    #[arg(short = 'n', long = "dry-run")]
    dry_run: bool,
}

#[derive(Args, Debug)]
struct PruneCliArgs {
    /// Restrict pruning to a specific scope
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scope: Option<String>,
}

#[derive(Args, Debug)]
struct HomeCliArgs {
    /// Create Home.md or append `<!-- to:home:start/end -->` markers if missing
    #[arg(short = 'i', long = "init")]
    init: bool,
}

#[derive(Args, Debug)]
struct ScanCliArgs {
    /// Directory to scan (defaults to resolved `to` root)
    #[arg(value_name = "DIR")]
    scan_dir: Option<PathBuf>,

    /// Scope board to add discovered `TODO:` items into
    #[arg(short = 'S', long = "scope", value_name = "SCOPE")]
    scope: Option<String>,
}

#[derive(Args, Debug)]
struct DoCliArgs {
    /// Task reference(s) to hand off to `opencode`
    #[arg(value_name = "REF", required = true)]
    targets: Vec<String>,

    /// Switch to or create git branch `<BRANCH>` before launching
    #[arg(
        short = 'b',
        long = "branch",
        value_name = "BRANCH",
        conflicts_with = "create_branch"
    )]
    branch: Option<String>,

    /// Auto-create/switch to `feature/<task-slug>` git branch before launching
    #[arg(long = "create-branch", conflicts_with = "branch")]
    create_branch: bool,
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

    let argv = std::iter::once("to".to_string()).chain(raw_args);
    let matches = match Cli::command()
        .color(ColorChoice::Never)
        .try_get_matches_from(argv)
    {
        Ok(m) => m,
        Err(err) => match err.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                return Ok(ParsedCli {
                    global: GlobalOptions::default(),
                    command: Command::Help(err.to_string()),
                });
            }
            _ => return Err(format_clap_error(err)),
        },
    };

    let cli = Cli::from_arg_matches(&matches).map_err(format_clap_error)?;
    let global = convert_global(cli.global)?;
    let command = match cli.command {
        None => Command::List(ListOptions::default()),
        Some(sub) => convert_subcommand(sub)?,
    };

    Ok(ParsedCli { global, command })
}

fn format_clap_error(err: clap::Error) -> AppError {
    let rendered = err.to_string();
    let trimmed = rendered.trim_end();
    let cleaned = trimmed.strip_prefix("error: ").unwrap_or(trimmed);
    AppError::InvalidArgs(cleaned.to_string())
}

fn convert_global(raw: GlobalCliArgs) -> Result<GlobalOptions> {
    let dir = match raw.dir {
        Some(val) => {
            if val.trim().is_empty() {
                return Err(AppError::InvalidArgs(
                    "directory for `--dir` cannot be empty".to_string(),
                ));
            }
            Some(PathBuf::from(val))
        }
        None => None,
    };

    Ok(GlobalOptions {
        dir,
        json: raw.json,
        no_sync: raw.no_sync,
    })
}

fn convert_subcommand(sub: CliSubcommand) -> Result<Command> {
    match sub {
        CliSubcommand::Init(args) => {
            let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
            Ok(Command::Init {
                dir: args.target_dir,
                scope,
            })
        }
        CliSubcommand::Root => Ok(Command::Root),
        CliSubcommand::Scopes => Ok(Command::Scopes),
        CliSubcommand::Ls(args) => convert_list_command(args, StatusFilter::All),
        CliSubcommand::Open(args) => convert_list_command(args, StatusFilter::Open),
        CliSubcommand::Show(args) => Ok(Command::Show(TaskRef::parse(&args.target)?)),
        CliSubcommand::Tree(args) => Ok(Command::Tree(TaskRef::parse(&args.target)?)),
        CliSubcommand::Next(args) => {
            let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
            let priority = args.priority.as_deref().map(Priority::parse).transpose()?;
            let mut labels = Vec::new();
            for raw in &args.labels {
                append_labels(&mut labels, raw)?;
            }
            Ok(Command::Next(NextOptions {
                scope,
                section: args.section,
                priority,
                labels,
            }))
        }
        CliSubcommand::Add(args) => convert_add_command(args),
        CliSubcommand::Edit(args) => convert_edit_command(args),
        CliSubcommand::Note(args) => convert_note_command(args),
        CliSubcommand::Mv(args) => convert_move_command(args),
        CliSubcommand::Done(args) => {
            let targets = parse_task_refs(&args.targets)?;
            let note_action = args.note_mutation.into_action()?;
            Ok(Command::Done {
                targets,
                archive: args.archive,
                note_action,
            })
        }
        CliSubcommand::Uncheck(args) => {
            let targets = parse_task_refs(&args.targets)?;
            let note_action = args.note_mutation.into_action()?;
            Ok(Command::Uncheck {
                targets,
                note_action,
            })
        }
        CliSubcommand::Rm(args) => Ok(Command::Remove(parse_task_refs(&args.targets)?)),
        CliSubcommand::Archive(args) => {
            let targets = parse_task_refs(&args.targets)?;
            let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
            Ok(Command::Archive {
                targets,
                scope,
                file: args.file,
                dry_run: args.dry_run,
            })
        }
        CliSubcommand::Prune(args) => {
            let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
            Ok(Command::Prune { scope })
        }
        CliSubcommand::Home(args) => Ok(Command::Home { init: args.init }),
        CliSubcommand::Scan(args) => {
            let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
            Ok(Command::Scan {
                dir: args.scan_dir,
                scope,
            })
        }
        CliSubcommand::Do(args) => {
            if let Some(ref b) = args.branch {
                if b.trim().is_empty() {
                    return Err(AppError::InvalidArgs(
                        "branch name for `to do -b` cannot be empty".to_string(),
                    ));
                }
            }
            let targets = parse_task_refs(&args.targets)?;
            Ok(Command::Do {
                targets,
                branch_name: args.branch,
                create_branch: args.create_branch,
            })
        }
    }
}

fn convert_list_command(args: ListCliArgs, default_status: StatusFilter) -> Result<Command> {
    let mut scopes = Vec::new();
    for raw_scope in &args.scopes {
        for part in raw_scope.split(',') {
            let s = normalize_scope(part)?;
            if !scopes.contains(&s) {
                scopes.push(s);
            }
        }
    }

    let priority = args.priority.as_deref().map(Priority::parse).transpose()?;

    let mut labels = Vec::new();
    for raw_label in &args.labels {
        append_labels(&mut labels, raw_label)?;
    }

    let status = if args.open {
        StatusFilter::Open
    } else if args.done {
        StatusFilter::Done
    } else if args.all {
        StatusFilter::All
    } else {
        default_status
    };

    let joined_query = args.query.join(" ");
    let trimmed_query = joined_query.trim();
    let query = if trimmed_query.is_empty() {
        None
    } else {
        Some(trimmed_query.to_string())
    };

    Ok(Command::List(ListOptions {
        query,
        scopes,
        section: args.section,
        priority,
        labels,
        status,
        show_notes: args.notes,
    }))
}

fn convert_add_command(args: AddCliArgs) -> Result<Command> {
    let text = args.text.join(" ");
    if text.trim().is_empty() {
        return Err(AppError::EmptyTask);
    }

    let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
    let parent = args.parent.as_deref().map(TaskRef::parse).transpose()?;
    let priority = args.priority.as_deref().map(Priority::parse).transpose()?;

    let mut labels = Vec::new();
    for raw_label in &args.labels {
        append_labels(&mut labels, raw_label)?;
    }

    let note = if let Some(path) = args.note_file {
        Some(NoteInput::File(path))
    } else if !args.note.is_empty() {
        Some(inline_vec_to_note_input(args.note, "--note")?)
    } else {
        None
    };

    Ok(Command::Add {
        text,
        scope,
        parent,
        section: args.section,
        priority,
        labels,
        note,
        done: args.done,
    })
}

fn convert_edit_command(args: EditCliArgs) -> Result<Command> {
    let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
    let mut edit_args = EditArgs::default();

    if !args.positional_text.is_empty() {
        edit_args.text = Some(args.positional_text.join(" "));
    } else if let Some(text) = args.text {
        edit_args.text = Some(text);
    }

    if let Some(raw_prio) = args.priority {
        edit_args.priority = Some(Priority::parse_optional(&raw_prio)?);
    }

    for raw_label in &args.labels {
        if matches!(
            raw_label.trim().to_ascii_lowercase().as_str(),
            "none" | "clear" | "-"
        ) {
            edit_args.replace_labels = Some(Vec::new());
        } else {
            let mut list = edit_args.replace_labels.take().unwrap_or_default();
            append_labels(&mut list, raw_label)?;
            edit_args.replace_labels = Some(list);
        }
    }

    for raw_add in &args.add_labels {
        append_labels(&mut edit_args.add_labels, raw_add)?;
    }

    for raw_rm in &args.rm_labels {
        append_labels(&mut edit_args.remove_labels, raw_rm)?;
    }

    edit_args.note_action = args.note_mutation.into_action()?;
    edit_args.section = args.section;

    if args.done {
        edit_args.done = Some(true);
    } else if args.undone {
        edit_args.done = Some(false);
    }

    let Some(raw_target) = args.target else {
        if !edit_args.is_empty() {
            return Err(AppError::InvalidArgs(
                "missing task reference `<ref>`: use `to edit <ref> [options]` (run `to edit --help`)"
                    .to_string(),
            ));
        }
        return Ok(Command::Edit(EditCommand::OpenFile { scope }));
    };

    let target = TaskRef::parse(&raw_target)?;

    if let Some(explicit_scope) = scope {
        let matches_scoped_ref = match &target {
            TaskRef::Scoped { scope: t_scope, .. } => t_scope.eq_ignore_ascii_case(&explicit_scope),
            TaskRef::Global(_) => false,
        };
        if !matches_scoped_ref {
            return Err(AppError::InvalidArgs(format!(
                "`--scope {explicit_scope}` cannot be combined with `{raw_target}` in `to edit`: use `{explicit_scope}:<number>` to edit a task in that scope, or `to mv {raw_target} --scope {explicit_scope}` to move it"
            )));
        }
    }

    Ok(Command::Edit(EditCommand::Task {
        target,
        args: edit_args,
    }))
}

fn convert_note_command(args: NoteCliArgs) -> Result<Command> {
    let target = TaskRef::parse(&args.target)?;

    let note_action = if args.clear {
        NoteAction::Clear
    } else if let Some(path) = args.file {
        let input = NoteInput::File(path);
        if args.append {
            NoteAction::Append(input)
        } else {
            NoteAction::Set(input)
        }
    } else if let Some(path) = args.append_note_file {
        NoteAction::Append(NoteInput::File(path))
    } else if !args.note.is_empty() {
        NoteAction::Set(inline_vec_to_note_input(args.note, "--note")?)
    } else if !args.append_note.is_empty() {
        NoteAction::Append(inline_vec_to_note_input(args.append_note, "--append-note")?)
    } else if !args.positional_text.is_empty() {
        for token in &args.positional_text {
            if is_flag_like_token(token) {
                return Err(AppError::InvalidArgs(format!(
                    "unexpected option `{token}` for `to note` (run `to note --help` for usage)"
                )));
            }
        }
        let input = if args.positional_text.len() == 1 && args.positional_text[0] == "-" {
            NoteInput::Stdin
        } else {
            NoteInput::Inline(args.positional_text.join(" "))
        };
        if args.append {
            NoteAction::Append(input)
        } else {
            NoteAction::Set(input)
        }
    } else {
        return Err(AppError::InvalidArgs(
            "missing note update: pass `<text>`, `--update-note <text>`, `--file <path>`, or `--clear` (to view notes, run `to show <ref>`)"
                .to_string(),
        ));
    };

    Ok(Command::Edit(EditCommand::Task {
        target,
        args: EditArgs {
            note_action: Some(note_action),
            ..Default::default()
        },
    }))
}

fn convert_move_command(args: MoveCliArgs) -> Result<Command> {
    let from = TaskRef::parse(&args.from)?;

    if let Some(pos) = args.position {
        if pos == 0 {
            return Err(AppError::InvalidArgs(
                "target position must be >= 1".to_string(),
            ));
        }
        return Ok(Command::Move {
            from,
            target: MoveTarget::Position(pos),
        });
    }

    let scope = args.scope.as_deref().map(normalize_scope).transpose()?;
    if scope.is_none() && args.section.is_none() {
        return Err(AppError::InvalidArgs(
            "usage: `to mv <ref> <position>` or `to mv <ref> [--scope <scope>] [--section <sec>]`"
                .to_string(),
        ));
    }

    Ok(Command::Move {
        from,
        target: MoveTarget::Location {
            scope,
            section: args.section,
        },
    })
}

fn is_flag_like_token(token: &str) -> bool {
    if token.contains(char::is_whitespace) {
        return false;
    }
    if let Some(rest) = token.strip_prefix("--") {
        rest.chars()
            .next()
            .map(|c| c.is_ascii_alphabetic())
            .unwrap_or(false)
    } else if let Some(rest) = token.strip_prefix('-') {
        rest.chars()
            .next()
            .map(|c| c.is_ascii_alphabetic())
            .unwrap_or(false)
    } else {
        false
    }
}

fn inline_vec_to_note_input(values: Vec<String>, flag_name: &str) -> Result<NoteInput> {
    if values.len() == 1 && values[0] == "-" {
        return Ok(NoteInput::Stdin);
    }
    if values.len() > 1 && values.iter().any(|v| v == "-") {
        return Err(AppError::InvalidArgs(format!(
            "cannot mix `{flag_name} -` (stdin) with multiple `{flag_name}` flags"
        )));
    }
    Ok(NoteInput::Inline(values.join("\n")))
}

fn parse_task_refs(raw_refs: &[String]) -> Result<Vec<TaskRef>> {
    raw_refs.iter().map(|r| TaskRef::parse(r)).collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(OsString::from).collect()
    }

    #[test]
    fn cli_schema_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn subcommand_help_never_becomes_task_title_or_query() {
        for sub in [
            &["--help"][..],
            &["-h"][..],
            &["help"][..],
            &["--version"][..],
            &["-V"][..],
            &["add", "--help"][..],
            &["add", "-h"][..],
            &["help", "add"][..],
            &["edit", "--help"][..],
            &["note", "--help"][..],
            &["ls", "--help"][..],
            &["open", "--help"][..],
            &["done", "--help"][..],
            &["mv", "--help"][..],
        ] {
            let parsed = parse_args(args(sub)).unwrap_or_else(|e| panic!("{sub:?} failed: {e}"));
            assert!(
                matches!(parsed.command, Command::Help(_)),
                "expected Command::Help for {sub:?}, got {:?}",
                parsed.command
            );
        }
    }

    #[test]
    fn add_rejects_unknown_flags_instead_of_appending_to_title() {
        let err = parse_args(args(&["add", "Ship CLI", "--unknown-flag"])).unwrap_err();
        assert!(err.to_string().contains("--unknown-flag"));

        let note_err = parse_args(args(&["note", "1", "--unknown-flag"])).unwrap_err();
        assert!(note_err.to_string().contains("--unknown-flag"));
    }

    #[test]
    fn parses_global_options_anywhere() {
        let parsed = parse_args(args(&[
            "open",
            "--scope",
            "ios",
            "-C",
            "docs/roadmap",
            "--json",
        ]))
        .unwrap();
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
    fn parses_inline_edit_and_update_note_variants() {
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
                assert_eq!(
                    args.note_action,
                    Some(NoteAction::Append(NoteInput::Inline(
                        "补充测试向量".to_string()
                    )))
                );
            }
            other => panic!("unexpected: {other:?}"),
        }

        // `--update-note` with leading Markdown hyphen bullets & repeatable lines
        let updated = parse_args(args(&[
            "edit",
            "ios:1",
            "--update-note",
            "- step one",
            "--update-note",
            "- step two",
        ]))
        .unwrap();

        match updated.command {
            Command::Edit(EditCommand::Task { args, .. }) => {
                assert_eq!(
                    args.note_action,
                    Some(NoteAction::Set(NoteInput::Inline(
                        "- step one\n- step two".to_string()
                    )))
                );
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Conflicting `--update-note` + `--append-note` is rejected
        assert!(parse_args(args(&[
            "edit",
            "1",
            "--update-note",
            "a",
            "--append-note",
            "b"
        ]))
        .is_err());
    }

    #[test]
    fn parses_dedicated_note_and_update_note_subcommands() {
        let p1 = parse_args(args(&["note", "ios:1", "-a", "verified on device"])).unwrap();
        assert_eq!(
            p1.command,
            Command::Edit(EditCommand::Task {
                target: TaskRef::Scoped {
                    scope: "ios".to_string(),
                    index: 1
                },
                args: EditArgs {
                    note_action: Some(NoteAction::Append(NoteInput::Inline(
                        "verified on device".to_string()
                    ))),
                    ..Default::default()
                }
            })
        );

        let p2 = parse_args(args(&["update-note", "2", "fresh note"])).unwrap();
        assert_eq!(
            p2.command,
            Command::Edit(EditCommand::Task {
                target: TaskRef::Global(2),
                args: EditArgs {
                    note_action: Some(NoteAction::Set(NoteInput::Inline("fresh note".to_string()))),
                    ..Default::default()
                }
            })
        );
    }

    #[test]
    fn parses_done_with_update_note_and_archive() {
        let parsed = parse_args(args(&[
            "done",
            "ios:1",
            "--update-note",
            "All checks green",
            "--archive",
        ]))
        .unwrap();

        assert_eq!(
            parsed.command,
            Command::Done {
                targets: vec![TaskRef::Scoped {
                    scope: "ios".to_string(),
                    index: 1
                }],
                archive: true,
                note_action: Some(NoteAction::Set(NoteInput::Inline(
                    "All checks green".to_string()
                ))),
            }
        );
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
