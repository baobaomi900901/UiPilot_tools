//! Offline validation of the pinned g0-candidate-1 projection. No remote refs.
use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::{Map, Number, Value};
use std::sync::OnceLock;

pub const FRAME_LIMIT: usize = 2 * 1024 * 1024;
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Strict;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("strict JSON")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Strict, E> {
                Number::from_f64(v)
                    .map(|n| Strict(n.into()))
                    .ok_or_else(|| E::custom("nonfinite"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_none<E: de::Error>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                let mut values = Vec::new();
                while let Some(Strict(v)) = a.next_element()? {
                    values.push(v)
                }
                Ok(Strict(values.into()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                let mut values = Map::new();
                while let Some(k) = a.next_key::<String>()? {
                    if values.contains_key(&k) {
                        return Err(de::Error::custom("duplicate key"));
                    }
                    values.insert(k, a.next_value::<Strict>()?.0);
                }
                Ok(Strict(values.into()))
            }
        }
        d.deserialize_any(V)
    }
}

pub fn parse(raw: &[u8]) -> Result<Value, String> {
    if raw.len() > FRAME_LIMIT || std::str::from_utf8(raw).is_err() {
        return Err("invalid UTF-8/frame limit".into());
    }
    let mut normalized = raw.to_vec();
    let mut i = 0;
    let mut quoted = false;
    let mut escape = false;
    while i < raw.len() {
        let b = raw[i];
        if quoted {
            if escape {
                escape = false
            } else if b == b'\\' {
                escape = true
            } else if b == b'"' {
                quoted = false
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            quoted = true;
            i += 1;
            continue;
        }
        if b == b'-' || b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < raw.len() && b"0123456789.eE+-".contains(&raw[i]) {
                i += 1
            }
            let token = std::str::from_utf8(&raw[start..i]).unwrap();
            if token == "-0" {
                normalized[start] = b' ';
            }
            if token.len() > 128 {
                return Err("number token limit".into());
            }
            if let Some((_, exponent)) = token.split_once(['e', 'E']) {
                let e = exponent.parse::<i32>().map_err(|_| "invalid exponent")?;
                if !(-400..=400).contains(&e) {
                    return Err("exponent limit".into());
                }
            }
        } else {
            i += 1
        }
    }
    let mut d = serde_json::Deserializer::from_slice(&normalized);
    let value = Strict::deserialize(&mut d).map_err(|_| "invalid JSON")?.0;
    d.end().map_err(|_| "trailing data")?;
    fn depth(v: &Value, n: usize) -> bool {
        n <= 64
            && match v {
                Value::Object(m) => m.values().all(|v| depth(v, n + 1)),
                Value::Array(a) => a.iter().all(|v| depth(v, n + 1)),
                _ => true,
            }
    }
    if !depth(&value, 0) {
        return Err("depth limit".into());
    }
    Ok(value)
}
fn schema() -> &'static Value {
    static S: OnceLock<Value> = OnceLock::new();
    S.get_or_init(|| {
        serde_json::from_slice(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/screenshot.schema.json"
        )))
        .unwrap()
    })
}
fn conforms(s: &Value, v: &Value) -> bool {
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        return r.starts_with("#/$defs/")
            && schema().pointer(&r[1..]).is_some_and(|s| conforms(s, v));
    }
    if let Some(a) = s.get("oneOf").and_then(Value::as_array) {
        return a.iter().filter(|s| conforms(s, v)).count() == 1;
    }
    if let Some(a) = s.get("anyOf").and_then(Value::as_array) {
        return a.iter().any(|s| conforms(s, v));
    }
    if s.get("const").is_some_and(|c| c != v) {
        return false;
    }
    if s.get("enum")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.contains(v))
    {
        return false;
    }
    if let Some(t) = s.get("type").and_then(Value::as_str) {
        if !match t {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "boolean" => v.is_boolean(),
            "null" => v.is_null(),
            "integer" => v.as_number().is_some_and(|n| n.is_i64() || n.is_u64()),
            "number" => v.as_f64().is_some_and(f64::is_finite),
            _ => false,
        } {
            return false;
        }
    }
    if s.get("x-integerLiteral") == Some(&Value::Bool(true))
        && !v.as_number().is_some_and(|n| n.is_i64() || n.is_u64())
    {
        return false;
    }
    if let Some(n) = v.as_f64() {
        for key in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
            if let Some(b) = s.get(key).and_then(Value::as_f64) {
                let ok = match key {
                    "minimum" => n >= b,
                    "maximum" => n <= b,
                    "exclusiveMinimum" => n > b,
                    _ => n < b,
                };
                if !ok {
                    return false;
                }
            }
        }
    }
    if let Some(t) = v.as_str() {
        let n = t.chars().count() as u64;
        if s.get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|b| n < b)
            || s.get("maxLength")
                .and_then(Value::as_u64)
                .is_some_and(|b| n > b)
            || s.get("x-maxUtf8Bytes")
                .and_then(Value::as_u64)
                .is_some_and(|b| t.len() as u64 > b)
        {
            return false;
        }
    }
    if let Some(a) = v.as_array() {
        if s.get("maxItems")
            .and_then(Value::as_u64)
            .is_some_and(|n| a.len() as u64 > n)
        {
            return false;
        }
        if s.get("uniqueItems") == Some(&Value::Bool(true))
            && a.iter().enumerate().any(|(i, v)| a[..i].contains(v))
        {
            return false;
        }
        if let Some(items) = s.get("items") {
            if !a.iter().all(|v| conforms(items, v)) {
                return false;
            }
        }
    }
    if let Some(m) = v.as_object() {
        if s.get("required")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|k| !m.contains_key(k.as_str().unwrap())))
        {
            return false;
        }
        if let Some(properties) = s.get("properties").and_then(Value::as_object) {
            for (k, v) in m {
                match properties.get(k) {
                    Some(s) => {
                        if !conforms(s, v) {
                            return false;
                        }
                    }
                    None => {
                        if s.get("additionalProperties") == Some(&Value::Bool(false)) {
                            return false;
                        }
                    }
                }
            }
        }
    }
    true
}
pub fn validate(definition: &str, raw: &[u8]) -> Result<Value, String> {
    let v = parse(raw)?;
    let s = schema()["$defs"]
        .get(definition)
        .ok_or("unknown definition")?;
    if !conforms(s, &v) {
        return Err("candidate contract rejected".into());
    }
    if definition == "windows_response" && serde_json::to_vec(&v["result"]).unwrap().len() > 262144
    {
        return Err("directory byte limit".into());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_upstream_positive_and_negative_samples_use_the_consumer_validator() {
        let samples: Value =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json")))
                .unwrap();
        assert_eq!(samples["examples"].as_array().unwrap().len(), 42);
        for s in samples["examples"].as_array().unwrap() {
            validate(
                s["definition"].as_str().unwrap(),
                &serde_json::to_vec(&s["value"]).unwrap(),
            )
            .unwrap_or_else(|e| panic!("{}: {e}", s["case_id"]));
        }
        let negatives: Value = serde_json::from_slice(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/negative-examples.json"
        )))
        .unwrap();
        assert!(!negatives["examples"].as_array().unwrap().is_empty());
        for s in negatives["examples"].as_array().unwrap() {
            if s["reject_at"] == "semantic" { continue; }
            assert!(
                validate(
                    s["definition"].as_str().unwrap(),
                    &serde_json::to_vec(&s["value"]).unwrap()
                )
                .is_err(),
                "{}",
                s["case_id"]
            )
        }
    }
    #[test]
    fn lexical_boundaries_and_feature_revision_are_strict() {
        for raw in [
            b"{\"a\":1,\"a\":2}".as_slice(),
            b"{\"a\":1e999}",
            b"{\"a\":1e-401}",
            b"{\"a\":NaN}",
            b"\xff",
            b"\xff\xfe{\x00}",
        ] {
            assert!(parse(raw).is_err())
        }
        assert!(validate("windows_request", br#"{"jsonrpc":"2.0","id":-0,"method":"screenshot.windows","params":{"session_id":"s","generation":1,"expected_contract_revision":"g0-candidate-2","expected_domain_id":"axwindow_rooted_v1","expected_association_policy":"reject_if_exclusions_v1"}}"#).is_ok());
        assert!(parse(format!("{{\"n\":0.{}1}}", "0".repeat(129)).as_bytes()).is_err());
        let m: Value =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json")))
                .unwrap();
        let mut feature = m["examples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["definition"] == "ping_response")
            .unwrap()["value"]["result"]["features"]["screenshot_probe_v1"]
            .clone();
        feature["contract_revision"] = "wrong".into();
        assert!(validate("feature", &serde_json::to_vec(&feature).unwrap()).is_err());
        feature["contract_revision"] = "g0-candidate-1".into();
        feature["validation_stage"] = "accepted".into();
        assert!(validate("feature", &serde_json::to_vec(&feature).unwrap()).is_err());
    }
}
