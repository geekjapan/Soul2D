//! The JSON Lines host: one session request per input line, one response per output line.

use crate::Session;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// Serves `session` until the input ends or the output closes.
pub fn serve(session: &mut Session, input: impl BufRead, mut output: impl Write) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let response = answer(session, &line);
        if writeln!(output, "{response}").and_then(|()| output.flush()).is_err() {
            break;
        }
    }
}

/// The response to one line.
pub fn answer(session: &mut Session, line: &str) -> Value {
    match serde_json::from_str::<Value>(line) {
        Ok(request) => session.handle_request(&request),
        Err(error) => json!({
            "succeeded": false,
            "status": "error",
            "message": format!("invalid JSON: {error}"),
            "result": null,
        }),
    }
}
