//! The engine behind `exuno task`: what a command returns and where it runs.

use std::io::Write;
use std::path::Path;

pub mod clock;
pub mod phase;
pub mod plan;
pub mod state;
pub mod transcript;

pub const API_VERSION: &str = "exuno-task/v1";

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
