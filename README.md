# `to`

Minimal TaskPaper-style `todo.txt` CLI built for humans and AI agents.

## Format (`todo.txt`)

- Open task: `- <title> +<scope> #<tag> @now|@later @added(YYYY-MM-DD)`
- Done task: `x <title> +<scope> #<tag> @added(YYYY-MM-DD) @done(YYYY-MM-DD)`
- Hierarchy: 2-space indentation (`  - subtask`); child tasks inherit parent `+scope` and `#tag`s.
- Notes: indented 2 spaces more than their task, without `- ` or `x ` prefix.

## Commands

- `to ls` — filter and display tasks as a table (`--open`, `--done`, `--scope`, `--tag`, `--now`, `--since`, `--before`, `--sort`, `--notes`, `--json`, `-i <json|->`)
- `to show <id>` — show full details, notes, and subtasks
- `to add <title>` — add task or subtask (`--parent <id>`, `+scope`, `#tag`, `--now`, `-i <json|->`)
- `to edit <id>` — update title, scope, tags, priority, notes, or `--parent <id>` (`-i <json|->`)
- `to done <ids...>` — set `x ` prefix and `@done(YYYY-MM-DD)`
- `to undone <ids...>` — restore `- ` prefix and clear `@done`
- `to rm <ids...>` — remove task(s) and subtrees
- `to export` — export GitHub Flavored Markdown (`--format gfm|table`, `--group scope,platform,horizon`, `-o <file>`, `-i <json|->`)
