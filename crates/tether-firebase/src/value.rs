use serde_json::{json, Value};

pub fn string_val(s: &str) -> Value {
    json!({ "stringValue": s })
}

pub fn bool_val(b: bool) -> Value {
    json!({ "booleanValue": b })
}

pub fn int_val(i: i64) -> Value {
    json!({ "integerValue": i.to_string() })
}

pub fn timestamp_now() -> Value {
    let now = chrono::Utc::now().to_rfc3339();
    json!({ "timestampValue": now })
}

pub fn array_val(values: Vec<Value>) -> Value {
    json!({ "arrayValue": { "values": values } })
}

pub fn map_val(fields: serde_json::Map<String, Value>) -> Value {
    json!({ "mapValue": { "fields": fields } })
}

pub fn extract_string(val: &Value) -> Option<String> {
    val.get("stringValue")?.as_str().map(|s| s.to_string())
}

pub fn extract_bool(val: &Value) -> Option<bool> {
    val.get("booleanValue")?.as_bool()
}

pub fn extract_int(val: &Value) -> Option<i64> {
    val.get("integerValue")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<i64>().ok())
}
