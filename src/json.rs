/// Minimal zero-dependency JSON builder for Agent-friendly `--json` output.

pub fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn opt_str(v: Option<&str>) -> String {
    match v {
        Some(s) => escape_str(s),
        None => "null".to_string(),
    }
}

pub fn str_array(items: &[String]) -> String {
    let inner = items
        .iter()
        .map(|s| escape_str(s))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

pub fn obj_array(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let mut out = String::from("[\n");
    for (idx, item) in items.iter().enumerate() {
        for line in item.lines() {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
        if idx + 1 < items.len() {
            out.pop();
            out.push_str(",\n");
        }
    }
    out.push(']');
    out
}
