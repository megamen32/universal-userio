//! Neutral formatting of the exact prepared draft body. UTF-16 boundaries
//! match messenger offsets; a broken span drops all styles, never the text.
use serde_json::{json, Value};

fn url_valid(url: &str) -> bool {
    let Some(tail) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else {
        return false;
    };
    let count = tail.chars().count();
    // Python's regex excludes U+001C..U+001F from \S as whitespace.
    (1..=2048).contains(&count)
        && !tail.chars().any(|c| c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c))
}

pub fn normalize(text: &str, entities: &Value) -> Vec<Value> {
    let Some(items) = entities.as_array() else { return Vec::new(); };
    if items.is_empty() || items.len() > 100 {
        return Vec::new();
    }
    let mut edges = vec![0usize];
    let mut at = 0usize;
    for character in text.chars() {
        at += character.len_utf16();
        edges.push(at);
    }
    let mut spans = Vec::with_capacity(items.len());
    for item in items {
        let Some(fields) = item.as_object() else { return Vec::new(); };
        if fields.keys().any(|key| !matches!(key.as_str(), "type" | "offset" | "length" | "url")) {
            return Vec::new();
        }
        let Some(kind) = item["type"].as_str() else { return Vec::new(); };
        if !matches!(kind, "bold" | "italic" | "link" | "quote") {
            return Vec::new();
        }
        let (Some(offset), Some(length)) = (item["offset"].as_u64(), item["length"].as_u64()) else {
            return Vec::new();
        };
        let (Ok(offset), Ok(length)) = (usize::try_from(offset), usize::try_from(length)) else {
            return Vec::new();
        };
        let Some(end) = offset.checked_add(length) else { return Vec::new(); };
        if length == 0 || edges.binary_search(&offset).is_err() || edges.binary_search(&end).is_err() {
            return Vec::new();
        }
        let mut span = json!({"type":kind,"offset":offset,"length":length});
        if kind == "link" {
            let Some(url) = item["url"].as_str() else { return Vec::new(); };
            if !url_valid(url) {
                return Vec::new();
            }
            span["url"] = json!(url);
        }
        spans.push((offset, length, span));
    }
    // Stable sort keeps the original order of equal offset/length spans.
    spans.sort_by_key(|(offset, length, _)| (*offset, std::cmp::Reverse(*length)));
    spans.into_iter().map(|(_, _, span)| span).collect()
}
