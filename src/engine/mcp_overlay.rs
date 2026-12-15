//! `.ai/src/tools/<tool>/mcp.overlay.json`: a JSON Merge Patch (RFC 7396)
//! that sync applies over the tool's resolved MCP source, so one tool can add,
//! change, or drop servers without copying the shared `mcp.json`.

use serde_json::{Map, Value};

pub const FILE: &str = "mcp.overlay.json";

/// The MCP source `base` with `patch` merged in; an empty `base` reads as `{}`.
pub fn apply(base: &[u8], patch: &[u8]) -> Result<Vec<u8>, String> {
    let mut doc = if base.iter().all(u8::is_ascii_whitespace) {
        Value::Object(Map::new())
    } else {
        serde_json::from_slice(base).map_err(|e| format!("the MCP source is not JSON: {e}"))?
    };
    let patch: Value = serde_json::from_slice(patch).map_err(|e| format!("it is not JSON: {e}"))?;
    if !patch.is_object() {
        return Err("it is not a JSON object".to_string());
    }
    if !doc.is_object() {
        return Err("the MCP source is not a JSON object".to_string());
    }
    merge(&mut doc, patch);
    let mut out = serde_json::to_vec_pretty(&doc).expect("JSON value serializes");
    out.push(b'\n');
    Ok(out)
}

fn merge(target: &mut Value, patch: Value) {
    let Value::Object(fields) = patch else {
        *target = patch;
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(into) = target else {
        unreachable!("target was just made an object")
    };
    for (key, value) in fields {
        if value.is_null() {
            into.remove(&key);
        } else {
            merge(into.entry(key).or_insert(Value::Null), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn applied(base: Value, patch: Value) -> Value {
        let out = apply(
            &serde_json::to_vec(&base).unwrap(),
            &serde_json::to_vec(&patch).unwrap(),
        )
        .unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    #[test]
    fn follows_the_rfc_7396_examples() {
        assert_eq!(
            applied(json!({"a": "b"}), json!({"a": "c"})),
            json!({"a": "c"})
        );
        assert_eq!(
            applied(json!({"a": "b"}), json!({"b": "c"})),
            json!({"a": "b", "b": "c"})
        );
        assert_eq!(applied(json!({"a": "b"}), json!({"a": null})), json!({}));
        assert_eq!(
            applied(json!({"a": "b", "b": "c"}), json!({"a": null})),
            json!({"b": "c"})
        );
        assert_eq!(
            applied(json!({"a": ["b"]}), json!({"a": "c"})),
            json!({"a": "c"})
        );
        assert_eq!(
            applied(json!({"a": "c"}), json!({"a": ["b"]})),
            json!({"a": ["b"]})
        );
        assert_eq!(
            applied(
                json!({"a": {"b": "c"}}),
                json!({"a": {"b": "d", "c": null}})
            ),
            json!({"a": {"b": "d"}})
        );
        assert_eq!(
            applied(json!({"a": [{"b": "c"}]}), json!({"a": [1]})),
            json!({"a": [1]})
        );
        assert_eq!(
            applied(json!({"e": null}), json!({"a": 1})),
            json!({"e": null, "a": 1})
        );
        assert_eq!(
            applied(json!({"a": "foo"}), json!({"a": {"bb": {"ccc": null}}})),
            json!({"a": {"bb": {}}})
        );
    }

    #[test]
    fn merges_a_server_field_by_field() {
        assert_eq!(
            applied(
                json!({"mcpServers": {"hound": {"type": "http", "url": "u"}, "old": {"command": "o"}}}),
                json!({"mcpServers": {"hound": {"disabled_tools": ["version"]}, "old": null, "new": {"command": "n"}}}),
            ),
            json!({"mcpServers": {
                "hound": {"type": "http", "url": "u", "disabled_tools": ["version"]},
                "new": {"command": "n"}
            }})
        );
    }

    #[test]
    fn an_empty_source_takes_the_patch_whole() {
        let out = apply(b"", br#"{"mcpServers":{"a":{"command":"a"}}}"#).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&out).unwrap(),
            json!({"mcpServers": {"a": {"command": "a"}}})
        );
    }

    #[test]
    fn refuses_a_patch_that_is_not_a_json_object() {
        assert!(
            apply(b"{}", b"{ not json")
                .unwrap_err()
                .starts_with("it is not JSON")
        );
        assert_eq!(apply(b"{}", b"[1]").unwrap_err(), "it is not a JSON object");
        assert_eq!(
            apply(b"[]", b"{}").unwrap_err(),
            "the MCP source is not a JSON object"
        );
    }
}
