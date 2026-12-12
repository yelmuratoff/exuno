//! The engine behind `exuno task`: what a command returns and where it runs.

use std::io::Write;
use std::path::Path;

pub mod bundle;
pub mod checkpoint;
mod child;
pub mod clock;
pub mod fingerprint;
pub mod hook;
pub mod host;
pub mod lifecycle;
pub mod phase;
pub mod plan;
pub mod publication;
pub mod push;
pub mod resume;
pub mod runner;
pub mod shell;
pub mod state;
pub mod supervised;
pub mod transcript;
pub mod verify;

pub const API_VERSION: &str = "exuno-task/v1";

/// One warning line; a failed write is ignored.
pub(crate) fn warn(to: &mut dyn Write, line: &str) {
    let _ = writeln!(to, "{line}");
}

/// The result of a command: a payload for `--json` and its text rendering.
pub struct Output {
    pub kind: &'static str,
    pub data: serde_json::Value,
    pub text: String,
    pub code: u8,
}

/// Where a command runs, the bundle named on the command line, and where its warnings go.
pub struct Call<'a> {
    pub cwd: &'a Path,
    pub bundle: Option<&'a Path>,
    pub warn: &'a mut dyn Write,
}
