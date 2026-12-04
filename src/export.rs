use std::collections::BTreeMap;

use serde::Deserialize;

use crate::model::{Horizon, Task, TodoList};
use crate::query::cmp_opt_date;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    #[default]
    Gfm,
    Table,
}

impl ExportFormat {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gfm" | "md" | "markdown" => Ok(Self::Gfm),
            "table" | "gfm-table" => Ok(Self::Table),
            other => Err(format!(
                "invalid export format `{other}`: expected `gfm` or `table`"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupDim {
    Scope,
    Platform,
    Tag,
    Horizon,
    Status,
}

impl GroupDim {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "scope" | "module" => Ok(Self::Scope),
            "platform" | "plat" => Ok(Self::Platform),
            "tag" | "tags" => Ok(Self::Tag),
            "horizon" | "priority" => Ok(Self::Horizon),
            "status" | "state" => Ok(Self::Status),
            other => Err(format!(
                "invalid group dimension `{other}`: expected scope, platform, tag, horizon, or status"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportSort {
    #[default]
    Newest,
    Oldest,
    Id,
}

impl ExportSort {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "newest" | "desc" => Ok(Self::Newest),
            "oldest" | "asc" => Ok(Self::Oldest),
            "id" => Ok(Self::Id),
            other => Err(format!(
                "invalid sort `{other}`: expected newest, oldest, or id"
            )),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ExportConfig {
    pub output: Option<String>,
    pub format: ExportFormat,
    pub group_by: Vec<GroupDim>,
    pub platforms: Vec<String>,
    /// Ordered map of `scope_key -> display title` (insertion order preserved by serde_json).
    pub scopes: serde_json::Map<String, serde_json::Value>,
    pub sort: ExportSort,
    pub wip_limit: usize,
    pub include_done: bool,
    pub summary: bool,
    pub title: String,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            output: None,
            format: ExportFormat::Gfm,
            group_by: vec![GroupDim::Scope, GroupDim::Platform, GroupDim::Horizon],
            platforms: vec![
                "mac".to_string(),
                "ios".to_string(),
                "web".to_string(),
                "linux".to_string(),
            ],
            scopes: serde_json::Map::new(),
            sort: ExportSort::Newest,
            wip_limit: 5,
            include_done: true,
            summary: true,
            title: "TODO".to_string(),
        }
    }
}

struct SubtreeItem<'a> {
    orig_idx: usize,
    scope: String,
    platform: String,
    horizon: Horizon,
    tags_label: String,
    tasks: &'a [Task],
}

impl<'a> SubtreeItem<'a> {
    fn dim_key(&self, dim: GroupDim) -> String {
        match dim {
            GroupDim::Scope => self.scope.clone(),
            GroupDim::Platform => self.platform.clone(),
            GroupDim::Tag => self.tags_label.clone(),
            GroupDim::Horizon => match self.horizon {
                Horizon::Now => "当前在做（短期计划）".to_string(),
                Horizon::Later => "长期计划".to_string(),
                Horizon::Done => "已完成".to_string(),
            },
            GroupDim::Status => match self.horizon {
                Horizon::Done => "已完成".to_string(),
                Horizon::Now | Horizon::Later => "未完成".to_string(),
            },
        }
    }
}

pub fn export_markdown(list: &TodoList, cfg: &ExportConfig) -> String {
    match cfg.format {
        ExportFormat::Gfm => render_gfm_grouped(list, cfg),
        ExportFormat::Table => render_gfm_table(list, cfg),
    }
}

fn render_gfm_table(list: &TodoList, cfg: &ExportConfig) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", cfg.title));
    out.push_str("| ID | 状态 | Scope | Tags | Added | Done | 任务 |\n");
    out.push_str("| --- | --- | --- | --- | --- | --- | --- |\n");

    let mut rows: Vec<(usize, &Task)> = list
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| cfg.include_done || !t.done)
        .collect();

    if cfg.sort != ExportSort::Id {
        let desc = cfg.sort == ExportSort::Newest;
        rows.sort_by(|&(ia, a), &(ib, b)| {
            cmp_opt_date(
                a.done_at.as_deref().or(a.added.as_deref()),
                b.done_at.as_deref().or(b.added.as_deref()),
                desc,
            )
            .then_with(|| ia.cmp(&ib))
        });
    }

    for (idx, t) in rows {
        let state = match t.horizon() {
            Horizon::Now => "now",
            Horizon::Later => "later",
            Horizon::Done => "done",
        };
        let scope = list.effective_scope(idx).unwrap_or("-");
        let eff_tags = list.effective_tags(idx);
        let tags = if eff_tags.is_empty() {
            "-".to_string()
        } else {
            eff_tags
                .iter()
                .map(|x| format!("`#{x}`"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let added = t.added.as_deref().unwrap_or("-");
        let done = t.done_at.as_deref().unwrap_or("-");
        let indent = "&nbsp;&nbsp;".repeat(t.indent);
        let title = t.text.replace('|', "\\|");
        out.push_str(&format!(
            "| {} | {state} | {scope} | {tags} | {added} | {done} | {indent}{title} |\n",
            idx + 1
        ));
    }

    out
}

fn render_gfm_grouped(list: &TodoList, cfg: &ExportConfig) -> String {
    let mut items: Vec<SubtreeItem<'_>> = Vec::new();
    let mut idx = 0usize;
    while idx < list.tasks.len() {
        let end = list.subtree_end(idx);
        let horizon = list.subtree_horizon(idx);
        if !cfg.include_done && horizon == Horizon::Done {
            idx = end;
            continue;
        }
        let scope = list.effective_scope(idx).unwrap_or("inbox").to_string();
        let plats = list.effective_platforms(idx, &cfg.platforms);
        let platform = plats.join(", ");
        let tags = list.effective_tags(idx);
        let tags_label = if tags.is_empty() {
            "untagged".to_string()
        } else {
            tags.iter()
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" ")
        };

        items.push(SubtreeItem {
            orig_idx: idx,
            scope,
            platform,
            horizon,
            tags_label,
            tasks: &list.tasks[idx..end],
        });
        idx = end;
    }

    let mut now_count = 0usize;
    let mut later_count = 0usize;
    let mut done_count = 0usize;
    let mut now_highlights: Vec<(String, String, &Task)> = Vec::new();

    for (i, t) in list.tasks.iter().enumerate() {
        if t.done {
            done_count += 1;
        } else {
            match t.horizon() {
                Horizon::Now => {
                    now_count += 1;
                    let scope = list.effective_scope(i).unwrap_or("inbox").to_string();
                    let plats = list.effective_platforms(i, &cfg.platforms).join(", ");
                    now_highlights.push((scope, plats, t));
                }
                Horizon::Later => later_count += 1,
                Horizon::Done => done_count += 1,
            }
        }
    }

    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", cfg.title));
    out.push_str("<!-- Generated by `to export`. Do not edit manually. -->\n");
    if cfg.include_done {
        out.push_str(&format!(
            "> 由 `to export` 自动生成 · 当前在做 {now_count} 项 · 长期计划 {later_count} 项 · 已完成 {done_count} 项\n"
        ));
    } else {
        out.push_str(&format!(
            "> 由 `to export` 自动生成 · 当前在做 {now_count} 项 · 长期计划 {later_count} 项\n"
        ));
    }

    if cfg.summary && !now_highlights.is_empty() {
        now_highlights
            .sort_by(|a, b| cmp_opt_date(a.2.added.as_deref(), b.2.added.as_deref(), true));
        out.push('\n');
        if cfg.wip_limit > 0 && now_count > cfg.wip_limit {
            out.push_str(&format!(
                "## 当前在做 · 速览（WIP: {now_count}/{}，建议控制并发）\n\n",
                cfg.wip_limit
            ));
        } else {
            out.push_str(&format!("## 当前在做 · 速览（{now_count}）\n\n"));
        }
        for (scope, plats, t) in &now_highlights {
            let mut badges = format!("`+{scope}`");
            if plats != "all" {
                for p in plats.split(", ") {
                    badges.push_str(&format!(" `#{p}`"));
                }
            }
            for tag in &t.tags {
                if !cfg.platforms.iter().any(|p| p.eq_ignore_ascii_case(tag)) {
                    badges.push_str(&format!(" `#{tag}`"));
                }
            }
            let date_suffix = t
                .added
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            out.push_str(&format!("- [ ] {} {badges}{date_suffix}\n", t.text));
        }
    }

    let refs: Vec<&SubtreeItem<'_>> = items.iter().collect();
    if cfg.group_by.is_empty() {
        out.push('\n');
        let mut sorted = refs;
        sort_subtrees(&mut sorted, cfg.sort);
        for item in sorted {
            render_subtree(&mut out, item, cfg);
        }
    } else {
        render_group_level(&mut out, &refs, &cfg.group_by, 2, cfg);
    }

    out
}

fn render_group_level(
    out: &mut String,
    items: &[&SubtreeItem<'_>],
    dims: &[GroupDim],
    heading_level: usize,
    cfg: &ExportConfig,
) {
    if items.is_empty() {
        return;
    }
    if dims.is_empty() {
        let mut sorted = items.to_vec();
        sort_subtrees(&mut sorted, cfg.sort);
        out.push('\n');
        for item in sorted {
            render_subtree(out, item, cfg);
        }
        return;
    }

    let dim = dims[0];
    let rest = &dims[1..];
    let ordered_keys = order_keys(items, dim, cfg);

    for key in ordered_keys {
        let group_items: Vec<&SubtreeItem<'_>> = items
            .iter()
            .copied()
            .filter(|item| item.dim_key(dim) == key)
            .collect();
        if group_items.is_empty() {
            continue;
        }

        if heading_level == 2 {
            out.push_str("\n---\n");
        }
        let hashes = "#".repeat(heading_level.min(6));
        let heading = format_group_heading(dim, &key, cfg);
        out.push_str(&format!("\n{hashes} {heading}\n"));
        render_group_level(out, &group_items, rest, heading_level + 1, cfg);
    }
}

fn format_group_heading(dim: GroupDim, key: &str, cfg: &ExportConfig) -> String {
    if dim == GroupDim::Scope {
        if let Some((k, v)) = cfg.scopes.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            if let Some(title) = v.as_str().filter(|s| !s.is_empty()) {
                return format!("{k} · {title}");
            }
        }
    }
    key.to_string()
}

fn order_keys(items: &[&SubtreeItem<'_>], dim: GroupDim, cfg: &ExportConfig) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for item in items {
        let k = item.dim_key(dim);
        if !keys.contains(&k) {
            keys.push(k);
        }
    }

    let mut ranked: BTreeMap<(usize, usize), String> = BTreeMap::new();
    for (idx, key) in keys.into_iter().enumerate() {
        let rank = match dim {
            GroupDim::Scope => cfg
                .scopes
                .keys()
                .position(|k| k.eq_ignore_ascii_case(&key))
                .map(|p| (0, p))
                .unwrap_or((1, idx)),
            GroupDim::Platform => {
                if key.eq_ignore_ascii_case("all") {
                    (0, 0)
                } else if let Some(pos) = cfg
                    .platforms
                    .iter()
                    .position(|p| p.eq_ignore_ascii_case(&key))
                {
                    (0, pos + 1)
                } else {
                    (1, idx)
                }
            }
            GroupDim::Horizon => {
                let p = match key.as_str() {
                    "当前在做（短期计划）" => 0,
                    "长期计划" => 1,
                    _ => 2,
                };
                (0, p)
            }
            GroupDim::Status => {
                let p = if key == "未完成" { 0 } else { 1 };
                (0, p)
            }
            GroupDim::Tag => (0, idx),
        };
        ranked.insert(rank, key);
    }
    ranked.into_values().collect()
}

fn sort_subtrees(items: &mut Vec<&SubtreeItem<'_>>, sort: ExportSort) {
    match sort {
        ExportSort::Id => items.sort_by_key(|item| item.orig_idx),
        ExportSort::Newest => items.sort_by(|a, b| {
            let ra = &a.tasks[0];
            let rb = &b.tasks[0];
            let da = if a.horizon == Horizon::Done {
                ra.done_at.as_deref().or(ra.added.as_deref())
            } else {
                ra.added.as_deref()
            };
            let db = if b.horizon == Horizon::Done {
                rb.done_at.as_deref().or(rb.added.as_deref())
            } else {
                rb.added.as_deref()
            };
            cmp_opt_date(da, db, true).then_with(|| a.orig_idx.cmp(&b.orig_idx))
        }),
        ExportSort::Oldest => items.sort_by(|a, b| {
            let ra = &a.tasks[0];
            let rb = &b.tasks[0];
            let da = if a.horizon == Horizon::Done {
                ra.done_at.as_deref().or(ra.added.as_deref())
            } else {
                ra.added.as_deref()
            };
            let db = if b.horizon == Horizon::Done {
                rb.done_at.as_deref().or(rb.added.as_deref())
            } else {
                rb.added.as_deref()
            };
            cmp_opt_date(da, db, false).then_with(|| a.orig_idx.cmp(&b.orig_idx))
        }),
    }
}

fn render_subtree(out: &mut String, item: &SubtreeItem<'_>, cfg: &ExportConfig) {
    let base_indent = item.tasks.first().map(|t| t.indent).unwrap_or(0);
    let grouped_scope = cfg.group_by.contains(&GroupDim::Scope);
    let grouped_platform = cfg.group_by.contains(&GroupDim::Platform);
    let grouped_horizon = cfg.group_by.contains(&GroupDim::Horizon);

    let has_mixed_horizons = item
        .tasks
        .iter()
        .any(|t| !t.done && t.horizon() == Horizon::Now)
        && item
            .tasks
            .iter()
            .any(|t| !t.done && t.horizon() == Horizon::Later);

    for (offset, task) in item.tasks.iter().enumerate() {
        let rel = task.indent.saturating_sub(base_indent);
        for _ in 0..rel {
            out.push_str("  ");
        }
        out.push_str(if task.done { "- [x] " } else { "- [ ] " });
        out.push_str(&task.text);

        if !grouped_scope {
            if let Some(ref s) = task.scope {
                out.push_str(&format!(" `+{s}`"));
            }
        }

        for tag in &task.tags {
            let is_plat = cfg.platforms.iter().any(|p| p.eq_ignore_ascii_case(tag));
            if !is_plat || !grouped_platform || offset > 0 {
                if offset > 0 && is_plat {
                    let child_plats: Vec<String> = task
                        .tags
                        .iter()
                        .filter(|t| cfg.platforms.iter().any(|p| p.eq_ignore_ascii_case(t)))
                        .map(|t| t.to_ascii_lowercase())
                        .collect();
                    if child_plats.join(", ") == item.platform {
                        continue;
                    }
                }
                out.push_str(&format!(" #{tag}"));
            }
        }

        if (!grouped_horizon || (offset > 0 && has_mixed_horizons))
            && !task.done
            && task.horizon() == Horizon::Now
        {
            out.push_str(" `@now`");
        }

        if let Some(d) = format_date(task) {
            out.push_str(&format!(" ({d})"));
        }
        out.push('\n');

        let pad = "  ".repeat(rel + 1);
        for line in &task.notes {
            if line.is_empty() {
                out.push('\n');
            } else {
                out.push_str(&pad);
                out.push_str(line);
                out.push('\n');
            }
        }
    }
}

fn format_date(task: &Task) -> Option<String> {
    match (task.done, task.added.as_deref(), task.done_at.as_deref()) {
        (true, Some(a), Some(d)) if a != d => Some(format!("{a} → {d}")),
        (true, _, Some(d)) => Some(d.to_string()),
        (_, Some(a), _) => Some(a.to_string()),
        _ => None,
    }
}
