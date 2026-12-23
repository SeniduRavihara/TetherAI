//! Converts between plain JSON and Firestore's typed values.
use serde_json::{json, Map, Value};

const TIMESTAMPS: [&str; 6] = [
    "createdAt",
    "startedAt",
    "finishedAt",
    "decidedAt",
    "lastSeen",
    "ts",
];

pub fn encode(value: &Value) -> Value {
    match value {
        Value::Null => json!({ "nullValue": null }),
        Value::Bool(b) => json!({ "booleanValue": b }),
        Value::Number(n) if n.is_f64() => json!({ "doubleValue": n }),
        Value::Number(n) => json!({ "integerValue": n.to_string() }),
        Value::String(s) => json!({ "stringValue": s }),
        Value::Array(items) => {
            json!({ "arrayValue": { "values": items.iter().map(encode).collect::<Vec<_>>() } })
        }
        Value::Object(map) => json!({ "mapValue": { "fields": encode_fields(map) } }),
    }
}

pub fn encode_fields(map: &Map<String, Value>) -> Value {
    map.iter()
        .map(|(key, value)| {
            let encoded = match value {
                Value::String(s) if TIMESTAMPS.contains(&key.as_str()) => {
                    json!({ "timestampValue": s })
                }
                other => encode(other),
            };
            (key.clone(), encoded)
        })
        .collect::<Map<_, _>>()
        .into()
}

pub fn decode(value: &Value) -> Value {
    let Some((kind, inner)) = value.as_object().and_then(|o| o.iter().next()) else {
        return Value::Null;
    };
    match kind.as_str() {
        "integerValue" => inner
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .map_or(Value::Null, Value::from),
        "arrayValue" => inner["values"]
            .as_array()
            .map(|items| items.iter().map(decode).collect::<Vec<_>>())
            .unwrap_or_default()
            .into(),
        "mapValue" => decode_fields(&inner["fields"]),
        "nullValue" => Value::Null,
        _ => inner.clone(),
    }
}

pub fn decode_fields(fields: &Value) -> Value {
    fields
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), decode(value)))
        .collect::<Map<_, _>>()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_a_round_trip() {
        let plain = json!({
            "prompt": "සිංහල", "turn": 2, "ok": true, "createdAt": "2026-01-01T00:00:00Z",
            "options": { "tags": ["a", 1], "none": null, "ratio": 0.5 }
        });
        let encoded = encode_fields(plain.as_object().unwrap());
        assert_eq!(
            encoded["createdAt"]["timestampValue"],
            "2026-01-01T00:00:00Z"
        );
        assert_eq!(encoded["turn"]["integerValue"], "2");
        assert_eq!(decode_fields(&encoded), plain);
    }
}
