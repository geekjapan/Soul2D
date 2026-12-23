//! The threaded HTTP front of the core and the editor. A connection thread parses, authenticates and answers what
//! needs no session; the rest reaches the thread that owns the session as an [`Incoming`].

use crate::caller::{Caller, CancelToken};
use crate::events::EventHub;
use crate::host_registry::HostKind;
use crate::mcp_http::RpcReply;
use crate::mcp_listener::Auth;
use crate::studio_host::StudioLink;
use serde_json::Value;
use std::net::SocketAddr;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;

/// One JSON-RPC message for the owner of the session. `/api/<tool>` arrives as the `tools/call` it stands for.
pub struct Incoming {
    pub message: Value,
    pub caller: Caller,
    pub reply: ReplyHandle,
}

/// The way back to the client. Dropping it unanswered makes the front answer `internal_error`.
pub struct ReplyHandle {
    sender: SyncSender<RpcReply>,
    cancel: CancelToken,
}

impl ReplyHandle {
    /// A handle and the end its transport waits on. `cancel` is the token of the call's [`Caller`].
    pub fn channel(cancel: CancelToken) -> (Self, Receiver<RpcReply>) {
        let (sender, receiver) = sync_channel(1);
        (Self { sender, cancel }, receiver)
    }

    /// Never blocks. `RpcReply::tracked` reports the delivery to its own receipt, and a client that is gone drops
    /// the reply together with that receipt.
    pub fn send(self, reply: RpcReply) {
        let _ = self.sender.try_send(reply);
    }

    /// The client went away or cancelled the call.
    pub fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

pub struct FrontOptions {
    pub host: String,
    pub port: u16,
    pub auth: Auth,
    pub kind: HostKind,
    pub events: Arc<EventHub>,
    /// The tools a caller is shown, for `GET /api` and `/openapi.json`.
    pub tools: Arc<dyn Fn(&Caller) -> Vec<Value> + Send + Sync>,
    /// Where `studio_*` calls go from the connection thread. `None` queues them for the owner, which the endpoint
    /// of the built-in coding agent needs: its calls wait for approval there.
    pub studio: Option<Arc<StudioLink>>,
}

/// A listening front. Dropping it closes the listener.
pub struct Front {
    url: String,
    address: SocketAddr,
    requests: Receiver<Incoming>,
}

impl Front {
    /// `wake` runs after each queued request and after the delivery of a tracked reply. The front writes no token or
    /// host file; a host that wants to be found does, with [`Front::address`].
    pub fn start(_options: FrontOptions, _wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        // Part B1 replaces this.
        Err("the threaded HTTP front is not implemented".into())
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The bound address, for `mcp_http::write_token_file` and `HostRecord::new`.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn requests(&self) -> &Receiver<Incoming> {
        &self.requests
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reply_reaches_its_transport_and_a_dropped_handle_is_noticed() {
        let cancel = CancelToken::default();
        let (reply, waiting) = ReplyHandle::channel(cancel.clone());
        assert!(!reply.cancelled());
        cancel.cancel();
        assert!(reply.cancelled());
        reply.send(RpcReply::plain(Some(json!({"id": 1}))));
        assert_eq!(waiting.recv().unwrap().into_message(), Some(json!({"id": 1})));
        let (reply, waiting) = ReplyHandle::channel(cancel);
        drop(reply);
        assert!(waiting.recv().is_err());
    }
}
