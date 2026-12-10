//! Forgiving accessors over untyped JSON.
//!
//! The payloads we read belong to another program and change between its
//! versions. These helpers return `None` for anything missing or oddly typed,
//! and accept the harmless variations (a number sent as a string, an integer
//! sent as a float) so one surprising field never costs a whole record.

use serde_json::Value;

/// Follow a dotted path such as `context_window.used_percentage`.
pub fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(value, |current, key| current.as_object()?.get(key))
}

/// A non-empty string.
pub fn text(value: &Value, path: &str) -> Option<String> {
    let s = lookup(value, path)?.as_str()?.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// A finite number, given either as a JSON number or a numeric string.
pub fn float(value: &Value, path: &str) -> Option<f64> {
    let n = match lookup(value, path)? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    n.is_finite().then_some(n)
}

/// A non-negative whole number. Accepts `42`, `42.0` and `"42"`.
pub fn uint(value: &Value, path: &str) -> Option<u64> {
    if let Some(n) = lookup(value, path)?.as_u64() {
        return Some(n);
    }
    let n = float(value, path)?;
    (n >= 0.0 && n.fract() == 0.0 && n <= u64::MAX as f64).then_some(n as u64)
}

/// A JSON `true` or `false`. Anything else, a string `"true"` included,
/// is not known.
pub fn boolean(value: &Value, path: &str) -> Option<bool> {
    lookup(value, path)?.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lookup_follows_nested_objects_only() {
        let v = json!({"a": {"b": {"c": 1}}, "list": [1, 2]});
        assert_eq!(lookup(&v, "a.b.c"), Some(&json!(1)));
        assert_eq!(lookup(&v, "a.x.c"), None);
        assert_eq!(lookup(&v, "list.0"), None);
    }

    #[test]
    fn text_rejects_empty_and_non_strings() {
        let v = json!({"name": " demo ", "blank": "  ", "num": 7});
        assert_eq!(text(&v, "name").as_deref(), Some("demo"));
        assert_eq!(text(&v, "blank"), None);
        assert_eq!(text(&v, "num"), None);
        assert_eq!(text(&v, "missing"), None);
    }

    #[test]
    fn numbers_accept_harmless_variations() {
        let v = json!({"int": 42, "float": 42.0, "string": "42", "frac": 41.5,
                       "neg": -1, "word": "many", "flag": true});
        assert_eq!(uint(&v, "int"), Some(42));
        assert_eq!(uint(&v, "float"), Some(42));
        assert_eq!(uint(&v, "string"), Some(42));
        assert_eq!(uint(&v, "frac"), None);
        assert_eq!(uint(&v, "neg"), None);
        assert_eq!(uint(&v, "word"), None);
        assert_eq!(uint(&v, "flag"), None);
        assert_eq!(float(&v, "frac"), Some(41.5));
        assert_eq!(float(&v, "string"), Some(42.0));
        assert_eq!(float(&v, "word"), None);
    }

    #[test]
    fn booleans_are_only_true_and_false() {
        let v = json!({"on": true, "off": false, "word": "true", "num": 1, "null": null});
        assert_eq!(boolean(&v, "on"), Some(true));
        assert_eq!(boolean(&v, "off"), Some(false));
        assert_eq!(boolean(&v, "word"), None);
        assert_eq!(boolean(&v, "num"), None);
        assert_eq!(boolean(&v, "null"), None);
        assert_eq!(boolean(&v, "missing"), None);
    }
}
