//! JSON written the way Python's `json.dumps(..., ensure_ascii=False)` writes it, for text
//! that both versions hash or show: `", "` and `": "` between items, or an indent.

use serde_json::Value;

/// One line, Python's default separators.
pub fn dumps(value: &Value) -> String {
    write(value, None, 0)
}

/// One item per line, indented by `indent` spaces a level.
pub fn dumps_indented(value: &Value, indent: usize) -> String {
    write(value, Some(indent), 0)
}

/// Python's `repr` of a string: single quotes unless the text holds one.
pub fn repr(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

fn write(value: &Value, indent: Option<usize>, depth: usize) -> String {
    let (open, close, sep) = match indent {
        Some(n) => (format!("\n{}", " ".repeat(n * (depth + 1))), format!("\n{}", " ".repeat(n * depth)), ","),
        None => (String::new(), String::new(), ", "),
    };
    let joiner = format!("{sep}{open}");
    match value {
        Value::Array(items) if !items.is_empty() => {
            let inner: Vec<String> = items.iter().map(|v| write(v, indent, depth + 1)).collect();
            format!("[{open}{}{close}]", inner.join(&joiner))
        }
        Value::Object(map) if !map.is_empty() => {
            let inner: Vec<String> =
                map.iter().map(|(k, v)| format!("{}: {}", Value::from(k.as_str()), write(v, indent, depth + 1))).collect();
            format!("{{{open}{}{close}}}", inner.join(&joiner))
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn writes_like_python() {
        let value = json!({"b": [1, 2.5, null], "a": "علي \"x\"\n", "c": {}, "d": 1.0});
        assert_eq!(dumps(&value), r#"{"a": "علي \"x\"\n", "b": [1, 2.5, null], "c": {}, "d": 1.0}"#);
        assert_eq!(dumps_indented(&json!({"a": [1]}), 1), "{\n \"a\": [\n  1\n ]\n}");
    }
}
