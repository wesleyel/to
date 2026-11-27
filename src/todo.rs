use std::fs;
use std::path::Path;

use crate::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    High,
    Medium,
    Low,
}

impl Priority {
    pub fn parse(value: &str) -> Result<Self> {
        match value.to_ascii_lowercase().as_str() {
            "high" | "h" => Ok(Self::High),
            "medium" | "med" | "m" => Ok(Self::Medium),
            "low" | "l" => Ok(Self::Low),
            _ => Err(AppError::InvalidArgs(format!(
                "priority must be high, medium, or low; got `{value}`"
            ))),
        }
    }

    pub fn parse_optional(value: &str) -> Result<Option<Self>> {
        if matches!(
            value.to_ascii_lowercase().as_str(),
            "none" | "clear" | "off" | "-"
        ) {
            return Ok(None);
        }
        Ok(Some(Self::parse(value)?))
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::High => "@high",
            Self::Medium => "@medium",
            Self::Low => "@low",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub done: bool,
    pub text: String,
    pub indent: usize,
    pub priority: Option<Priority>,
    pub labels: Vec<String>,
    pub notes: Vec<String>,
    pub section: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteEdit {
    Keep,
    Set(Vec<String>),
    Append(Vec<String>),
    Clear,
}

impl Default for NoteEdit {
    fn default() -> Self {
        Self::Keep
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EditPatch {
    pub text: Option<String>,
    pub priority: Option<Option<Priority>>,
    pub replace_labels: Option<Vec<String>>,
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub note: NoteEdit,
    pub done: Option<bool>,
    pub section: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TodoList {
    preamble: Vec<String>,
    sections: Vec<String>,
    tasks: Vec<Task>,
}

impl TodoList {
    pub fn load(path: &Path) -> Result<Self> {
        let contents = fs::read_to_string(path)?;
        Self::parse(&contents)
    }

    pub fn parse(contents: &str) -> Result<Self> {
        let mut preamble: Vec<String> = Vec::new();
        let mut sections: Vec<String> = Vec::new();
        let mut tasks: Vec<Task> = Vec::new();
        let mut current_section: Option<String> = None;
        let mut seen_structure = false;
        let mut pending_blanks: usize = 0;
        let mut in_fence: Option<char> = None;

        for (line_number, raw_line) in contents.lines().enumerate() {
            let line = raw_line.trim_end();

            // Inside a fenced code block belonging to the current task's note.
            if let Some(fence_ch) = in_fence {
                if let Some(last_task) = tasks.last_mut() {
                    let base_indent = (last_task.indent + 1) * 2;
                    let stripped = strip_up_to_spaces(line, base_indent);
                    if is_fence_delimiter(stripped.trim_start(), Some(fence_ch)) {
                        in_fence = None;
                    }
                    last_task.notes.push(stripped.to_string());
                    continue;
                } else {
                    in_fence = None;
                }
            }

            if line.is_empty() {
                if !seen_structure {
                    preamble.push(String::new());
                } else if !tasks.is_empty() {
                    pending_blanks += 1;
                }
                continue;
            }

            // Section heading `## Section Name` at column 0.
            if let Some(heading) = line.strip_prefix("## ") {
                let name = heading.trim().to_string();
                if name.is_empty() {
                    return Err(AppError::MalformedTodoLine {
                        line: line_number + 1,
                        content: line.to_string(),
                    });
                }
                seen_structure = true;
                pending_blanks = 0;
                if !sections.iter().any(|s| s == &name) {
                    sections.push(name.clone());
                }
                current_section = Some(name);
                continue;
            }

            // Try parsing as a task checkbox line.
            if let Some((indent, done, raw_text)) = parse_task_line(line) {
                seen_structure = true;
                pending_blanks = 0;
                let (text, priority, labels) = parse_task_metadata(raw_text.trim())?;
                if text.is_empty() {
                    return Err(AppError::MalformedTodoLine {
                        line: line_number + 1,
                        content: line.to_string(),
                    });
                }
                tasks.push(Task {
                    done,
                    text,
                    indent,
                    priority,
                    labels,
                    notes: Vec::new(),
                    section: current_section.clone(),
                });
                continue;
            }

            // Before any section or task, keep Markdown preamble lines (e.g. `# Title`, intro).
            if !seen_structure {
                preamble.push(line.to_string());
                continue;
            }

            // Indented continuation line -> attaches to the most recent task's `notes`.
            if let Some(last_task) = tasks.last_mut() {
                let min_indent = (last_task.indent + 1) * 2;
                let leading = count_leading_spaces(line);
                if leading >= min_indent {
                    if !last_task.notes.is_empty() && pending_blanks > 0 {
                        last_task.notes.push(String::new());
                    }
                    pending_blanks = 0;
                    let stripped = &line[min_indent..];
                    if let Some(ch) = fence_start_char(stripped.trim_start()) {
                        in_fence = Some(ch);
                    }
                    last_task.notes.push(stripped.to_string());
                    continue;
                }
            }

            // Ignore standalone HTML comments or section-level horizontal rules gracefully.
            let trimmed = line.trim();
            if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
                pending_blanks = 0;
                continue;
            }

            return Err(AppError::MalformedTodoLine {
                line: line_number + 1,
                content: line.to_string(),
            });
        }

        while preamble.last().map(|l| l.is_empty()).unwrap_or(false) {
            preamble.pop();
        }
        for task in &mut tasks {
            trim_notes(&mut task.notes);
        }

        Ok(Self {
            preamble,
            sections,
            tasks,
        })
    }

    pub fn render_markdown(&self) -> String {
        let mut out = String::new();

        if !self.preamble.is_empty() {
            for line in &self.preamble {
                out.push_str(line);
                out.push('\n');
            }
            if !self.tasks.is_empty() || !self.sections.is_empty() {
                out.push('\n');
            }
        }

        // First emit tasks without a section (if any).
        let unsectioned: Vec<&Task> = self
            .tasks
            .iter()
            .filter(|t| t.section.is_none())
            .collect();
        for task in &unsectioned {
            write_task_markdown(&mut out, task, task.indent);
        }
        if !unsectioned.is_empty() && !self.sections.is_empty() {
            out.push('\n');
        }

        // Emit sections in deterministic order.
        for (sec_idx, section) in self.sections.iter().enumerate() {
            if sec_idx > 0 {
                out.push('\n');
            }
            out.push_str("## ");
            out.push_str(section);
            out.push('\n');

            let section_tasks: Vec<&Task> = self
                .tasks
                .iter()
                .filter(|t| t.section.as_deref() == Some(section.as_str()))
                .collect();

            if !section_tasks.is_empty() {
                out.push('\n');
                for task in section_tasks {
                    write_task_markdown(&mut out, task, task.indent);
                }
            }
        }

        out
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let contents = self.render_markdown();
        atomic_write(path, &contents)
    }

    pub fn title(&self) -> Option<&str> {
        self.preamble
            .iter()
            .find_map(|line| line.strip_prefix("# ").map(|s| s.trim()))
            .filter(|s| !s.is_empty())
    }

    pub fn sections(&self) -> &[String] {
        &self.sections
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn add(&mut self, text: String) -> Result<usize> {
        self.add_with_details(text, None, Vec::new(), None, Vec::new(), false)
    }

    pub fn add_with_details(
        &mut self,
        text: String,
        priority: Option<Priority>,
        labels: Vec<String>,
        section: Option<String>,
        notes: Vec<String>,
        done: bool,
    ) -> Result<usize> {
        let text = clean_task_text(text)?;
        let labels = clean_labels(labels)?;
        let mut notes = notes;
        trim_notes(&mut notes);

        let target_section = match section {
            Some(sec) => Some(self.resolve_or_register_section(&sec)?),
            None => self.default_section(),
        };

        let insert_at = self.insertion_index_for_section(target_section.as_deref());
        self.tasks.insert(
            insert_at,
            Task {
                done,
                text,
                indent: 0,
                priority,
                labels,
                notes,
                section: target_section,
            },
        );
        Ok(insert_at + 1)
    }

    pub fn add_child_with_details(
        &mut self,
        parent_index: usize,
        text: String,
        priority: Option<Priority>,
        labels: Vec<String>,
        notes: Vec<String>,
        done: bool,
    ) -> Result<usize> {
        let parent = self.checked_index(parent_index)?;
        let indent = self.tasks[parent].indent + 1;
        let section = self.tasks[parent].section.clone();
        let insert_at = self.subtree_end(parent);
        let text = clean_task_text(text)?;
        let labels = clean_labels(labels)?;
        let mut notes = notes;
        trim_notes(&mut notes);

        self.tasks.insert(
            insert_at,
            Task {
                done,
                text,
                indent,
                priority,
                labels,
                notes,
                section,
            },
        );
        Ok(insert_at + 1)
    }

    pub fn edit_task(&mut self, index: usize, patch: EditPatch) -> Result<usize> {
        let idx = self.checked_index(index)?;

        if let Some(new_text) = patch.text {
            self.tasks[idx].text = clean_task_text(new_text)?;
        }

        if let Some(priority) = patch.priority {
            self.tasks[idx].priority = priority;
        }

        if let Some(replace_labels) = patch.replace_labels {
            self.tasks[idx].labels = clean_labels(replace_labels)?;
        }

        if !patch.add_labels.is_empty() {
            let to_add = clean_labels(patch.add_labels)?;
            for label in to_add {
                if !self.tasks[idx].labels.contains(&label) {
                    self.tasks[idx].labels.push(label);
                }
            }
        }

        if !patch.remove_labels.is_empty() {
            let to_remove = clean_labels(patch.remove_labels)?;
            self.tasks[idx]
                .labels
                .retain(|label| !to_remove.contains(label));
        }

        match patch.note {
            NoteEdit::Keep => {}
            NoteEdit::Clear => self.tasks[idx].notes.clear(),
            NoteEdit::Set(mut lines) => {
                trim_notes(&mut lines);
                self.tasks[idx].notes = lines;
            }
            NoteEdit::Append(mut lines) => {
                trim_notes(&mut lines);
                if !lines.is_empty() {
                    self.tasks[idx].notes.extend(lines);
                }
            }
        }

        if let Some(done) = patch.done {
            self.tasks[idx].done = done;
        }

        if let Some(section) = patch.section {
            let new_index = self.move_task_to_section(index, &section)?;
            return Ok(new_index);
        }

        Ok(index)
    }

    pub fn subtree(&self, index: usize) -> Result<&[Task]> {
        let index = self.checked_index(index)?;
        Ok(&self.tasks[index..self.subtree_end(index)])
    }

    pub fn subtree_end(&self, index: usize) -> usize {
        let indent = self.tasks[index].indent;
        let section = self.tasks[index].section.as_deref();
        self.tasks
            .iter()
            .enumerate()
            .skip(index + 1)
            .find(|(_, task)| task.indent <= indent || task.section.as_deref() != section)
            .map(|(idx, _)| idx)
            .unwrap_or(self.tasks.len())
    }

    pub fn has_open_descendant(&self, index: usize) -> bool {
        let end = self.subtree_end(index);
        self.tasks[index..end].iter().any(|t| !t.done)
    }

    pub fn mark_done(&mut self, index: usize) -> Result<&Task> {
        let task = self.task_mut(index)?;
        task.done = true;
        Ok(task)
    }

    pub fn mark_undone(&mut self, index: usize) -> Result<&Task> {
        let task = self.task_mut(index)?;
        task.done = false;
        Ok(task)
    }

    /// Remove a task and its subtree (returning all removed tasks).
    pub fn remove_subtree(&mut self, index: usize) -> Result<Vec<Task>> {
        let idx = self.checked_index(index)?;
        let end = self.subtree_end(idx);
        Ok(self.tasks.drain(idx..end).collect())
    }

    pub fn insert_subtree(
        &mut self,
        section: Option<String>,
        mut segment: Vec<Task>,
    ) -> Result<usize> {
        if segment.is_empty() {
            return Err(AppError::EmptyTask);
        }
        let target_section = match section {
            Some(sec) => Some(self.resolve_or_register_section(&sec)?),
            None => self.default_section(),
        };
        let base_indent = segment[0].indent;
        for task in &mut segment {
            task.indent = task.indent.saturating_sub(base_indent);
            task.section = target_section.clone();
        }
        let insert_at = self.insertion_index_for_section(target_section.as_deref());
        self.tasks.splice(insert_at..insert_at, segment);
        Ok(insert_at + 1)
    }

    pub fn next_open_task(&self) -> Option<(usize, &Task)> {
        self.tasks
            .iter()
            .enumerate()
            .find(|(_, task)| !task.done)
            .map(|(index, task)| (index + 1, task))
    }

    pub fn task(&self, index: usize) -> Result<&Task> {
        let index = self.checked_index(index)?;
        Ok(&self.tasks[index])
    }

    pub fn move_task(&mut self, from: usize, to: usize) -> Result<()> {
        let from_index = self.checked_index(from)?;
        let list_len = self.tasks.len();

        if to == from {
            return Ok(());
        }

        let to_index = if to > list_len + 1 {
            return Err(AppError::InvalidTaskIndex {
                index: to,
                len: list_len,
            });
        } else if to == list_len + 1 {
            list_len
        } else {
            self.checked_index(to)?
        };

        let moved_indent = self.tasks[from_index].indent;
        let subtree_end = self.subtree_end(from_index);
        if to_index >= from_index && to_index < subtree_end {
            return Err(AppError::InvalidArgs(
                "cannot move a task into its own subtree".to_string(),
            ));
        }

        let mut segment: Vec<Task> = self.tasks.drain(from_index..subtree_end).collect();

        let mut insert_at = to_index;
        if from_index < to_index {
            insert_at = insert_at.saturating_sub(segment.len());
        }
        if insert_at > self.tasks.len() {
            insert_at = self.tasks.len();
        }

        let (target_indent, target_section) = if let Some(target_task) = self.tasks.get(insert_at) {
            (Some(target_task.indent), target_task.section.clone())
        } else if let Some(prev_task) = insert_at.checked_sub(1).and_then(|i| self.tasks.get(i)) {
            (Some(0), prev_task.section.clone())
        } else {
            (None, segment[0].section.clone())
        };

        if let Some(target_indent) = target_indent {
            let indent_delta = target_indent as isize - moved_indent as isize;
            for task in &mut segment {
                if indent_delta > 0 {
                    task.indent = task.indent.saturating_add(indent_delta as usize);
                } else if indent_delta < 0 {
                    task.indent = task.indent.saturating_sub((-indent_delta) as usize);
                }
            }
        }

        for task in &mut segment {
            task.section = target_section.clone();
        }

        self.tasks.splice(insert_at..insert_at, segment);
        Ok(())
    }

    pub fn move_task_to_section(&mut self, from: usize, section_name: &str) -> Result<usize> {
        let from_index = self.checked_index(from)?;
        let target_section = self.resolve_or_register_section(section_name)?;
        let subtree_end = self.subtree_end(from_index);
        let mut segment: Vec<Task> = self.tasks.drain(from_index..subtree_end).collect();

        let base_indent = segment[0].indent;
        for task in &mut segment {
            task.indent = task.indent.saturating_sub(base_indent);
            task.section = Some(target_section.clone());
        }

        let insert_at = self.insertion_index_for_section(Some(target_section.as_str()));
        self.tasks.splice(insert_at..insert_at, segment);
        Ok(insert_at + 1)
    }

    pub fn prune_completed(&mut self) -> usize {
        if self.tasks.is_empty() {
            return 0;
        }

        let mut pruned = 0usize;
        let mut index = 0usize;
        while index < self.tasks.len() {
            if !self.tasks[index].done {
                index += 1;
                continue;
            }

            let subtree_end = self.subtree_end(index);
            let all_done = self.tasks[index..subtree_end].iter().all(|task| task.done);
            if !all_done {
                index += 1;
                continue;
            }

            pruned += subtree_end - index;
            self.tasks.drain(index..subtree_end);
        }

        pruned
    }

    /// Preview or extract completed top-level subtrees (`indent == 0` and all descendants done).
    /// Leaves completed subtasks of open epics untouched.
    pub fn find_auto_archivable_ranges(&self) -> Vec<(usize, usize)> {
        let mut ranges = Vec::new();
        let mut index = 0usize;
        while index < self.tasks.len() {
            let end = self.subtree_end(index);
            if self.tasks[index].indent == 0 && self.tasks[index..end].iter().all(|t| t.done) {
                ranges.push((index, end));
                index = end;
            } else {
                index += 1;
            }
        }
        ranges
    }

    pub fn extract_auto_archivable(&mut self) -> Vec<Task> {
        let ranges = self.find_auto_archivable_ranges();
        let mut extracted = Vec::new();
        for (start, end) in ranges.into_iter().rev() {
            let chunk: Vec<Task> = self.tasks.drain(start..end).collect();
            extracted.splice(0..0, chunk);
        }
        extracted
    }

    pub fn extract_archivable_indices(&mut self, indices: &[usize]) -> Result<Vec<Task>> {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &one_based in indices {
            let idx = self.checked_index(one_based)?;
            let end = self.subtree_end(idx);
            if !self.tasks[idx..end].iter().all(|t| t.done) {
                return Err(AppError::InvalidArgs(format!(
                    "cannot archive task {one_based}: task or one of its subtasks is still open"
                )));
            }
            ranges.push((idx, end));
        }

        // Deduplicate overlapping ranges (e.g. if both parent and child were passed).
        ranges.sort_by_key(|&(start, _)| start);
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (start, end) in ranges {
            if let Some((_, prev_end)) = merged.last_mut() {
                if start < *prev_end {
                    *prev_end = (*prev_end).max(end);
                    continue;
                }
            }
            merged.push((start, end));
        }

        let mut extracted = Vec::new();
        for (start, end) in merged.into_iter().rev() {
            let mut chunk: Vec<Task> = self.tasks.drain(start..end).collect();
            if let Some(first) = chunk.first() {
                let base_indent = first.indent;
                for t in &mut chunk {
                    t.indent = t.indent.saturating_sub(base_indent);
                }
            }
            extracted.splice(0..0, chunk);
        }

        Ok(extracted)
    }

    fn resolve_or_register_section(&mut self, name: &str) -> Result<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidArgs(
                "section name cannot be empty".to_string(),
            ));
        }
        // Exact or case-insensitive match with existing section.
        if let Some(existing) = self
            .sections
            .iter()
            .find(|s| s.eq_ignore_ascii_case(trimmed))
        {
            return Ok(existing.clone());
        }
        // Prefix/substring convenience (e.g. "now" -> "进行中 · Now") only if unique.
        let lower = trimmed.to_ascii_lowercase();
        let partial_matches: Vec<&String> = self
            .sections
            .iter()
            .filter(|s| s.to_ascii_lowercase().contains(&lower))
            .collect();
        if partial_matches.len() == 1 {
            return Ok(partial_matches[0].clone());
        }

        let owned = trimmed.to_string();
        self.sections.push(owned.clone());
        Ok(owned)
    }

    fn default_section(&self) -> Option<String> {
        if let Some(last) = self.tasks.last() {
            return last.section.clone();
        }
        self.sections.last().cloned()
    }

    fn insertion_index_for_section(&self, section: Option<&str>) -> usize {
        let Some(target) = section else {
            return self
                .tasks
                .iter()
                .take_while(|t| t.section.is_none())
                .count();
        };

        // If tasks already exist in this section, insert right after the last one.
        if let Some(last_pos) = self
            .tasks
            .iter()
            .rposition(|t| t.section.as_deref() == Some(target))
        {
            return last_pos + 1;
        }

        // Section currently empty: place before the first task of any subsequent section.
        let Some(target_sec_idx) = self.sections.iter().position(|s| s == target) else {
            return self.tasks.len();
        };

        for (i, task) in self.tasks.iter().enumerate() {
            if let Some(sec) = task.section.as_deref() {
                if let Some(sec_idx) = self.sections.iter().position(|s| s == sec) {
                    if sec_idx > target_sec_idx {
                        return i;
                    }
                }
            }
        }

        self.tasks.len()
    }

    fn task_mut(&mut self, index: usize) -> Result<&mut Task> {
        let index = self.checked_index(index)?;
        Ok(&mut self.tasks[index])
    }

    fn checked_index(&self, index: usize) -> Result<usize> {
        if index == 0 || index > self.tasks.len() {
            return Err(AppError::InvalidTaskIndex {
                index,
                len: self.tasks.len(),
            });
        }
        Ok(index - 1)
    }
}

impl Task {
    pub fn render_text(&self) -> String {
        let mut text = self.text.clone();

        if let Some(priority) = self.priority {
            text.push(' ');
            text.push_str(priority.tag());
        }

        for label in &self.labels {
            text.push(' ');
            text.push('#');
            text.push_str(label);
        }

        text
    }

    /// Render text safely for public GitHub Wiki pages (backtick metadata so `@high` never pings users).
    pub fn render_wiki_text(&self) -> String {
        let mut text = self.text.clone();

        if let Some(priority) = self.priority {
            text.push_str(" `");
            text.push_str(priority.as_str());
            text.push('`');
        }

        for label in &self.labels {
            text.push_str(" `#");
            text.push_str(label);
            text.push('`');
        }

        text
    }
}

pub fn write_task_markdown(out: &mut String, task: &Task, indent: usize) {
    let marker = if task.done { "- [x]" } else { "- [ ]" };
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push_str(marker);
    out.push(' ');
    out.push_str(&task.render_text());
    out.push('\n');

    let note_prefix = "  ".repeat(indent + 1);
    for note_line in &task.notes {
        if note_line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&note_prefix);
            out.push_str(note_line);
            out.push('\n');
        }
    }
}

pub fn atomic_write(path: &Path, contents: &str) -> Result<()> {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("TODO.md");
    let pid = std::process::id();
    let temp_path = path.with_file_name(format!(".{file_name}.tmp.{pid}"));
    fs::write(&temp_path, contents)?;

    if fs::rename(&temp_path, path).is_err() {
        fs::write(path, contents)?;
        let _ = fs::remove_file(&temp_path);
    }

    Ok(())
}

fn parse_task_line(line: &str) -> Option<(usize, bool, &str)> {
    let leading_spaces = count_leading_spaces(line);
    if leading_spaces % 2 != 0 {
        return None;
    }
    let indent = leading_spaces / 2;
    let trimmed = &line[leading_spaces..];

    for (prefix, done) in [
        ("- [ ] ", false),
        ("- [x] ", true),
        ("- [X] ", true),
        ("* [ ] ", false),
        ("* [x] ", true),
        ("* [X] ", true),
        ("[ ] ", false),
        ("[x] ", true),
        ("[X] ", true),
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some((indent, done, rest));
        }
    }

    None
}

fn count_leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ').count()
}

fn strip_up_to_spaces(line: &str, max_spaces: usize) -> &str {
    let spaces = count_leading_spaces(line).min(max_spaces);
    &line[spaces..]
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

fn is_fence_delimiter(trimmed: &str, expected: Option<char>) -> bool {
    match expected {
        Some('`') => trimmed.starts_with("```") && trimmed.trim_start_matches('`').trim().is_empty(),
        Some('~') => trimmed.starts_with("~~~") && trimmed.trim_start_matches('~').trim().is_empty(),
        _ => false,
    }
}

fn trim_notes(notes: &mut Vec<String>) {
    while notes.first().map(|s| s.trim().is_empty()).unwrap_or(false) {
        notes.remove(0);
    }
    while notes.last().map(|s| s.trim().is_empty()).unwrap_or(false) {
        notes.pop();
    }
}

pub fn split_note_text(raw: &str) -> Vec<String> {
    let mut lines: Vec<String> = raw
        .lines()
        .map(|l| l.trim_end().to_string())
        .collect();
    trim_notes(&mut lines);
    lines
}

fn clean_task_text(text: String) -> Result<String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err(AppError::EmptyTask);
    }
    if text.contains('\n') || text.contains('\r') {
        return Err(AppError::InvalidArgs(
            "task title must be a single line; put multi-line details in `--note`".to_string(),
        ));
    }
    Ok(text)
}

fn clean_labels(labels: Vec<String>) -> Result<Vec<String>> {
    let mut cleaned = Vec::new();
    for label in labels {
        let label = clean_label(&label)?;
        if !cleaned.contains(&label) {
            cleaned.push(label);
        }
    }
    Ok(cleaned)
}

pub fn clean_label(label: &str) -> Result<String> {
    let label = label.trim().trim_start_matches('#');
    if label.is_empty() {
        return Err(AppError::InvalidArgs("label cannot be empty".to_string()));
    }

    let first = label.chars().next().unwrap();
    if !first.is_ascii_alphabetic() {
        return Err(AppError::InvalidArgs(format!(
            "label `{label}` must start with an ASCII letter"
        )));
    }

    if !label
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(AppError::InvalidArgs(format!(
            "label `{label}` can only contain letters, numbers, hyphen, underscore, or dot"
        )));
    }

    Ok(label.to_ascii_lowercase())
}

fn is_valid_inline_label(token: &str) -> bool {
    let Some(first) = token.chars().next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn parse_task_metadata(text: &str) -> Result<(String, Option<Priority>, Vec<String>)> {
    let mut words = text.split_whitespace().collect::<Vec<_>>();
    let mut priority = None;
    let mut labels = Vec::new();

    loop {
        let Some(last) = words.last().copied() else {
            break;
        };

        if let Some(label) = last.strip_prefix('#') {
            if is_valid_inline_label(label) {
                labels.push(clean_label(label)?);
                words.pop();
                continue;
            }
            break;
        }

        if let Some(value) = last.strip_prefix('@') {
            if let Ok(parsed) = Priority::parse(value) {
                if priority.is_some() {
                    return Err(AppError::InvalidArgs(
                        "task can only have one priority tag".to_string(),
                    ));
                }
                priority = Some(parsed);
                words.pop();
                continue;
            }
            break;
        }

        break;
    }

    labels.reverse();
    Ok((words.join(" "), priority, labels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_markdown_sections_notes_and_code_fences_losslessly() {
        let md = "\
# Flowie Roadmap

> Intro line

## 进行中 · Now

- [ ] CloudKit 上架收尾 @high #ios #sync #v1.1
  需要完成开发者后台配置。

  ```bash
  # not a heading
  - [ ] not a task
  ```
  - [ ] 注册 App Group @high #manual
    位置：Apple Developer Portal

## 待办 · Next

- [ ] 修复超长备注无法滚动 (#19) @medium #desktop
";
        let list = TodoList::parse(md).unwrap();
        assert_eq!(list.title(), Some("Flowie Roadmap"));
        assert_eq!(list.sections(), &["进行中 · Now", "待办 · Next"]);
        assert_eq!(list.tasks().len(), 3);

        let t0 = &list.tasks()[0];
        assert_eq!(t0.text, "CloudKit 上架收尾");
        assert_eq!(t0.priority, Some(Priority::High));
        assert_eq!(t0.labels, vec!["ios", "sync", "v1.1"]);
        assert_eq!(t0.notes.len(), 6);
        assert_eq!(t0.notes[0], "需要完成开发者后台配置。");
        assert_eq!(t0.notes[1], "");
        assert_eq!(t0.notes[3], "# not a heading");
        assert_eq!(t0.notes[4], "- [ ] not a task");

        let t1 = &list.tasks()[1];
        assert_eq!(t1.indent, 1);
        assert_eq!(t1.notes, vec!["位置：Apple Developer Portal"]);

        let t2 = &list.tasks()[2];
        assert_eq!(t2.text, "修复超长备注无法滚动 (#19)");
        assert_eq!(t2.section.as_deref(), Some("待办 · Next"));

        let roundtrip = list.render_markdown();
        let reparsed = TodoList::parse(&roundtrip).unwrap();
        assert_eq!(list, reparsed);
    }

    #[test]
    fn supports_editing_text_notes_labels_and_section() {
        let mut list = TodoList::parse("## Now\n\n- [ ] old @low #a\n  old note\n\n## Later\n").unwrap();
        let new_idx = list
            .edit_task(
                1,
                EditPatch {
                    text: Some("new title".to_string()),
                    priority: Some(Some(Priority::High)),
                    add_labels: vec!["b".to_string()],
                    remove_labels: vec!["a".to_string()],
                    note: NoteEdit::Append(vec!["second line".to_string()]),
                    section: Some("later".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();

        assert_eq!(new_idx, 1);
        let t = list.task(1).unwrap();
        assert_eq!(t.text, "new title");
        assert_eq!(t.priority, Some(Priority::High));
        assert_eq!(t.labels, vec!["b"]);
        assert_eq!(t.notes, vec!["old note", "second line"]);
        assert_eq!(t.section.as_deref(), Some("Later"));
    }

    #[test]
    fn auto_archive_skips_completed_subtasks_of_open_epics() {
        let mut list = TodoList::parse(
            "- [ ] open epic\n  - [x] done child\n- [x] done epic\n  - [x] done child 2\n    note here\n",
        )
        .unwrap();

        let archived = list.extract_auto_archivable();
        assert_eq!(archived.len(), 2);
        assert_eq!(archived[0].text, "done epic");
        assert_eq!(archived[1].notes, vec!["note here"]);

        assert_eq!(list.tasks().len(), 2);
        assert_eq!(list.tasks()[0].text, "open epic");
        assert_eq!(list.tasks()[1].text, "done child");
    }

    #[test]
    fn keeps_github_issue_ref_at_end_as_text() {
        let list = TodoList::parse("- [ ] fix bug #18\n").unwrap();
        assert_eq!(list.tasks()[0].text, "fix bug #18");
        assert!(list.tasks()[0].labels.is_empty());
    }
}
