//! `~` in an MCP source, spelled out for a config home: the tools start a
//! server's `command` without a shell, so a `~/` path there names no file.

use serde_json::Value;

/// `source` with every string value that is `~` or starts with `~/` rewritten
/// under `home`, or `None` when `source` is not JSON or holds no such value.
pub fn expand(source: &[u8], home: &str) -> Option<Vec<u8>> {
    let mut doc: Value = serde_json::from_slice(source).ok()?;
    let prefix = home.trim_end_matches('/');
    let bare = if prefix.is_empty() { home } else { prefix };
    if !expand_value(&mut doc, prefix, bare) {
        return None;
    }
    let mut out = serde_json::to_vec_pretty(&doc).expect("JSON value serializes");
    out.push(b'\n');
    Some(out)
}

fn expand_value(value: &mut Value, prefix: &str, bare: &str) -> bool {
    match value {
        Value::String(text) => {
            let Some(rest) = text
                .strip_prefix('~')
                .filter(|rest| rest.is_empty() || rest.starts_with('/'))
            else {
                return false;
            };
            *text = if rest.is_empty() {
                bare.to_string()
            } else {
                format!("{prefix}{rest}")
            };
            true
        }
        Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
            expand_value(item, prefix, bare) | changed
        }),
        Value::Object(fields) => fields.values_mut().fold(false, |changed, field| {
            expand_value(field, prefix, bare) | changed
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn expanded(source: Value, home: &str) -> Option<Value> {
        expand(&serde_json::to_vec(&source).unwrap(), home)
            .map(|out| serde_json::from_slice(&out).unwrap())
    }

    #[test]
    fn spells_out_a_leading_tilde_in_every_server_value() {
        let source = json!({"mcpServers": {"fred": {
            "command": "~/.ai/scripts/env.sh",
            "args": ["fred-key", "~/.local/share/fred/index.js"],
            "env": {"ADB": "~/Library/adb", "ROOT": "~"},
            "headersHelper": "~/.ai/scripts/headers.sh X=key"
        }}});
        assert_eq!(
            expanded(source, "/Users/me"),
            Some(json!({"mcpServers": {"fred": {
                "command": "/Users/me/.ai/scripts/env.sh",
                "args": ["fred-key", "/Users/me/.local/share/fred/index.js"],
                "env": {"ADB": "/Users/me/Library/adb", "ROOT": "/Users/me"},
                "headersHelper": "/Users/me/.ai/scripts/headers.sh X=key"
            }}}))
        );
    }

    #[test]
    fn leaves_a_tilde_that_is_not_a_leading_home_path() {
        let source = json!({"mcpServers": {"s": {
            "command": "srv",
            "args": ["--dir=~/x", "~other/y", "~x", "a~/b"],
            "url": "https://example.com/~/mcp"
        }}});
        assert_eq!(expanded(source, "/Users/me"), None);
    }

    #[test]
    fn keeps_object_keys_and_non_string_values() {
        let source = json!({"mcpServers": {"~/name": {
            "command": "~/bin/srv",
            "enabled": false,
            "timeout": 900
        }}});
        assert_eq!(
            expanded(source, "/Users/me/"),
            Some(json!({"mcpServers": {"~/name": {
                "command": "/Users/me/bin/srv",
                "enabled": false,
                "timeout": 900
            }}}))
        );
    }

    #[test]
    fn keeps_the_root_when_home_is_the_filesystem_root() {
        let source = json!({"mcpServers": {"s": {"command": "~/bin/srv", "env": {"ROOT": "~"}}}});
        assert_eq!(
            expanded(source, "/"),
            Some(json!({"mcpServers": {"s": {"command": "/bin/srv", "env": {"ROOT": "/"}}}}))
        );
    }

    #[test]
    fn passes_over_a_source_that_is_not_json() {
        assert_eq!(
            expand(b"[mcp_servers.s]\ncommand = \"~/bin/srv\"\n", "/Users/me"),
            None
        );
    }
}
