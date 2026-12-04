use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "to",
    version = env!("CARGO_PKG_VERSION"),
    about = "Minimal TaskPaper-style todo.txt CLI built for humans and AI agents",
    subcommand_precedence_over_arg = true
)]
pub struct Cli {
    /// Path to `todo.txt` (overrides auto-discovery)
    #[arg(short = 'f', long = "file", global = true, value_name = "PATH")]
    pub file: Option<PathBuf>,

    /// Directory containing `todo.txt` (or set TO_DIR)
    #[arg(short = 'C', long = "dir", global = true, value_name = "DIR")]
    pub dir: Option<PathBuf>,

    /// Output machine-readable JSON
    #[arg(long = "json", global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<SubCmd>,
}

#[derive(Subcommand, Debug)]
pub enum SubCmd {
    /// Filter and list tasks in a table (or JSON)
    #[command(visible_alias = "list")]
    Ls(LsArgs),

    /// Show full details, notes, and subtasks of a task
    #[command(aliases = ["view", "get"])]
    Show {
        /// 1-based task ID
        id: usize,
    },

    /// Add task(s) or subtasks (supports JSON via --input)
    #[command(aliases = ["new", "create"])]
    Add(AddArgs),

    /// Edit a task's title, scope, tags, priority, notes, or parent
    #[command(visible_aliases = ["set", "update"])]
    Edit(EditArgs),

    /// Mark task(s) completed (`x ` prefix + @done(date))
    #[command(aliases = ["check", "complete"])]
    Done(DoneArgs),

    /// Reopen completed task(s) (`- ` prefix, clears @done)
    #[command(visible_alias = "reopen")]
    Undone(UndoneArgs),

    /// Remove task(s) and their subtasks
    #[command(visible_alias = "delete")]
    Rm {
        /// 1-based task ID(s)
        #[arg(required = true)]
        ids: Vec<usize>,
    },

    /// Export tasks to GitHub Flavored Markdown (GFM checklist or table)
    Export(ExportArgs),
}

#[derive(Args, Debug, Default)]
pub struct LsArgs {
    /// Search query in title and notes
    pub query: Vec<String>,

    /// Filter by scope(s), comma-separated or repeatable
    #[arg(short = 's', long = "scope", value_name = "SCOPE")]
    pub scopes: Vec<String>,

    /// Filter by tag(s), comma-separated or repeatable (use `all` for untagged platform tasks)
    #[arg(short = 't', long = "tag", aliases = ["label"], value_name = "TAG")]
    pub tags: Vec<String>,

    /// Show only open tasks (and parents of open subtasks)
    #[arg(long = "open", conflicts_with_all = ["done", "all"])]
    pub open: bool,

    /// Show only completed tasks
    #[arg(long = "done", conflicts_with_all = ["open", "all"])]
    pub done: bool,

    /// Show all tasks (default)
    #[arg(long = "all", conflicts_with_all = ["open", "done"])]
    pub all: bool,

    /// Filter by priority (`now` or `later`)
    #[arg(short = 'p', long = "priority", value_name = "PRIORITY", conflicts_with_all = ["now", "later"])]
    pub priority: Option<String>,

    /// Shortcut for `--priority now`
    #[arg(long = "now", conflicts_with_all = ["priority", "later"])]
    pub now: bool,

    /// Shortcut for `--priority later`
    #[arg(long = "later", conflicts_with_all = ["priority", "now"])]
    pub later: bool,

    /// Keep tasks on or after YYYY-MM-DD
    #[arg(long = "since", value_name = "YYYY-MM-DD")]
    pub since: Option<String>,

    /// Keep tasks on or before YYYY-MM-DD
    #[arg(long = "before", value_name = "YYYY-MM-DD")]
    pub before: Option<String>,

    /// Sort order (`id`, `added`, `added_desc`, `done`, `done_desc`)
    #[arg(long = "sort", value_name = "SORT")]
    pub sort: Option<String>,

    /// Show notes inline in table output
    #[arg(short = 'n', long = "notes")]
    pub notes: bool,

    /// Read JSON query object from file or `-` for stdin
    #[arg(short = 'i', long = "input", value_name = "JSON_FILE|-")]
    pub input: Option<PathBuf>,
}

#[derive(Args, Debug, Default)]
pub struct AddArgs {
    /// Task title (may include trailing +scope #tag @now @added(date))
    pub title: Vec<String>,

    /// Module/domain scope (no restriction; child tasks inherit parent scope)
    #[arg(short = 's', long = "scope", value_name = "SCOPE")]
    pub scope: Option<String>,

    /// Tag(s), comma-separated or repeatable
    #[arg(short = 't', long = "tag", aliases = ["label"], value_name = "TAG")]
    pub tags: Vec<String>,

    /// Add as subtask under parent ID
    #[arg(short = 'p', long = "parent", value_name = "ID")]
    pub parent: Option<usize>,

    /// Mark as `@now` (short-term active)
    #[arg(long = "now", conflicts_with = "later")]
    pub now: bool,

    /// Mark as `@later` (long-term)
    #[arg(long = "later", conflicts_with = "now")]
    pub later: bool,

    /// Note line(s) (repeatable)
    #[arg(
        short = 'm',
        long = "note",
        allow_hyphen_values = true,
        value_name = "TEXT"
    )]
    pub note: Vec<String>,

    /// Override `@added(YYYY-MM-DD)` (defaults to today)
    #[arg(long = "added", value_name = "YYYY-MM-DD")]
    pub added: Option<String>,

    /// Create already marked done (`x ` + `@done(today)`)
    #[arg(long = "done")]
    pub done: bool,

    /// Read JSON task object (or array of tasks with `subtasks`) from file or `-` for stdin
    #[arg(short = 'i', long = "input", value_name = "JSON_FILE|-")]
    pub input: Option<PathBuf>,
}

#[derive(Args, Debug, Default)]
pub struct EditArgs {
    /// 1-based task ID
    pub id: usize,

    /// New task title (positional)
    pub positional_title: Vec<String>,

    /// New task title (explicit)
    #[arg(
        long = "title",
        allow_hyphen_values = true,
        conflicts_with = "positional_title"
    )]
    pub title: Option<String>,

    /// Set scope (`none` or `clear` to remove)
    #[arg(short = 's', long = "scope", value_name = "SCOPE")]
    pub scope: Option<String>,

    /// Replace all tags (`none` or `clear` to remove all)
    #[arg(short = 't', long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,

    /// Add tag(s) without removing existing ones
    #[arg(long = "add-tag", value_name = "TAG")]
    pub add_tags: Vec<String>,

    /// Remove tag(s)
    #[arg(long = "rm-tag", value_name = "TAG")]
    pub rm_tags: Vec<String>,

    /// Set `@now`
    #[arg(long = "now", conflicts_with_all = ["later", "clear_priority"])]
    pub now: bool,

    /// Set `@later`
    #[arg(long = "later", conflicts_with_all = ["now", "clear_priority"])]
    pub later: bool,

    /// Remove explicit priority tag
    #[arg(long = "clear-priority", conflicts_with_all = ["now", "later"])]
    pub clear_priority: bool,

    /// Replace note (repeatable)
    #[arg(short = 'm', long = "note", allow_hyphen_values = true, conflicts_with_all = ["append_note", "clear_note"])]
    pub note: Vec<String>,

    /// Append to note (repeatable)
    #[arg(long = "append-note", allow_hyphen_values = true, conflicts_with_all = ["note", "clear_note"])]
    pub append_note: Vec<String>,

    /// Clear note
    #[arg(long = "clear-note", conflicts_with_all = ["note", "append_note"])]
    pub clear_note: bool,

    /// Reparent task under ID (`0` moves to top-level)
    #[arg(short = 'p', long = "parent", value_name = "ID")]
    pub parent: Option<usize>,

    /// Read JSON patch object from file or `-` for stdin
    #[arg(short = 'i', long = "input", value_name = "JSON_FILE|-")]
    pub input: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct DoneArgs {
    /// 1-based task ID(s)
    #[arg(required = true)]
    pub ids: Vec<usize>,

    /// Completion date (YYYY-MM-DD, defaults to today)
    #[arg(long = "date", value_name = "YYYY-MM-DD")]
    pub date: Option<String>,

    /// Replace note
    #[arg(
        short = 'm',
        long = "note",
        allow_hyphen_values = true,
        conflicts_with = "append_note"
    )]
    pub note: Vec<String>,

    /// Append to note
    #[arg(
        long = "append-note",
        allow_hyphen_values = true,
        conflicts_with = "note"
    )]
    pub append_note: Vec<String>,
}

#[derive(Args, Debug)]
pub struct UndoneArgs {
    /// 1-based task ID(s)
    #[arg(required = true)]
    pub ids: Vec<usize>,

    /// Replace note
    #[arg(
        short = 'm',
        long = "note",
        allow_hyphen_values = true,
        conflicts_with = "append_note"
    )]
    pub note: Vec<String>,

    /// Append to note
    #[arg(
        long = "append-note",
        allow_hyphen_values = true,
        conflicts_with = "note"
    )]
    pub append_note: Vec<String>,
}

#[derive(Args, Debug, Default)]
pub struct ExportArgs {
    /// Output Markdown file path (defaults to stdout)
    #[arg(short = 'o', long = "output", value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Output format: `gfm` (grouped checklist) or `table` (GFM pipe table)
    #[arg(long = "format", value_name = "FORMAT")]
    pub format: Option<String>,

    /// Grouping dimensions (`scope,platform,horizon`, `tag`, `status`)
    #[arg(long = "group", value_name = "DIMS")]
    pub group: Option<String>,

    /// Known platform tags (tasks without any fall into `all`)
    #[arg(long = "platforms", value_name = "LIST")]
    pub platforms: Option<String>,

    /// Sort order within groups (`newest`, `oldest`, `id`)
    #[arg(long = "sort", value_name = "SORT")]
    pub sort: Option<String>,

    /// WIP soft limit shown in summary
    #[arg(long = "wip-limit", value_name = "N")]
    pub wip_limit: Option<usize>,

    /// Omit completed tasks
    #[arg(long = "open-only")]
    pub open_only: bool,

    /// Omit top summary / `@now` overview
    #[arg(long = "no-summary")]
    pub no_summary: bool,

    /// Document `# Title`
    #[arg(long = "title", value_name = "TEXT")]
    pub title: Option<String>,

    /// Read JSON export config from file or `-` for stdin
    #[arg(short = 'i', long = "input", value_name = "JSON_FILE|-")]
    pub input: Option<PathBuf>,
}
