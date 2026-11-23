use serde_json::Value;

fn bounded(value: &Value, depth: usize, count: &mut usize) -> bool {
    *count += 1;
    if depth > 32 || *count > 4096 {
        return false;
    }
    match value {
        Value::Array(values) => values.iter().all(|v| bounded(v, depth + 1, count)),
        Value::Object(values) => values.iter().all(|(k, v)| {
            !matches!(k.as_str(), "__proto__" | "prototype" | "constructor")
                && bounded(v, depth + 1, count)
        }),
        _ => true,
    }
}
pub(crate) fn valid_json(value: &Value) -> bool {
    bounded(value, 0, &mut 0)
        && serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= 64 * 1024)
}
