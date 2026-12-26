//! Shared text/JSON helpers for parsing agent output.

use serde_json::Value;

pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

pub fn one_line(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&collapsed, max_chars)
}

/// Collect candidate JSON values from free-form agent output:
/// fenced code blocks, the whole text, and every `{...}` prefix parsed with a
/// streaming deserializer (tolerates surrounding prose).
pub fn find_json_values(text: &str) -> Vec<Value> {
    let mut values = Vec::new();

    // 1. Fenced code blocks (```json ... ``` or ``` ... ```).
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let body_start = after.find('\n').map(|i| i + 1).unwrap_or(0);
        let body_and_after = &after[body_start..];
        if let Some(end) = body_and_after.find("```") {
            let block = body_and_after[..end].trim();
            if let Ok(v) = serde_json::from_str::<Value>(block) {
                values.push(v);
            }
            rest = &body_and_after[end + 3..];
        } else {
            break;
        }
    }

    // 2. Whole trimmed text.
    let trimmed = text.trim();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(v) = serde_json::from_str::<Value>(trimmed)
    {
        values.push(v);
    }

    // 3. Every `{` as a potential JSON start.
    for (idx, _) in text.match_indices('{') {
        let mut de = serde_json::Deserializer::from_str(&text[idx..]).into_iter::<Value>();
        if let Some(Ok(v)) = de.next()
            && v.is_object()
        {
            values.push(v);
        }
    }
    values
}

/// Find the last JSON object that contains `key` as a top-level field.
pub fn extract_json_object_with_key(text: &str, key: &str) -> Option<Value> {
    find_json_values(text)
        .into_iter()
        .rev()
        .find(|v| v.is_object() && v.get(key).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_from_fences_prose_and_multiple_objects() {
        let fenced = "说明文字\n```json\n{\"decision\":\"reply\",\"reply\":\"hi\"}\n```\n尾注";
        let v = extract_json_object_with_key(fenced, "decision").unwrap();
        assert_eq!(v["decision"], "reply");

        let prose = "思考过程... {\"summary\":\"first\"} 后来又给了 {\"summary\":\"second\",\"checks\":[]} 结束";
        let v = extract_json_object_with_key(prose, "summary").unwrap();
        assert_eq!(v["summary"], "second");

        assert!(extract_json_object_with_key("no json here", "decision").is_none());
        let plain = "{\"a\":1}";
        assert_eq!(extract_json_object_with_key(plain, "a").unwrap()["a"], 1);
    }

    #[test]
    fn truncation_and_one_line() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 3), "abc…");
        assert_eq!(one_line("a\n b\tc", 20), "a b c");
    }
}
