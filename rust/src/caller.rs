//! Who sent the request a [`Session`] is running, and how much of the answer they want.

use crate::Session;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The MCP versions the hosts speak, oldest first (`initialize` is answered from it, and the front refuses others).
pub const PROTOCOLS: [&str; 4] = ["2024-11-05", "2025-03-26", MODERN_PROTOCOL, "2025-11-25"];
/// First protocol version whose callers get brief replies and annotated tools. Versions are dates, so they order as text.
const MODERN_PROTOCOL: &str = "2025-06-18";
const MAX_CLIENT_CHARS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Library,
    Jsonl,
    Mcp,
    Api,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyMode {
    Full,
    Brief,
}

/// The tools `tools/list` names; every other tool stays callable by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolProfile {
    All,
    Core,
}

/// Set by the thread that sees the cancellation, read by the thread that runs the call.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug)]
pub struct Caller {
    pub surface: Surface,
    /// Protocol 2025-06-18 or later, or `Surface::Api`.
    pub modern: bool,
    pub reply: ReplyMode,
    /// `clientInfo.name` or the User-Agent product; empty when unknown.
    pub client: String,
    pub tools: ToolProfile,
    /// False in the editor.
    pub headless: bool,
    pub cancel: CancelToken,
}

impl Default for Caller {
    fn default() -> Self {
        Self {
            surface: Surface::Library,
            modern: false,
            reply: ReplyMode::Full,
            client: String::new(),
            tools: ToolProfile::All,
            headless: true,
            cancel: CancelToken::default(),
        }
    }
}

impl Caller {
    /// An MCP client. `protocol` is the version it negotiated or sent in `MCP-Protocol-Version`, `None` when it sent none.
    pub fn mcp(protocol: Option<&str>, client: &str) -> Self {
        let modern = protocol.is_some_and(|version| version >= MODERN_PROTOCOL);
        Self {
            surface: Surface::Mcp,
            modern,
            reply: if modern { ReplyMode::Brief } else { ReplyMode::Full },
            client: client_name(client),
            ..Self::default()
        }
    }

    /// A client of `POST /api/<tool>`.
    pub fn api(client: &str) -> Self {
        Self {
            surface: Surface::Api,
            modern: true,
            reply: ReplyMode::Brief,
            client: client_name(client),
            ..Self::default()
        }
    }
}

fn client_name(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_CLIENT_CHARS).collect()
}

/// Runs `run` with `caller` in the slot and puts the old one back, also when `run` panics.
pub(crate) fn scoped<T, R>(
    owner: &mut T,
    caller: Caller,
    slot: fn(&mut T) -> &mut Caller,
    run: impl FnOnce(&mut T) -> R,
) -> R {
    let previous = std::mem::replace(slot(owner), caller);
    let outcome = catch_unwind(AssertUnwindSafe(|| run(owner)));
    *slot(owner) = previous;
    outcome.unwrap_or_else(|panic| resume_unwind(panic))
}

impl Session {
    pub fn with_caller<R>(&mut self, caller: Caller, run: impl FnOnce(&mut Self) -> R) -> R {
        scoped(self, caller, |session| &mut session.caller, run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_caller_lasts_for_its_call_also_across_a_new_document_and_a_panic() {
        let mut session = Session::new();
        session.with_caller(Caller::api("agent"), |session| {
            assert_eq!(session.handle_request(&json!({"op": "new"}))["succeeded"], true);
            assert_eq!(session.caller.client, "agent");
        });
        assert_eq!(session.caller.surface, Surface::Library);
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            session.with_caller(Caller::api("agent"), |_| panic!("the call failed"));
        }));
        assert!(panicked.is_err());
        assert_eq!(session.caller.client, "");
    }

    #[test]
    fn the_protocol_version_decides_how_much_a_client_gets() {
        for (protocol, modern) in [(None, false), (Some("2024-11-05"), false), (Some("2025-03-26"), false),
            (Some("2025-06-18"), true), (Some("2025-11-25"), true)] {
            let caller = Caller::mcp(protocol, "a\u{7}b");
            assert_eq!((caller.modern, caller.reply == ReplyMode::Brief), (modern, modern), "{protocol:?}");
            assert_eq!(caller.client, "ab");
        }
        assert_eq!(Caller::api(&"x".repeat(100)).client.len(), MAX_CLIENT_CHARS);
    }
}
