//! The context size a host transcript last recorded, read from its tail.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::{Value, json};

use super::Output;
use crate::error::Error;
use crate::paths::DiskText;

pub const TAIL_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Claude,
    Codex,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Claude => "claude",
            Format::Codex => "codex",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub tokens: u64,
    pub format: Format,
}

fn tail(path: &Path) -> Result<Vec<u8>, Error> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(Error::TaskUsage(format!(
                "transcript {} does not exist",
                path.disk_text()
            )));
        }
        Err(err) => return Err(Error::task_internal(err)),
    };
    let len = file.metadata().map_err(Error::task_internal)?.len();
    let mut bytes = Vec::new();
    if len > TAIL_BYTES {
        file.seek(SeekFrom::Start(len - TAIL_BYTES))
            .map_err(Error::task_internal)?;
        file.read_to_end(&mut bytes).map_err(Error::task_internal)?;
        let skip = bytes
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |at| at + 1);
        bytes.drain(..skip);
    } else {
        file.read_to_end(&mut bytes).map_err(Error::task_internal)?;
    }
    Ok(bytes)
}

fn count(usage: &Value, key: &str) -> u64 {
    usage.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn claude_tokens(line: &Value) -> Option<u64> {
    if line.get("type")?.as_str()? != "assistant" {
        return None;
    }
    if line.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let usage = line.get("message")?.get("usage")?;
    if !usage.is_object() {
        return None;
    }
    Some(
        count(usage, "input_tokens")
            + count(usage, "cache_creation_input_tokens")
            + count(usage, "cache_read_input_tokens"),
    )
}

fn codex_tokens(line: &Value) -> Option<u64> {
    if line.get("type")?.as_str()? != "event_msg" {
        return None;
    }
    let payload = line.get("payload")?;
    if payload.get("type")?.as_str()? != "token_count" {
        return None;
    }
    let info = payload.get("info")?;
    if !info.is_object() {
        return None;
    }
    info.get("last_token_usage")?.get("input_tokens")?.as_u64()
}

fn line_usage(line: &[u8]) -> Option<Usage> {
    let value: Value = serde_json::from_slice(line).ok()?;
    if let Some(tokens) = claude_tokens(&value) {
        return (tokens > 0).then_some(Usage {
            tokens,
            format: Format::Claude,
        });
    }
    codex_tokens(&value)
        .filter(|&tokens| tokens > 0)
        .map(|tokens| Usage {
            tokens,
            format: Format::Codex,
        })
}

/// The context size recorded by the last usage line within the final 512 KiB of
/// the transcript, or `None` when that window holds none. Reads token counts
/// only; a line that does not parse is skipped.
pub fn context_usage(path: &Path) -> Result<Option<Usage>, Error> {
    let bytes = tail(path)?;
    Ok(bytes.split(|&b| b == b'\n').rev().find_map(line_usage))
}

/// Prints the context size of the transcript at `path` as a bare integer, or
/// nothing when it holds no usage line.
pub fn command(path: &Path) -> Result<Output, Error> {
    let usage = context_usage(path)?;
    Ok(Output {
        kind: "context-usage",
        data: usage.map_or(
            Value::Null,
            |usage| json!({ "tokens": usage.tokens, "format": usage.format.as_str() }),
        ),
        text: usage.map_or_else(String::new, |usage| usage.tokens.to_string()),
        code: 0,
    })
}
