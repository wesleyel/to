use std::cmp::Ordering;

use serde::Deserialize;

use crate::model::{Horizon, Priority, TodoList};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatusFilter {
    #[default]
    All,
    Open,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    Id,
    Added,
    AddedDesc,
    Done,
    DoneDesc,
}

impl SortBy {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "id" => Ok(Self::Id),
            "added" | "added_asc" | "oldest" => Ok(Self::Added),
            "added_desc" | "newest" => Ok(Self::AddedDesc),
            "done" | "done_asc" => Ok(Self::Done),
            "done_desc" => Ok(Self::DoneDesc),
            other => Err(format!(
                "invalid sort `{other}`: expected id, added, added_desc, done, or done_desc"
            )),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct QuerySpec {
    pub query: Option<String>,
    pub scopes: Vec<String>,
    pub tags: Vec<String>,
    pub platforms: Vec<String>,
    pub priority: Option<Priority>,
    pub status: StatusFilter,
    pub since: Option<String>,
    pub before: Option<String>,
    pub sort: SortBy,
    pub show_notes: bool,
}

impl Default for QuerySpec {
    fn default() -> Self {
        Self {
            query: None,
            scopes: Vec::new(),
            tags: Vec::new(),
            platforms: vec![
                "mac".to_string(),
                "ios".to_string(),
                "web".to_string(),
                "linux".to_string(),
            ],
            priority: None,
            status: StatusFilter::All,
            since: None,
            before: None,
            sort: SortBy::Id,
            show_notes: false,
        }
    }
}

pub fn filter_indices(list: &TodoList, q: &QuerySpec) -> Vec<usize> {
    let query_lower = q.query.as_ref().map(|s| s.to_lowercase());
    let mut indices = Vec::new();

    for (i, task) in list.tasks.iter().enumerate() {
        let status_ok = match q.status {
            StatusFilter::All => true,
            StatusFilter::Open => {
                if q.sort == SortBy::Id {
                    !task.done || list.has_open_descendant(i)
                } else {
                    !task.done
                }
            }
            StatusFilter::Done => task.done,
        };
        if !status_ok {
            continue;
        }

        if !q.scopes.is_empty() {
            let eff_scope = list.effective_scope(i);
            let ok = q.scopes.iter().any(|wanted| {
                eff_scope
                    .map(|s| s.eq_ignore_ascii_case(wanted))
                    .unwrap_or_else(|| wanted.eq_ignore_ascii_case("none"))
            });
            if !ok {
                continue;
            }
        }

        if !q.tags.is_empty() {
            let eff_tags = list.effective_tags(i);
            let eff_plats = list.effective_platforms(i, &q.platforms);
            let ok = q.tags.iter().all(|wanted| {
                if wanted.eq_ignore_ascii_case("all") {
                    eff_plats.iter().any(|p| p.eq_ignore_ascii_case("all"))
                } else {
                    eff_tags.iter().any(|t| t.eq_ignore_ascii_case(wanted))
                }
            });
            if !ok {
                continue;
            }
        }

        if let Some(prio) = q.priority {
            let ok = match prio {
                Priority::Now => !task.done && task.horizon() == Horizon::Now,
                Priority::Later => !task.done && task.horizon() == Horizon::Later,
            };
            if !ok {
                continue;
            }
        }

        if let Some(ref needle) = query_lower {
            let hit = task.text.to_lowercase().contains(needle)
                || task.notes.iter().any(|n| n.to_lowercase().contains(needle));
            if !hit {
                continue;
            }
        }

        let date_ref = if task.done {
            task.done_at.as_deref().or(task.added.as_deref())
        } else {
            task.added.as_deref()
        };
        if let Some(ref since) = q.since {
            if date_ref.map(|d| d < since.as_str()).unwrap_or(true) {
                continue;
            }
        }
        if let Some(ref before) = q.before {
            if date_ref.map(|d| d > before.as_str()).unwrap_or(true) {
                continue;
            }
        }

        indices.push(i);
    }

    match q.sort {
        SortBy::Id => {}
        SortBy::Added => indices.sort_by(|&a, &b| {
            cmp_opt_date(
                list.tasks[a].added.as_deref(),
                list.tasks[b].added.as_deref(),
                false,
            )
            .then_with(|| a.cmp(&b))
        }),
        SortBy::AddedDesc => indices.sort_by(|&a, &b| {
            cmp_opt_date(
                list.tasks[a].added.as_deref(),
                list.tasks[b].added.as_deref(),
                true,
            )
            .then_with(|| a.cmp(&b))
        }),
        SortBy::Done => indices.sort_by(|&a, &b| {
            cmp_opt_date(
                list.tasks[a].done_at.as_deref(),
                list.tasks[b].done_at.as_deref(),
                false,
            )
            .then_with(|| a.cmp(&b))
        }),
        SortBy::DoneDesc => indices.sort_by(|&a, &b| {
            cmp_opt_date(
                list.tasks[a].done_at.as_deref(),
                list.tasks[b].done_at.as_deref(),
                true,
            )
            .then_with(|| a.cmp(&b))
        }),
    }

    indices
}

pub fn cmp_opt_date(left: Option<&str>, right: Option<&str>, desc: bool) -> Ordering {
    match (left, right) {
        (Some(l), Some(r)) => {
            if desc {
                r.cmp(l)
            } else {
                l.cmp(r)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}
