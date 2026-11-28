# `to`

Release 0.2.1.

`to` is a fast Rust CLI for Markdown project and roadmap task boards (`TODO.md`), built for both humans and AI coding agents. It supports nested directory scopes, Markdown sections, subtasks, multi-line notes (including fenced code blocks), date-grouped archiving (`Archive.md`), automatic GitHub Wiki sync (`Home.md` / `_Sidebar.md`), and machine-readable `--json` output.

## Install

From source:

```bash
cargo install --path .
```

Or from crates.io:

```bash
cargo install tto
```

This installs the `to` binary:

```bash
to init
```

## Root Discovery & Nested Scopes

`to` resolves the board root in the following order:

1. **Explicit directory**: `-C <dir>` / `--dir <dir>` or the `TO_DIR` environment variable targets `<dir>` directly without walking upward.
2. **Pointer file (`.to`)**: Searching upward from the current directory, if a `.to` file is found, its target path (e.g. `docs/roadmap`, resolved relative to the `.to` file) is used directly as the root.
3. **Nearest `TODO.md`**: Searching upward for `TODO.md` (or nested board files in the current directory).

### Multi-Board Layout

Within a root directory, `to` automatically discovers `TODO.md` (scope `root`) and nested scope boards using unique filenames (`TODO-<slug>.md`, `*-todo.md`, or `*.todo.md`) that are safe for flat wikis like GitHub Wiki:

```text
docs/roadmap/
├── Home.md              # Auto-synced overview (between markers)
├── _Sidebar.md          # Optional auto-synced sidebar (between markers)
├── Archive.md           # Archived completed tasks grouped by YYYY-MM-DD
├── TODO.md              # scope: root
├── ios/
│   ├── TODO-ios.md      # scope: ios
│   └── v1/
│       └── TODO-ios-v1.md  # scope: ios/v1
└── sync/
    └── TODO-sync.md     # scope: sync
```

Hidden directories (`.git`, etc.), underscore-prefixed directories (`_private`), `archive`, `target`, and `node_modules` are skipped during discovery.

### Task References (`<ref>`)

Tasks can be addressed by either:

- **Global 1-based number**: `1`, `5`
- **Scoped reference**: `ios:1`, `sync:2`, `ios/v1:3`, `root:1`

## Usage

### Global Options (accepted anywhere)

```bash
-C, --dir <dir>    Use <dir> directly as the `to` root (or set TO_DIR)
--json             Machine-readable JSON output for agents and scripts
--no-sync          Skip auto-updating Home.md / _Sidebar.md after writes
```

### Commands

```bash
# Inspect & navigate (pass `--help` to any subcommand for detailed options)
to                                            # List all tasks across scopes
to ls [query] [--scope <scope>] [--section <sec>] [--priority <high|medium|low>] \
              [--label <label>] [--open|--hide-done|--done|--all] [--notes]
to open [query] [filters...]                  # Shortcut for `to ls --open`
to show <ref>                                 # Full task details, notes, and subtasks
to tree <ref>                                 # Task subtree with notes
to next [--scope <scope>] [--section <sec>] [--priority <p>] [--label <l>]
to scopes                                     # List all discovered scopes with counts
to root                                       # Print resolved root and board files

# Create, edit & organize
to init [dir] [--scope <nested/path>]         # Initialize TODO.md (zero side effects)
to add "title" [--scope <scope>] [--parent <ref>] [--section <sec>] \
               [--priority <high|medium|low>] [--label <label>] \
               [--note|--update-note <text> | --note-file <path>] [--done]
to edit [<ref>] ["new title"] [--text <t>] [--priority <high|medium|low|none>] \
        [--label <l1,l2>] [--add-label <l>] [--rm-label <l>] \
        [--note|--update-note <text> | --note-file <path>] \
        [--append-note <text> | --append-note-file <path>] [--clear-note] \
        [--section <sec>] [--done | --undone]
to note <ref> [text] [-a|--append] [-f|--file <path>] [-c|--clear]
to edit [--scope <scope>]                     # Open board file in $EDITOR
to mv <ref> <position>                        # Reorder within board
to mv <ref> [--scope <scope>] [--section <sec>]  # Move across sections or scopes

# Complete, archive & clean up
to done <ref> [ref ...] [--archive] [--update-note <text> | --append-note <text>]
to uncheck <ref> [ref ...]                    # Reopen task(s) (alias: reopen)
to rm <ref> [ref ...]                         # Remove task(s) with subtasks and notes
to archive [ref ...] [--scope <scope>] [--file <path>] [--dry-run]
to prune [--scope <scope>]                    # Permanently delete completed tasks without open subtasks

# Wiki sync, scanning & agent runner
to home [--init]                              # Sync Home.md and _Sidebar.md
to scan [dir] [--scope <scope>]               # Import `TODO:` comments from git-tracked files
to do <ref> [ref ...] [-b <branch> | --create-branch]
```

## Markdown Format (`TODO.md`)

Boards are standard GitHub-Flavored Markdown files with lossless round-tripping of preambles, `##` sections, subtasks, and multi-line notes:

```markdown
# Project TODO

## Now

- [ ] Implement streaming responses @high #backend #api
  Keep SSE chunk boundaries clean and handle client disconnects.
  ```bash
  cargo test -- streaming
  ```
  - [ ] Write unit tests
- [ ] Add sqlite persistence @medium #storage

## Backlog

- [x] Setup CLI parser
```

- **Sections**: Top-level `## Section Name` headings group tasks; `--section` supports exact, case-insensitive, or unique substring matching.
- **Subtasks**: Indented checkboxes using 2 spaces per nesting level (`- [ ]` / `- [x]`).
- **Metadata**: Trailing `@high`, `@medium`, `@low` and `#label` tags. Numeric references like `#123` (GitHub issues/PRs) are preserved as plain task text.
- **Notes**: Indented lines beneath a task attach as multi-line notes, preserving blank lines and fenced code blocks. Use `--note -` to read multi-line notes from `stdin`, or `--note-file <path>` to load from a file.

## Archiving (`Archive.md`)

`to archive` (or `to done <ref> --archive`) moves completed top-level subtrees (or specified completed refs) out of active boards into `Archive.md`, grouped under `## YYYY-MM-DD` headings with the newest date on top:

- Completed subtasks belonging to an open parent are left untouched during automatic archiving.
- Tasks archived from nested scopes are tagged with `[<scope>]` for context.
- Use `--dry-run` to preview what would be archived, or `--file <path>` for a custom archive path.

## GitHub Wiki Sync (`Home.md` & `_Sidebar.md`)

When `Home.md` contains the markers below, every write command automatically refreshes the overview (unless `--no-sync` is passed):

```markdown
# Project Roadmap

<!-- to:home:start -->
<!-- to:home:end -->
```

- Run `to home --init` to create `Home.md` or append markers if missing.
- Completed task subtrees are folded into `<details>` blocks, and metadata tags are rendered in backticks (e.g. `` `high` ``) so `@high` never pings GitHub users.
- In multi-board setups, sibling Markdown design docs in nested scope folders are automatically linked.
- If `_Sidebar.md` contains `<!-- to:sidebar:start -->` and `<!-- to:sidebar:end -->`, it is synced automatically as well.

## Agent-Friendly Workflow

`to` is designed for non-interactive AI agent workflows:

- **Zero side effects on `init`**: `to init` only creates the target `TODO.md` board and never modifies `CLAUDE.md`, `AGENTS.md`, or other files.
- **Structured output**: Pass `--json` to any command for clean JSON output including refs, scopes, sections, priorities, labels, and notes.
- **Non-interactive editing**: `to edit <ref>` updates title, priority, labels, notes, section, and status directly via flags without opening `$EDITOR`.
- **Direct targeting**: Use `-C <dir>` or `TO_DIR=<dir>` to operate on a separate docs/wiki directory cleanly from any working directory.

## Example Session

```text
$ to init docs/roadmap
$ echo "docs/roadmap" > .to
$ to home --init

$ to add "CloudKit multi-device sync" --scope ios --priority high --label sync,manual \
    --note "Test on two devices in Development environment."
Added task ios:1: CloudKit multi-device sync @high #sync #manual

$ to add "Write integration tests" --parent ios:1
Added task ios:2: Write integration tests

$ to edit ios:1 --append-note "Verify account switch behavior."
Updated task ios:1: CloudKit multi-device sync @high #sync #manual

$ to open --scope ios
$ to show ios:1
$ to ls --scope ios --json

$ to done ios:1 ios:2 --archive
$ to scan
```

## Notes

- `to scan` only inspects git-tracked files and skips board/wiki files (`TODO.md`, `TODO-*.md`, `Home.md`, `Archive.md`, `_Sidebar.md`, `_Footer.md`).
- `to do <ref> [ref ...] [-b <branch> | --create-branch]` launches `opencode --prompt ...` from the board root, optionally switching to or creating a git branch first (`feature/<task-slug>` for a single task, or `feature/tasks-<ids>` for multiple).
- `to done`, `to uncheck`, `to rm`, and `to archive` all accept multiple `<ref>` arguments.
