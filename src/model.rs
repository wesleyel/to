use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

pub const TODO_FILE_NAME: &str = "todo.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Now,
    Later,
}

impl Priority {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "now" | "n" | "short" => Ok(Self::Now),
            "later" | "l" | "long" => Ok(Self::Later),
            other => Err(AppError::InvalidArgs(format!(
                "invalid priority `{other}`: expected `now` or `later`"
            ))),
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Now => "@now",
            Self::Later => "@later",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Horizon {
    Now,
    Later,
    Done,
}

impl Horizon {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Later => "later",
            Self::Done => "done",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub done: bool,
    pub text: String,
    pub indent: usize,
    pub scope: Option<String>,
    pub tags: Vec<String>,
    pub priority: Option<Priority>,
    pub added: Option<String>,
    pub done_at: Option<String>,
    pub notes: Vec<String>,
}

impl Task {
    pub fn horizon(&self) -> Horizon {
        if self.done {
            Horizon::Done
        } else if self.priority == Some(Priority::Now) {
            Horizon::Now
        } else {
            Horizon::Later
        }
    }

    pub fn render_line_content(&self) -> String {
        let mut out = self.text.clone();
        if let Some(ref scope) = self.scope {
            out.push_str(" +");
            out.push_str(scope);
        }
        for tag in &self.tags {
            out.push_str(" #");
            out.push_str(tag);
        }
        if let Some(prio) = self.priority {
            out.push(' ');
            out.push_str(prio.tag());
        }
        if let Some(ref d) = self.added {
            out.push_str(" @added(");
            out.push_str(d);
            out.push(')');
        }
        if let Some(ref d) = self.done_at {
            out.push_str(" @done(");
            out.push_str(d);
            out.push(')');
        }
        out
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TodoList {
    pub tasks: Vec<Task>,
}

#[derive(Debug, Default, Clone)]
pub struct TaskPatch {
    pub text: Option<String>,
    pub scope: Option<Option<String>>,
    pub replace_tags: Option<Vec<String>>,
    pub add_tags: Vec<String>,
    pub rm_tags: Vec<String>,
    pub priority: Option<Option<Priority>>,
    pub added: Option<Option<String>>,
    pub done_at: Option<Option<String>>,
    pub done: Option<bool>,
    pub note: NotePatch,
}

#[derive(Debug, Default, Clone)]
pub enum NotePatch {
    #[default]
    Keep,
    Set(Vec<String>),
    Append(Vec<String>),
    Clear,
}

impl TodoList {
    pub fn load(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)?;
        Self::parse(&content)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let rendered = self.render();
        atomic_write(path, &rendered)
    }

    pub fn parse(content: &str) -> Result<Self> {
        let mut tasks: Vec<Task> = Vec::new();
        let mut pending_blanks = 0usize;
        let mut in_fence: Option<char> = None;

        for (line_idx, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim_end();

            if let Some(fence_ch) = in_fence {
                if let Some(last) = tasks.last_mut() {
                    let base = (last.indent + 1) * 2;
                    let stripped = strip_up_to_spaces(line, base);
                    if is_fence_delimiter(stripped.trim_start(), fence_ch) {
                        in_fence = None;
                    }
                    last.notes.push(stripped.to_string());
                    continue;
                }
                in_fence = None;
            }

            if line.trim().is_empty() {
                if !tasks.is_empty() {
                    pending_blanks += 1;
                }
                continue;
            }

            if let Some((indent, done, rest)) = parse_task_prefix(line) {
                pending_blanks = 0;
                let meta = parse_metadata(rest.trim())?;
                if meta.text.is_empty() {
                    return Err(AppError::MalformedLine {
                        line: line_idx + 1,
                        content: line.to_string(),
                    });
                }
                tasks.push(Task {
                    done,
                    text: meta.text,
                    indent,
                    scope: meta.scope,
                    tags: meta.tags,
                    priority: meta.priority,
                    added: meta.added,
                    done_at: meta.done_at,
                    notes: Vec::new(),
                });
                continue;
            }

            // Indented plain text attaches as note to the previous task.
            if let Some(last) = tasks.last_mut() {
                let min_indent = (last.indent + 1) * 2;
                let leading = count_leading_spaces(line);
                if leading >= min_indent {
                    if !last.notes.is_empty() && pending_blanks > 0 {
                        last.notes.push(String::new());
                    }
                    pending_blanks = 0;
                    let stripped = &line[min_indent..];
                    if let Some(ch) = fence_start_char(stripped.trim_start()) {
                        in_fence = Some(ch);
                    }
                    last.notes.push(stripped.to_string());
                    continue;
                }
            }

            // Skip top-level comments / blank headers gracefully if placed before tasks.
            let trimmed = line.trim();
            if tasks.is_empty() && (trimmed.starts_with('#') || trimmed.starts_with("//")) {
                continue;
            }

            return Err(AppError::MalformedLine {
                line: line_idx + 1,
                content: line.to_string(),
            });
        }

        for t in &mut tasks {
            trim_notes(&mut t.notes);
        }

        Ok(Self { tasks })
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for task in &self.tasks {
            write_task_line(&mut out, task, task.indent);
        }
        out
    }

    pub fn checked_index(&self, one_based: usize) -> Result<usize> {
        if one_based == 0 || one_based > self.tasks.len() {
            return Err(AppError::InvalidId {
                id: one_based,
                len: self.tasks.len(),
            });
        }
        Ok(one_based - 1)
    }

    pub fn task(&self, one_based: usize) -> Result<&Task> {
        let idx = self.checked_index(one_based)?;
        Ok(&self.tasks[idx])
    }

    pub fn subtree_end(&self, zero_based: usize) -> usize {
        let base_indent = self.tasks[zero_based].indent;
        self.tasks
            .iter()
            .enumerate()
            .skip(zero_based + 1)
            .find(|(_, t)| t.indent <= base_indent)
            .map(|(i, _)| i)
            .unwrap_or(self.tasks.len())
    }

    pub fn subtree(&self, one_based: usize) -> Result<&[Task]> {
        let idx = self.checked_index(one_based)?;
        Ok(&self.tasks[idx..self.subtree_end(idx)])
    }

    pub fn effective_scope(&self, zero_based: usize) -> Option<&str> {
        let task = self.tasks.get(zero_based)?;
        if let Some(ref s) = task.scope {
            return Some(s.as_str());
        }
        let mut needed = task.indent;
        for i in (0..zero_based).rev() {
            let anc = &self.tasks[i];
            if anc.indent < needed {
                needed = anc.indent;
                if let Some(ref s) = anc.scope {
                    return Some(s.as_str());
                }
                if needed == 0 {
                    break;
                }
            }
        }
        None
    }

    /// Inherit ancestor tags merged with own tags (deduplicated, ancestor-first).
    pub fn effective_tags(&self, zero_based: usize) -> Vec<String> {
        let Some(task) = self.tasks.get(zero_based) else {
            return Vec::new();
        };
        let mut chain = vec![zero_based];
        let mut needed = task.indent;
        for i in (0..zero_based).rev() {
            let anc = &self.tasks[i];
            if anc.indent < needed {
                needed = anc.indent;
                chain.push(i);
                if needed == 0 {
                    break;
                }
            }
        }
        chain.reverse();
        let mut out = Vec::new();
        for idx in chain {
            for tag in &self.tasks[idx].tags {
                if !out
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(tag))
                {
                    out.push(tag.clone());
                }
            }
        }
        out
    }

    /// Resolve effective platform tags against `known_platforms`; returns `["all"]` if none apply.
    pub fn effective_platforms(
        &self,
        zero_based: usize,
        known_platforms: &[String],
    ) -> Vec<String> {
        let Some(task) = self.tasks.get(zero_based) else {
            return vec!["all".to_string()];
        };
        let own: Vec<String> = task
            .tags
            .iter()
            .filter(|t| known_platforms.iter().any(|p| p.eq_ignore_ascii_case(t)))
            .map(|t| t.to_ascii_lowercase())
            .collect();
        if !own.is_empty() {
            return own;
        }
        let mut needed = task.indent;
        for i in (0..zero_based).rev() {
            let anc = &self.tasks[i];
            if anc.indent < needed {
                needed = anc.indent;
                let anc_plats: Vec<String> = anc
                    .tags
                    .iter()
                    .filter(|t| known_platforms.iter().any(|p| p.eq_ignore_ascii_case(t)))
                    .map(|t| t.to_ascii_lowercase())
                    .collect();
                if !anc_plats.is_empty() {
                    return anc_plats;
                }
                if needed == 0 {
                    break;
                }
            }
        }
        vec!["all".to_string()]
    }

    pub fn subtree_horizon(&self, root_zero_based: usize) -> Horizon {
        let end = self.subtree_end(root_zero_based);
        let slice = &self.tasks[root_zero_based..end];
        if slice.iter().all(|t| t.done) {
            Horizon::Done
        } else if slice.iter().any(|t| !t.done && t.horizon() == Horizon::Now) {
            Horizon::Now
        } else {
            Horizon::Later
        }
    }

    pub fn has_open_descendant(&self, zero_based: usize) -> bool {
        let end = self.subtree_end(zero_based);
        self.tasks[zero_based..end].iter().any(|t| !t.done)
    }

    pub fn add(&mut self, parent_one_based: Option<usize>, mut task: Task) -> Result<usize> {
        task.text = clean_title(&task.text)?;
        trim_notes(&mut task.notes);
        task.tags = clean_tags(task.tags)?;
        if let Some(ref s) = task.scope {
            task.scope = Some(clean_scope(s)?);
        }

        if let Some(p_one) = parent_one_based {
            let p_idx = self.checked_index(p_one)?;
            task.indent = self.tasks[p_idx].indent + 1;
            let insert_at = self.subtree_end(p_idx);
            self.tasks.insert(insert_at, task);
            Ok(insert_at + 1)
        } else {
            task.indent = 0;
            self.tasks.push(task);
            Ok(self.tasks.len())
        }
    }

    pub fn edit(&mut self, one_based: usize, patch: TaskPatch) -> Result<usize> {
        let idx = self.checked_index(one_based)?;
        if let Some(title) = patch.text {
            self.tasks[idx].text = clean_title(&title)?;
        }
        if let Some(scope_opt) = patch.scope {
            self.tasks[idx].scope = scope_opt.as_deref().map(clean_scope).transpose()?;
        }
        if let Some(tags) = patch.replace_tags {
            self.tasks[idx].tags = clean_tags(tags)?;
        }
        if !patch.add_tags.is_empty() {
            for t in clean_tags(patch.add_tags)? {
                if !self.tasks[idx]
                    .tags
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&t))
                {
                    self.tasks[idx].tags.push(t);
                }
            }
        }
        if !patch.rm_tags.is_empty() {
            let rm = clean_tags(patch.rm_tags)?;
            self.tasks[idx]
                .tags
                .retain(|x| !rm.iter().any(|r| r.eq_ignore_ascii_case(x)));
        }
        if let Some(prio) = patch.priority {
            self.tasks[idx].priority = prio;
        }
        if let Some(added) = patch.added {
            self.tasks[idx].added = added;
        }
        if let Some(done_at) = patch.done_at {
            self.tasks[idx].done_at = done_at;
        }
        if let Some(done) = patch.done {
            self.tasks[idx].done = done;
        }
        match patch.note {
            NotePatch::Keep => {}
            NotePatch::Clear => self.tasks[idx].notes.clear(),
            NotePatch::Set(mut lines) => {
                trim_notes(&mut lines);
                self.tasks[idx].notes = lines;
            }
            NotePatch::Append(mut lines) => {
                trim_notes(&mut lines);
                if !lines.is_empty() {
                    self.tasks[idx].notes.extend(lines);
                }
            }
        }
        Ok(one_based)
    }

    /// Move `one_based` (and its subtree) under `new_parent_one_based` (`0` = top-level).
    pub fn reparent(&mut self, one_based: usize, new_parent_one_based: usize) -> Result<usize> {
        let src_idx = self.checked_index(one_based)?;
        let src_end = self.subtree_end(src_idx);
        let src_indent = self.tasks[src_idx].indent;

        if new_parent_one_based == 0 {
            let mut segment: Vec<Task> = self.tasks.drain(src_idx..src_end).collect();
            for t in &mut segment {
                t.indent = t.indent.saturating_sub(src_indent);
            }
            let insert_at = self.tasks.len();
            self.tasks.splice(insert_at..insert_at, segment);
            return Ok(insert_at + 1);
        }

        let parent_idx = self.checked_index(new_parent_one_based)?;
        if parent_idx >= src_idx && parent_idx < src_end {
            return Err(AppError::InvalidArgs(
                "cannot move a task inside its own subtree".to_string(),
            ));
        }

        let parent_indent = self.tasks[parent_idx].indent;
        let mut segment: Vec<Task> = self.tasks.drain(src_idx..src_end).collect();
        let adj_parent = if parent_idx > src_idx {
            parent_idx - segment.len()
        } else {
            parent_idx
        };
        let insert_at = self.subtree_end(adj_parent);

        let new_base_indent = parent_indent + 1;
        for t in &mut segment {
            let rel = t.indent.saturating_sub(src_indent);
            t.indent = new_base_indent + rel;
        }
        self.tasks.splice(insert_at..insert_at, segment);
        Ok(insert_at + 1)
    }

    pub fn remove_subtree(&mut self, one_based: usize) -> Result<Vec<Task>> {
        let idx = self.checked_index(one_based)?;
        let end = self.subtree_end(idx);
        Ok(self.tasks.drain(idx..end).collect())
    }
}

pub fn write_task_line(out: &mut String, task: &Task, indent: usize) {
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push_str(if task.done { "x " } else { "- " });
    out.push_str(&task.render_line_content());
    out.push('\n');

    let note_pad = "  ".repeat(indent + 1);
    for line in &task.notes {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&note_pad);
            out.push_str(line);
            out.push('\n');
        }
    }
}

pub struct ParsedMeta {
    pub text: String,
    pub scope: Option<String>,
    pub tags: Vec<String>,
    pub priority: Option<Priority>,
    pub added: Option<String>,
    pub done_at: Option<String>,
}

pub fn parse_metadata(raw: &str) -> Result<ParsedMeta> {
    let mut words: Vec<&str> = raw.split_whitespace().collect();
    let mut scope: Option<String> = None;
    let mut tags: Vec<String> = Vec::new();
    let mut priority: Option<Priority> = None;
    let mut added: Option<String> = None;
    let mut done_at: Option<String> = None;

    while let Some(last) = words.last().copied() {
        if let Some(s) = last.strip_prefix('+') {
            if !s.is_empty() && !s.contains(char::is_whitespace) {
                if scope.is_some() {
                    return Err(AppError::InvalidArgs(
                        "task can only have one `+scope` tag".to_string(),
                    ));
                }
                scope = Some(clean_scope(s)?);
                words.pop();
                continue;
            }
            break;
        }

        if let Some(t) = last.strip_prefix('#') {
            if is_valid_inline_tag(t) {
                let cleaned = clean_tag(t)?;
                if !tags.iter().any(|x| x.eq_ignore_ascii_case(&cleaned)) {
                    tags.push(cleaned);
                }
                words.pop();
                continue;
            }
            break;
        }

        if let Some(attr) = last.strip_prefix('@') {
            if let Some(date) = attr
                .strip_prefix("added(")
                .and_then(|v| v.strip_suffix(')'))
            {
                if is_iso_date(date) {
                    added = Some(date.to_string());
                    words.pop();
                    continue;
                }
                return Err(AppError::InvalidArgs(format!(
                    "invalid date in `@added({date})`: expected YYYY-MM-DD"
                )));
            }
            if let Some(date) = attr.strip_prefix("done(").and_then(|v| v.strip_suffix(')')) {
                if is_iso_date(date) {
                    done_at = Some(date.to_string());
                    words.pop();
                    continue;
                }
                return Err(AppError::InvalidArgs(format!(
                    "invalid date in `@done({date})`: expected YYYY-MM-DD"
                )));
            }
            if let Ok(p) = Priority::parse(attr) {
                priority = Some(p);
                words.pop();
                continue;
            }
            break;
        }

        break;
    }

    tags.reverse();
    Ok(ParsedMeta {
        text: words.join(" "),
        scope,
        tags,
        priority,
        added,
        done_at,
    })
}

pub fn clean_title(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidArgs(
            "task title cannot be empty".to_string(),
        ));
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(AppError::InvalidArgs(
            "task title must be a single line; put multi-line details in `--note`".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn clean_scope(raw: &str) -> Result<String> {
    let s = raw.trim().trim_start_matches('+');
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return Err(AppError::InvalidArgs(format!(
            "invalid scope `{raw}`: must be non-empty without whitespace"
        )));
    }
    Ok(s.to_string())
}

pub fn clean_tag(raw: &str) -> Result<String> {
    let t = raw.trim().trim_start_matches('#');
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return Err(AppError::InvalidArgs(format!(
            "invalid tag `{raw}`: must be non-empty without whitespace"
        )));
    }
    if t.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::InvalidArgs(format!(
            "invalid tag `#{t}`: numeric tags are reserved for issue/PR refs"
        )));
    }
    Ok(t.to_string())
}

pub fn clean_tags(tags: Vec<String>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for raw in tags {
        for part in raw.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cleaned = clean_tag(trimmed)?;
            if !out
                .iter()
                .any(|x: &String| x.eq_ignore_ascii_case(&cleaned))
            {
                out.push(cleaned);
            }
        }
    }
    Ok(out)
}

pub fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

pub fn split_note_text(raw: &str) -> Vec<String> {
    let mut lines: Vec<String> = raw.lines().map(|l| l.trim_end().to_string()).collect();
    trim_notes(&mut lines);
    lines
}

pub fn resolve_todo_path(
    cwd: &Path,
    explicit_file: Option<&Path>,
    explicit_dir: Option<&Path>,
    create_if_missing: bool,
) -> Result<PathBuf> {
    if let Some(file) = explicit_file {
        let path = resolve_rel(cwd, file);
        if !path.exists() && !create_if_missing {
            return Err(AppError::TodoNotFound(path));
        }
        return Ok(path);
    }

    if let Some(dir) = explicit_dir {
        let dir_path = resolve_rel(cwd, dir);
        if !dir_path.is_dir() && !create_if_missing {
            return Err(AppError::TodoNotFound(dir_path));
        }
        let path = dir_path.join(TODO_FILE_NAME);
        if !path.is_file() && !create_if_missing {
            return Err(AppError::TodoNotFound(dir_path));
        }
        return Ok(path);
    }

    let mut cur = cwd.to_path_buf();
    loop {
        let candidate = cur.join(TODO_FILE_NAME);
        if candidate.is_file() {
            return Ok(candidate);
        }
        if !cur.pop() {
            break;
        }
    }

    if create_if_missing {
        Ok(cwd.join(TODO_FILE_NAME))
    } else {
        Err(AppError::TodoNotFound(cwd.to_path_buf()))
    }
}

pub fn resolve_rel(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

pub fn atomic_write(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("todo.txt");
    let tmp = path.with_file_name(format!(".{name}.tmp.{}", std::process::id()));
    fs::write(&tmp, content)?;
    if fs::rename(&tmp, path).is_err() {
        fs::write(path, content)?;
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

pub fn today_iso_date() -> String {
    if let Ok(out) = Command::new("date").arg("+%Y-%m-%d").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if is_iso_date(&s) {
                return s;
            }
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn parse_task_prefix(line: &str) -> Option<(usize, bool, &str)> {
    let spaces = count_leading_spaces(line);
    if !spaces.is_multiple_of(2) {
        return None;
    }
    let indent = spaces / 2;
    let rest = &line[spaces..];
    if let Some(after) = rest.strip_prefix("- ") {
        if let Some(gfm) = after
            .strip_prefix("[x] ")
            .or_else(|| after.strip_prefix("[X] "))
        {
            return Some((indent, true, gfm));
        }
        if let Some(gfm) = after.strip_prefix("[ ] ") {
            return Some((indent, false, gfm));
        }
        return Some((indent, false, after));
    }
    if let Some(after) = rest.strip_prefix("x ") {
        return Some((indent, true, after));
    }
    None
}

fn is_valid_inline_tag(token: &str) -> bool {
    let Some(first) = token.chars().next() else {
        return false;
    };
    !first.is_ascii_digit()
        && !token.chars().any(char::is_whitespace)
        && token
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn count_leading_spaces(s: &str) -> usize {
    s.bytes().take_while(|b| *b == b' ').count()
}

fn strip_up_to_spaces(line: &str, max_spaces: usize) -> &str {
    let n = count_leading_spaces(line).min(max_spaces);
    &line[n..]
}

fn fence_start_char(trimmed: &str) -> Option<char> {
    if trimmed.starts_with("```") {
        Some('`')
    } else if trimmed.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

fn is_fence_delimiter(trimmed: &str, ch: char) -> bool {
    let pat = if ch == '`' { "```" } else { "~~~" };
    trimmed.starts_with(pat) && trimmed.trim_start_matches(ch).trim().is_empty()
}

fn trim_notes(notes: &mut Vec<String>) {
    while notes.first().map(|s| s.trim().is_empty()).unwrap_or(false) {
        notes.remove(0);
    }
    while notes.last().map(|s| s.trim().is_empty()).unwrap_or(false) {
        notes.pop();
    }
}
