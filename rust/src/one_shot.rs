//! `soul2d-core convert|render|export|validate`: one job on a fresh session, then exit.

use crate::Session;
use serde_json::Value;
use std::io::Write;

pub const COMMANDS: [&str; 4] = ["convert", "render", "export", "validate"];

/// Why a job did not finish, and with it the exit status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Exit 2.
    Usage(String),
    /// Exit 1.
    Refused(String),
}

/// Runs `args`, whose first word is one of [`COMMANDS`]. The result goes to stdout, `progress` is stderr.
pub fn run(_session: &mut Session, args: &[String], _progress: &mut dyn Write) -> Result<Value, Failure> {
    match args.first().map(String::as_str) {
        // Part B5 replaces this.
        Some(command) if COMMANDS.contains(&command) => Err(Failure::Refused(format!("{command} is not implemented"))),
        _ => Err(Failure::Usage(format!("expected one of {}", COMMANDS.join(", ")))),
    }
}
