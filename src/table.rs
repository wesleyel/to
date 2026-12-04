use serde::Serialize;
use tabled::settings::{object::Columns, Modify, Style, Width};
use tabled::{Table, Tabled};

use crate::model::{Horizon, Task, TodoList};

#[derive(Tabled)]
struct TaskRow {
    #[tabled(rename = "ID")]
    id: usize,
    #[tabled(rename = "State")]
    state: &'static str,
    #[tabled(rename = "Scope")]
    scope: String,
    #[tabled(rename = "Tags")]
    tags: String,
    #[tabled(rename = "Added")]
    added: String,
    #[tabled(rename = "Done")]
    done_at: String,
    #[tabled(rename = "Title")]
    title: String,
}

#[derive(Serialize)]
pub struct TaskJson<'a> {
    pub id: usize,
    pub done: bool,
    pub indent: usize,
    pub title: &'a str,
    pub scope: Option<&'a str>,
    pub effective_scope: Option<&'a str>,
    pub tags: &'a [String],
    pub effective_tags: Vec<String>,
    pub horizon: &'static str,
    pub added: Option<&'a str>,
    pub done_at: Option<&'a str>,
    pub notes: &'a [String],
}

pub fn task_to_json<'a>(list: &'a TodoList, idx: usize) -> TaskJson<'a> {
    let t: &Task = &list.tasks[idx];
    TaskJson {
        id: idx + 1,
        done: t.done,
        indent: t.indent,
        title: &t.text,
        scope: t.scope.as_deref(),
        effective_scope: list.effective_scope(idx),
        tags: &t.tags,
        effective_tags: list.effective_tags(idx),
        horizon: t.horizon().as_str(),
        added: t.added.as_deref(),
        done_at: t.done_at.as_deref(),
        notes: &t.notes,
    }
}

pub fn render_table(list: &TodoList, indices: &[usize], show_notes: bool) -> String {
    if indices.is_empty() {
        return "No matching tasks.\n".to_string();
    }

    let rows: Vec<TaskRow> = indices
        .iter()
        .map(|&idx| {
            let t = &list.tasks[idx];
            let state = match t.horizon() {
                Horizon::Now => "now",
                Horizon::Later => "open",
                Horizon::Done => "done",
            };
            let scope = list.effective_scope(idx).unwrap_or("-").to_string();
            let eff_tags = list.effective_tags(idx);
            let tags = if eff_tags.is_empty() {
                "-".to_string()
            } else {
                eff_tags
                    .iter()
                    .map(|tag| format!("#{tag}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let prefix = if t.indent > 0 {
                format!("{}└─ ", "  ".repeat(t.indent - 1))
            } else {
                String::new()
            };
            let mut title = format!("{prefix}{}", t.text);
            if show_notes && !t.notes.is_empty() {
                for note_line in &t.notes {
                    if !note_line.is_empty() {
                        title.push('\n');
                        title.push_str(&"  ".repeat(t.indent));
                        title.push_str("  ");
                        title.push_str(note_line);
                    }
                }
            } else if !t.notes.is_empty() {
                title.push_str(" [note]");
            }

            TaskRow {
                id: idx + 1,
                state,
                scope,
                tags,
                added: t.added.clone().unwrap_or_else(|| "-".to_string()),
                done_at: t.done_at.clone().unwrap_or_else(|| "-".to_string()),
                title,
            }
        })
        .collect();

    let mut table = Table::new(rows);
    table
        .with(Style::rounded())
        .with(Modify::new(Columns::last()).with(Width::wrap(64).keep_words(true)));
    format!("{table}\n")
}
