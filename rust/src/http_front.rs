//! The threaded HTTP front of the core and the editor. A connection thread parses, authenticates and answers what
//! needs no session; the rest reaches the thread that owns the session as an [`Incoming`].

use crate::api_error::{classify, known_code, ApiError, ARGUMENTS_NOT_OBJECT};
use crate::caller::{Caller, CancelToken, ToolProfile, PROTOCOLS};
use crate::events::{EventHub, EVENT_TYPES};
use crate::host_registry::HostKind;
use crate::mcp_http::{self, check_bearer, check_names, is_loopback_host, reject, Reject, Request, RpcReply};
use crate::mcp_listener::{url_of, Auth, ENV_BEARER};
use crate::studio_host::{self, StudioLink};
use base64::Engine;
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const WAIT_TOOL: &str = "wait_for_change";
/// Requests that wait for the owner.
const QUEUE: usize = 256;
const MAX_STREAMS: usize = 16;
/// Connections over the limit that are told so. More than these are closed without a word.
const MAX_REFUSALS: usize = 16;
/// How often a thread that waits looks whether its client is still there.
const POLL: Duration = Duration::from_millis(250);
const DEFAULT_WAIT_MS: u64 = 10_000;
pub(crate) const MAX_WAIT_MS: u64 = 30_000;

#[derive(Clone, Copy)]
struct Limits {
    connections: usize,
    /// A request, from its first byte. A new connection has as long to send that byte.
    request: Duration,
    /// Between two requests of a connection.
    idle: Duration,
    write: Duration,
    /// A silent event stream sends a comment this often.
    comment: Duration,
}

const LIMITS: Limits = Limits {
    connections: 64,
    request: Duration::from_secs(10),
    idle: Duration::from_secs(60),
    write: Duration::from_secs(30),
    comment: Duration::from_secs(15),
};

/// One JSON-RPC message for the owner of the session. `/api/<tool>` arrives as the `tools/call` it stands for.
pub struct Incoming {
    pub message: Value,
    pub caller: Caller,
    pub reply: ReplyHandle,
}

/// The way back to the client. Dropping it unanswered makes the front answer `cancelled` for a cancelled call and
/// `internal_error` for another.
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

// ------------------------------------------------------------------------------------ shared with the stdio hosts

/// The reply to `message` that carries `error`: a failed tool result for a `tools/call`, else a JSON-RPC error.
pub fn refusal(message: &Value, error: &ApiError) -> Value {
    let id = &message["id"];
    if message["method"] == "tools/call" {
        return json!({"jsonrpc": "2.0", "id": id, "result": error.tool_result()});
    }
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": error.message,
        "data": {"code": error.code, "details": error.details}}})
}

fn cancelled() -> ApiError {
    ApiError::new("cancelled", "The call was cancelled")
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new("invalid_argument", message)
}

/// The calls in flight, so that `notifications/cancelled` finds the one it names.
#[derive(Default)]
pub struct Calls(Mutex<Vec<(Arc<()>, Value, CancelToken)>>);

/// Ends the entry in [`Calls`] when dropped.
pub struct OpenCall {
    calls: Arc<Calls>,
    ticket: Arc<()>,
}

impl Drop for OpenCall {
    fn drop(&mut self) {
        lock(&self.calls.0).retain(|(ticket, _, _)| !Arc::ptr_eq(ticket, &self.ticket));
    }
}

impl Calls {
    pub fn open(self: &Arc<Self>, id: &Value, cancel: &CancelToken) -> OpenCall {
        let ticket = Arc::new(());
        lock(&self.0).push((ticket.clone(), id.clone(), cancel.clone()));
        OpenCall { calls: self.clone(), ticket }
    }

    /// Handles a `notifications/cancelled`. HTTP clients that share a bearer can use the same id, so two matches
    /// cancel neither.
    pub fn cancel(&self, notification: &Value) {
        let wanted = &notification["params"]["requestId"];
        let calls = lock(&self.0);
        let mut named = calls.iter().filter(|(_, id, _)| !id.is_null() && id == wanted);
        if let (Some((_, _, cancel)), None) = (named.next(), named.next()) {
            cancel.cancel();
        }
    }

    pub fn cancel_all(&self) {
        lock(&self.0).iter().for_each(|(_, _, cancel)| cancel.cancel());
    }
}

/// Whether [`answer_aside`] answers `message`, so that a call that waits holds up neither the owner of the session
/// nor another client. Apply `mcp_discovery::canonical_call` first.
pub fn is_aside(message: &Value) -> bool {
    let id = &message["id"];
    let name = message["params"]["name"].as_str().unwrap_or_default();
    message["jsonrpc"] == "2.0"
        && message["method"] == "tools/call"
        && (id.is_null() || id.is_string() || id.is_i64() || id.is_u64())
        && (name == WAIT_TOOL || studio_host::route(name))
}

/// Answers a message that [`is_aside`] accepts, and blocks. `gone` is asked four times a second during a wait and
/// ends it. `client` is the name of who sent it. `None`: the message is for the owner, as a Studio call without a
/// `studio` is.
pub fn answer_aside(message: &Value, client: &str, events: &EventHub, studio: Option<&StudioLink>,
    gone: &dyn Fn() -> bool) -> Option<Value> {
    if !is_aside(message) {
        return None;
    }
    let params = &message["params"];
    let empty = json!({});
    let arguments = params.get("arguments").unwrap_or(&empty);
    let name = params["name"].as_str().unwrap_or_default();
    let result = if name == WAIT_TOOL {
        wait_for_change(events, arguments, gone)
            .map_or_else(|error| error.tool_result(), crate::mcp::tool_reply)
    } else {
        studio_host::forward(studio?, client, name, arguments, events.latest().and_then(|state| state.document()))
    };
    Some(json!({"jsonrpc": "2.0", "id": message["id"], "result": result}))
}

fn wait_for_change(events: &EventHub, arguments: &Value, gone: &dyn Fn() -> bool) -> Result<Value, ApiError> {
    if !arguments.is_object() {
        return Err(invalid(ARGUMENTS_NOT_OBJECT));
    }
    crate::mcp::declared_arguments(WAIT_TOOL, arguments)?;
    let since = match &arguments["sinceSeq"] {
        Value::Null => events.seq(),
        since => since.as_u64().ok_or_else(|| invalid("sinceSeq must be an unsigned integer"))?,
    };
    let types = match &arguments["types"] {
        Value::Null => Some(Vec::new()),
        types => types.as_array().and_then(|types| types.iter()
            .map(|kind| kind.as_str().filter(|kind| EVENT_TYPES.contains(kind)).map(str::to_owned))
            .collect()),
    }.ok_or_else(|| invalid(format!("types must be a list of {}", EVENT_TYPES.join(", "))))?;
    let timeout = match &arguments["timeoutMs"] {
        Value::Null => Some(DEFAULT_WAIT_MS),
        timeout => timeout.as_u64().filter(|timeout| *timeout <= MAX_WAIT_MS),
    }.ok_or_else(|| invalid(format!("timeoutMs must be an integer from 0 to {MAX_WAIT_MS}")))?;
    let deadline = Instant::now() + Duration::from_millis(timeout);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let found = events.wait(since, &types, left.min(POLL));
        if !found.timed_out || left <= POLL {
            return Ok(json!({"seq": found.seq, "events": found.events, "reset": found.reset, "timedOut": found.timed_out}));
        }
        if gone() {
            return Err(cancelled());
        }
    }
}

// ------------------------------------------------------------------------------------ the listener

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

/// A listening front. Dropping it closes the listener and every connection.
pub struct Front {
    url: String,
    address: SocketAddr,
    requests: Receiver<Incoming>,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl Front {
    /// `wake` runs after each queued request, four times a second until it is answered, and after the delivery of a
    /// tracked reply. The front writes no token or host file; a host that wants to be found does, with
    /// [`Front::address`].
    pub fn start(options: FrontOptions, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        Self::start_within(options, wake, LIMITS)
    }

    fn start_within(options: FrontOptions, wake: Arc<dyn Fn() + Send + Sync>, limits: Limits) -> Result<Self, String> {
        if options.auth.token().is_none() && !is_loopback_host(&options.host) {
            return Err(format!("refusing to serve {} without {ENV_BEARER}", options.host));
        }
        let listener = TcpListener::bind((options.host.as_str(), options.port))
            .map_err(|error| format!("cannot listen on {}:{}: {error}", options.host, options.port))?;
        let address = listener.local_addr().map_err(|error| format!("cannot read the listen address: {error}"))?;
        let (queue, requests) = sync_channel(QUEUE);
        let shared = Arc::new(Shared {
            base: format!("http://{address}"),
            options,
            wake,
            limits,
            queue,
            calls: Arc::default(),
            streams: AtomicUsize::new(0),
            connections: Mutex::default(),
            closing: AtomicBool::new(false),
        });
        let worker = shared.clone();
        let accept = thread::Builder::new().name("http-accept".into()).spawn(move || accept(&listener, &worker))
            .map_err(|error| format!("cannot start the HTTP listener: {error}"))?;
        Ok(Self { url: url_of(address), address, requests, shared, accept: Some(accept) })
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

impl Drop for Front {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::SeqCst);
        for stream in lock(&self.shared.connections).values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        // `accept` has no timeout: a connection of our own ends it.
        let mut own = self.address;
        if own.ip().is_unspecified() {
            own.set_ip(if own.is_ipv4() { Ipv4Addr::LOCALHOST.into() } else { Ipv6Addr::LOCALHOST.into() });
        }
        if TcpStream::connect_timeout(&own, Duration::from_secs(1)).is_ok() {
            let _ = self.accept.take().map(JoinHandle::join);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>) {
    for ticket in 0u64.. {
        let accepted = listener.accept().and_then(|(stream, _)| {
            // Some platforms hand out accepted sockets in the listener's mode.
            stream.set_nonblocking(false)?;
            stream.set_nodelay(true)?;
            Ok((stream.try_clone()?, stream))
        });
        let mut connections = lock(&shared.connections);
        if shared.closing.load(Ordering::SeqCst) {
            return;
        }
        let (handle, stream) = match accepted {
            Ok(accepted) => accepted,
            Err(error) => {
                drop(connections);
                let _ = writeln!(io::stderr(), "http: accept failed: {error}");
                // No hot loop on a lasting failure such as fd exhaustion.
                thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        let full = connections.len() >= shared.limits.connections;
        if connections.len() >= shared.limits.connections + MAX_REFUSALS {
            continue;
        }
        connections.insert(ticket, handle);
        drop(connections);
        let connection = Connection { shared: shared.clone(), ticket };
        // A thread that cannot start drops `connection`, which closes the socket.
        let _ = thread::Builder::new().name("http".into()).spawn(move || connection.run(stream, full));
    }
}

struct Shared {
    options: FrontOptions,
    /// `http://address:port`
    base: String,
    wake: Arc<dyn Fn() + Send + Sync>,
    limits: Limits,
    queue: SyncSender<Incoming>,
    calls: Arc<Calls>,
    /// Open event streams.
    streams: AtomicUsize,
    connections: Mutex<HashMap<u64, TcpStream>>,
    closing: AtomicBool,
}

struct Connection {
    shared: Arc<Shared>,
    ticket: u64,
}

impl Drop for Connection {
    fn drop(&mut self) {
        lock(&self.shared.connections).remove(&self.ticket);
    }
}

// ------------------------------------------------------------------------------------ one connection

struct Response {
    status: u16,
    content_type: String,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// A tracked reply, for its receipt.
    receipt: Option<RpcReply>,
}

impl Response {
    fn json(status: u16, body: &Value) -> Self {
        Self::new(status, "application/json", body.to_string().into_bytes())
    }

    fn new(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self { status, content_type: content_type.into(), headers: Vec::new(), body, receipt: None }
    }

    fn error(error: &ApiError) -> Self {
        let mut response = Self::json(error.status(), &error.body());
        if error.code == "busy" {
            response.headers.push(("Retry-After", "1".into()));
        }
        response
    }

    fn rejected(rejection: &Reject) -> Self {
        let (code, message) = match rejection.error {
            "forbidden_host" => ("forbidden_origin", "Host must be a loopback name"),
            "forbidden_origin" => ("forbidden_origin", "Origin must be a loopback name, and a host without a bearer token takes no Origin"),
            "invalid_token" => ("unauthorized", "This host needs its bearer token"),
            "not_found" => ("not_found", "There is no such route"),
            "method_not_allowed" => ("method_not_allowed", "The route does not take this method"),
            "length_required" => ("length_required", "The request needs a Content-Length"),
            "payload_too_large" => ("too_large", "The body is larger than 8 MiB"),
            "header_too_large" => ("headers_too_large", "The request head is larger than 16 KiB or has over 100 headers"),
            _ => ("bad_request", "The request is not valid HTTP"),
        };
        let mut response = Self::error(&ApiError::new(code, message));
        response.headers.extend(rejection.headers.iter().map(|(name, value)| (*name, value.to_string())));
        response
    }

    fn write(self, stream: &mut TcpStream, close: bool, budget: Duration) -> io::Result<()> {
        let headers: Vec<_> = self.headers.iter().map(|(name, value)| (*name, value.as_str())).collect();
        let outcome = mcp_http::respond(stream, self.status, &self.content_type, &headers, &self.body, close, budget);
        match self.receipt {
            Some(receipt) => receipt.finish(outcome),
            None => outcome,
        }
    }
}

#[derive(PartialEq)]
enum Route<'a> {
    Mcp,
    Tools,
    Tool(&'a str),
    OpenApi,
    Events,
    Health,
}

type Allow = &'static [(&'static str, &'static str)];

impl<'a> Route<'a> {
    fn of(path: &'a str) -> Option<Self> {
        Some(match path {
            "/mcp" => Self::Mcp,
            "/api" => Self::Tools,
            "/api/events" => Self::Events,
            "/openapi.json" => Self::OpenApi,
            "/health" => Self::Health,
            _ => Self::Tool(path.strip_prefix("/api/").filter(|name| !name.is_empty() && !name.contains('/'))?),
        })
    }

    fn allow(&self) -> Allow {
        match self {
            Self::Mcp => &[("Allow", "POST")],
            Self::Tool(_) => &[("Allow", "GET, POST")],
            _ => &[("Allow", "GET")],
        }
    }
}

/// The client closed the connection. One that half-closes it after the request counts too, as in other servers.
fn is_gone(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let peeked = stream.peek(&mut [0]);
    let restored = stream.set_nonblocking(false);
    let there = match peeked {
        Ok(count) => count > 0,
        Err(error) => error.kind() == io::ErrorKind::WouldBlock,
    };
    !there || restored.is_err()
}

impl Connection {
    fn run(self, mut stream: TcpStream, full: bool) {
        if full {
            let busy = ApiError::new("busy", "Too many connections are open");
            let _ = Response::error(&busy).write(&mut stream, true, self.shared.limits.write);
            return;
        }
        let limits = self.shared.limits;
        let local_loopback = stream.local_addr().map_or(true, |address| address.ip().is_loopback());
        let mut buffer = Vec::new();
        let mut idle = limits.request;
        loop {
            if buffer.is_empty() && self.shared.fill(&mut stream, Instant::now() + idle, &mut buffer).is_err() {
                return;
            }
            let deadline = Instant::now() + limits.request;
            let late = Cell::new(false);
            let request = mcp_http::read_request(
                &mut buffer,
                |buffer| self.shared.fill(&mut stream, deadline, buffer)
                    .map_err(|error| late.set(error.kind() == io::ErrorKind::TimedOut)).ok(),
                &|request| self.shared.gate(request, local_loopback),
            );
            let request = match request {
                Ok(request) => request,
                Err(rejection) => {
                    // The rest of a refused request is not read, so the connection cannot go on.
                    let response = match rejection {
                        Some(rejection) => Response::rejected(&rejection),
                        None if late.get() => Response::error(&ApiError::new("request_timeout", "The request took too long")),
                        None => return,
                    };
                    let _ = response.write(&mut stream, true, limits.write);
                    return;
                }
            };
            let response = match self.shared.answer(&request, &mut stream) {
                Ok(Some(response)) => response,
                Ok(None) => return,
                Err(error) => Response::error(&error),
            };
            let tracked = response.receipt.is_some();
            let close = tracked || !request.keep_alive;
            let written = response.write(&mut stream, close, limits.write);
            if tracked {
                (self.shared.wake)();
            }
            if close || written.is_err() {
                return;
            }
            idle = limits.idle;
        }
    }
}

impl Shared {
    /// [`mcp_http::fill`] that also ends when the front closes: on Windows a shutdown wakes no thread that reads.
    fn fill(&self, stream: &mut TcpStream, deadline: Instant, buffer: &mut Vec<u8>) -> io::Result<()> {
        while !self.closing.load(Ordering::SeqCst) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            stream.set_read_timeout(Some(left.min(POLL)))?;
            // Only a look: Windows may lose what arrives while a read gives up.
            match stream.peek(&mut [0]) {
                Ok(_) => return mcp_http::fill(stream, deadline, buffer),
                Err(error) if matches!(error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::ErrorKind::ConnectionAborted.into())
    }

    /// Everything that is decided before a byte of the body is read.
    fn gate(&self, request: &Request, local_loopback: bool) -> Result<(), Reject> {
        check_names(request, local_loopback, self.options.auth.token())?;
        let route = Route::of(request.path()).ok_or_else(|| reject(404, "not_found"))?;
        if route != Route::Health {
            check_bearer(request, self.options.auth.token())?;
        }
        let headers = route.allow();
        if !headers[0].1.split(", ").any(|method| method == request.method) {
            return Err(Reject { status: 405, error: "method_not_allowed", headers });
        }
        Ok(())
    }

    /// `None`: the client is gone, or was served an event stream.
    fn answer(&self, request: &Request, stream: &mut TcpStream) -> Result<Option<Response>, ApiError> {
        let tools = match request.query("tools") {
            None | Some("all") => ToolProfile::All,
            Some("core") => ToolProfile::Core,
            Some(_) => return Err(invalid("tools must be core or all")),
        };
        let agent = request.header("user-agent").and_then(|agent| agent.split(['/', ' ']).next()).unwrap_or_default();
        let caller = |caller: Caller| Caller { tools, headless: self.options.kind != HostKind::Editor, ..caller };
        let shown = || {
            let mut tools = (self.options.tools)(&caller(Caller::api(agent)));
            // Unlike the other tools of the editor it answers without a window.
            if !tools.iter().any(|tool| tool["name"] == "editor_state") {
                tools.extend(crate::mcp::tool_list().into_iter().find(|tool| tool["name"] == "editor_state"));
            }
            tools
        };
        let result = |result: Value| json!({"ok": true, "result": result});
        let body = match Route::of(request.path()) {
            Some(Route::Mcp) => return self.rpc(request, stream, agent, &caller),
            Some(Route::Tool(name)) if request.method == "POST" =>
                return self.call_tool(request, stream, name, caller(Caller::api(agent))),
            Some(Route::Tool(name)) => result(shown().into_iter().chain(crate::mcp::tool_list())
                .find(|tool| tool["name"] == name)
                .ok_or_else(|| ApiError::new("unknown_tool", format!("unknown tool: {}", crate::mcp::echoed([name]))))?),
            Some(Route::Tools) => result(json!({"tools": shown()})),
            Some(Route::OpenApi) => crate::openapi::document(&shown(), &self.base),
            Some(Route::Events) => {
                let since = match request.header("last-event-id").or_else(|| request.query("since")) {
                    None => self.options.events.seq(),
                    Some(since) => since.parse().map_err(|_| invalid("since must be the number of an event"))?,
                };
                return self.stream_events(stream, since).map(|()| None);
            }
            Some(Route::Health) | None => json!({"service": "soul2d", "kind": self.options.kind,
                "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id()}),
        };
        Ok(Some(Response::json(200, &body)))
    }

    /// `POST /mcp`
    fn rpc(&self, request: &Request, stream: &TcpStream, agent: &str, caller: &dyn Fn(Caller) -> Caller)
        -> Result<Option<Response>, ApiError> {
        let protocol = request.header("mcp-protocol-version");
        if protocol.is_some_and(|version| !PROTOCOLS.contains(&version)) {
            return Err(ApiError::with_details("unsupported_protocol", "This host does not speak that MCP version",
                json!({"supported": PROTOCOLS})));
        }
        let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
            return Ok(Some(Response::json(200, &mcp_http::parse_error("Parse error"))));
        };
        let client = message["params"]["clientInfo"]["name"].as_str().filter(|_| message["method"] == "initialize");
        let caller = caller(Caller::mcp(protocol, client.unwrap_or(agent)));
        let accepted = Response::json(if caller.modern { 202 } else { 204 }, &Value::Null);
        let accepted = Response { body: Vec::new(), ..accepted };
        if message["method"] == "notifications/cancelled" {
            self.calls.cancel(&message);
            return Ok(Some(accepted));
        }
        let notification = message.is_object() && message["id"].is_null();
        let _open = self.calls.open(&message["id"], &caller.cancel);
        let Some(mut reply) = self.call(stream, message, caller) else { return Ok(None) };
        Ok(Some(match reply.take_message() {
            Some(message) if !notification => {
                let mut response = Response::json(200, &message);
                response.receipt = Some(reply).filter(RpcReply::is_tracked);
                response
            }
            // Dropping the receipt of a notification reports no delivery.
            _ => accepted,
        }))
    }

    /// `POST /api/<tool>`
    fn call_tool(&self, request: &Request, stream: &TcpStream, name: &str, caller: Caller)
        -> Result<Option<Response>, ApiError> {
        let arguments = if request.body.is_empty() { json!({}) } else {
            serde_json::from_slice(&request.body).map_err(|_| ApiError::new("bad_request", "The body is not JSON"))?
        };
        if !arguments.is_object() {
            return Err(invalid(ARGUMENTS_NOT_OBJECT));
        }
        let message = json!({"jsonrpc": "2.0", "id": name, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}});
        let Some(mut reply) = self.call(stream, message, caller) else { return Ok(None) };
        let outcome = outcome(reply.take_message().unwrap_or_default());
        let mut response = match outcome {
            Err(error) => Response::error(&error),
            Ok((result, images)) => match images.as_slice() {
                [image] if request.header("accept")
                    .is_some_and(|accept| accept.split(',').any(|kind| image["mimeType"] == kind.trim())) => {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(image["data"].as_str().unwrap_or_default())
                        .map_err(|_| ApiError::new("internal_error", "The picture is not valid base64"))?;
                    let mut response = Response::new(200, image["mimeType"].as_str().unwrap_or_default(), bytes);
                    if let Some(revision) = result["revision"].as_u64() {
                        response.headers.push(("X-Soul2D-Revision", revision.to_string()));
                    }
                    response
                }
                _ => {
                    let mut body = json!({"ok": true});
                    for key in ["revision", "poseRevision"] {
                        if let Some(value) = result.get(key) {
                            body[key] = value.clone();
                        }
                    }
                    if !images.is_empty() {
                        body["images"] = json!(images);
                    }
                    body["result"] = result;
                    Response::json(200, &body)
                }
            },
        };
        response.receipt = Some(reply).filter(RpcReply::is_tracked);
        Ok(Some(response))
    }

    /// Runs one message, here or on the thread of the owner. `None`: the client went away.
    fn call(&self, stream: &TcpStream, mut message: Value, caller: Caller) -> Option<RpcReply> {
        let refused = |message: &Value, error: ApiError| Some(RpcReply::plain(Some(refusal(message, &error))));
        if let Err(error) = crate::mcp_discovery::canonical_call(&mut message) {
            return refused(&message, error);
        }
        let cancel = caller.cancel.clone();
        let gone = || cancel.is_cancelled() || is_gone(stream);
        let aside = answer_aside(&message, &caller.client, &self.options.events, self.options.studio.as_deref(), &gone);
        if let Some(reply) = aside {
            return Some(RpcReply::plain(Some(reply)));
        }
        let envelope = json!({"id": message["id"], "method": message["method"]});
        let (reply, answered) = ReplyHandle::channel(cancel.clone());
        match self.queue.try_send(Incoming { message, caller, reply }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return refused(&envelope, ApiError::new("busy", "Too many requests are waiting")),
            Err(TrySendError::Disconnected(_)) => return None,
        }
        (self.wake)();
        loop {
            match answered.recv_timeout(POLL) {
                Ok(reply) => return Some(reply),
                Err(RecvTimeoutError::Timeout) if is_gone(stream) => {
                    cancel.cancel();
                    return None;
                }
                // A window that is hidden can miss a wake.
                Err(RecvTimeoutError::Timeout) => (self.wake)(),
                Err(RecvTimeoutError::Disconnected) if cancel.is_cancelled() => return refused(&envelope, cancelled()),
                Err(RecvTimeoutError::Disconnected) =>
                    return refused(&envelope, ApiError::new("internal_error", "The host did not answer the call")),
            }
        }
    }

    /// `GET /api/events`, until the client leaves.
    fn stream_events(&self, stream: &mut TcpStream, mut since: u64) -> Result<(), ApiError> {
        struct Slot<'a>(&'a AtomicUsize);
        impl Drop for Slot<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let open = self.streams.fetch_add(1, Ordering::SeqCst);
        let _slot = Slot(&self.streams);
        if open >= MAX_STREAMS {
            return Err(ApiError::new("busy", "Too many event streams are open"));
        }
        let mut text = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\n\
            Cache-Control: no-store\r\n\r\n"
            .to_owned();
        let mut written = Instant::now();
        loop {
            if text.is_empty() && written.elapsed() >= self.limits.comment {
                text.push_str(":\n\n");
            }
            if !text.is_empty() {
                written = Instant::now();
                if mcp_http::write_all_before(stream, text.as_bytes(), written + self.limits.write).is_err() {
                    return Ok(());
                }
                text.clear();
            }
            let found = self.options.events.wait(since, &[], POLL);
            since = found.seq;
            // The state has to be read again, and that covers what happened up to `seq`.
            let events = if found.reset { vec![json!({"seq": since, "type": "reset"})] } else { found.events };
            for event in &events {
                let kind = event["type"].as_str().unwrap_or_default();
                text.push_str(&format!("id: {}\nevent: {kind}\ndata: {event}\n\n", event["seq"]));
            }
            if text.is_empty() && is_gone(stream) {
                return Ok(());
            }
        }
    }
}

/// The result and the pictures of a `tools/call` reply, or its error.
fn outcome(mut reply: Value) -> Result<(Value, Vec<Value>), ApiError> {
    let coded = |error: &Value, code: &'static str| {
        let code = error["code"].as_str().and_then(known_code).unwrap_or(code);
        let details = Some(&error["details"]).filter(|details| details.is_object()).cloned().unwrap_or_else(|| json!({}));
        (code, details)
    };
    if let Some(error) = reply.get("error") {
        let (code, details) = coded(&error["data"], if error["code"] == -32602 { "invalid_argument" } else { "internal_error" });
        return Err(ApiError::with_details(code, error["message"].as_str().unwrap_or_default(), details));
    }
    if !reply["result"].is_object() {
        return Err(ApiError::new("internal_error", "The host gave no result"));
    }
    let mut result = reply["result"].take();
    let content = result["content"].as_array().cloned().unwrap_or_default();
    let text = || content.iter().find(|item| item["type"] == "text").and_then(|item| item["text"].as_str()).unwrap_or_default();
    if result["isError"] == true {
        let error = &result["structuredContent"]["error"];
        return Err(if error.is_object() {
            let (code, details) = coded(error, "operation_failed");
            ApiError::with_details(code, error["message"].as_str().unwrap_or_default(), details)
        } else {
            classify(text().to_owned())
        });
    }
    let value = match result["structuredContent"].take() {
        Value::Null => serde_json::from_str(text()).unwrap_or_else(|_| json!(text())),
        structured => structured,
    };
    let images = content.iter().filter(|item| item["type"] == "image")
        .map(|item| json!({"mimeType": item["mimeType"], "data": item["data"]}))
        .collect();
    Ok((value, images))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    const SHORT: Limits = Limits {
        connections: 6,
        request: Duration::from_millis(600),
        idle: Duration::from_millis(900),
        write: Duration::from_secs(5),
        comment: Duration::from_millis(400),
    };

    fn front(limits: Limits) -> Front {
        waking_front(limits, Arc::new(|| {}))
    }

    fn options() -> FrontOptions {
        FrontOptions {
            host: "127.0.0.1".into(),
            port: 0,
            auth: Auth::Configured("secret".into()),
            kind: HostKind::Core,
            events: Arc::default(),
            tools: Arc::new(crate::mcp_discovery::list),
            studio: None,
        }
    }

    fn waking_front(limits: Limits, wake: Arc<dyn Fn() + Send + Sync>) -> Front {
        Front::start_within(options(), wake, limits).unwrap()
    }

    fn connect(front: &Front) -> TcpStream {
        let stream = TcpStream::connect(front.address()).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        stream
    }

    fn post(path: &str, body: &str) -> String {
        format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    fn rpc(id: u64) -> String {
        post("/mcp", &json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "undo"}}).to_string())
    }

    /// The head and the body of one reply.
    fn reply(stream: &mut TcpStream) -> (String, String) {
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let length = head.lines().find_map(|line| line.strip_prefix("Content-Length: ")).map_or(0, |n| n.parse().unwrap());
        let mut body = vec![0; length];
        stream.read_exact(&mut body).unwrap();
        (head, String::from_utf8(body).unwrap())
    }

    fn next(front: &Front) -> Incoming {
        front.requests().recv_timeout(Duration::from_secs(10)).expect("a request reaches the owner")
    }

    fn send(call: Incoming, result: Value) {
        call.reply.send(RpcReply::plain(Some(json!({"jsonrpc": "2.0", "id": call.message["id"], "result": result}))));
    }

    fn is_closed(stream: &mut TcpStream) -> bool {
        matches!(stream.read(&mut [0]), Ok(0))
    }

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

    #[test]
    fn a_silent_peer_and_a_slow_reader_do_not_hold_up_others() {
        let front = front(LIMITS);
        let _silent = connect(&front);
        let mut half = connect(&front);
        half.write_all(b"POST /mcp HTTP/1.1\r\nHost: 127").unwrap();
        let mut slow = connect(&front);
        slow.write_all(rpc(1).as_bytes()).unwrap();
        // Far more than the socket buffers hold.
        let large = "x".repeat(48 * 1024 * 1024);
        send(next(&front), json!({"pad": large}));
        let address = front.address();
        let agents: Vec<_> = (0..4).map(|agent| thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut took: Vec<Duration> = (0..50).map(|call| {
                let started = Instant::now();
                stream.write_all(rpc(agent * 100 + call).as_bytes()).unwrap();
                let (_, body) = reply(&mut stream);
                assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["id"], agent * 100 + call);
                started.elapsed()
            }).collect();
            took.sort();
            (took[25], took[49])
        })).collect();
        for _ in 0..200 {
            send(next(&front), json!({}));
        }
        for agent in agents {
            let (median, slowest) = agent.join().unwrap();
            assert!(median < Duration::from_millis(100) && slowest < Duration::from_secs(5), "{median:?} {slowest:?}");
        }
        let (_, body) = reply(&mut slow);
        assert!(body.len() > large.len(), "the slow reader still gets its whole reply");
    }

    #[test]
    fn a_reader_that_takes_longer_than_the_write_limit_is_dropped() {
        let front = front(Limits { write: Duration::from_millis(300), ..LIMITS });
        let mut slow = connect(&front);
        slow.write_all(rpc(1).as_bytes()).unwrap();
        let large = "x".repeat(48 * 1024 * 1024);
        send(next(&front), json!({"pad": large}));
        slow.read_exact(&mut [0]).unwrap();
        thread::sleep(Duration::from_secs(1));
        let mut got = Vec::new();
        let _ = slow.read_to_end(&mut got);
        assert!(got.len() < large.len());
    }

    #[test]
    fn the_owner_is_woken_for_a_call_until_it_answers_and_after_a_tracked_reply() {
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = woken.clone();
        let front = waking_front(LIMITS, Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        let reach = |count: usize| {
            let since = Instant::now();
            while woken.load(Ordering::SeqCst) < count {
                assert!(since.elapsed() < Duration::from_secs(5), "{count}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        let mut stream = connect(&front);
        stream.write_all(rpc(1).as_bytes()).unwrap();
        let call = next(&front);
        thread::sleep(POLL - Duration::from_millis(50));
        assert!(woken.load(Ordering::SeqCst) > 0, "at once, not with the first look for the client");
        reach(3);
        let (delivered, receipt) = sync_channel(1);
        let message = json!({"jsonrpc": "2.0", "id": 1, "result": {}});
        call.reply.send(RpcReply::tracked(&call.message, Some(message), delivered));
        reply(&mut stream);
        assert!(is_closed(&mut stream));
        // The delivery counts once this end is closed too.
        let before = woken.load(Ordering::SeqCst);
        drop(stream);
        assert_eq!(receipt.recv().unwrap(), Ok(()));
        reach(before + 1);
    }

    #[test]
    fn requests_sent_at_once_are_answered_one_after_the_other() {
        let front = front(LIMITS);
        let mut stream = connect(&front);
        stream.write_all(format!("{}{}{}", rpc(1), rpc(2), post("/api/undo", "")).as_bytes()).unwrap();
        for id in [1, 2] {
            let call = next(&front);
            assert_eq!(call.message["id"], id);
            assert!(front.requests().recv_timeout(Duration::from_millis(50)).is_err(), "one request of a connection at a time");
            send(call, json!({}));
            let (head, body) = reply(&mut stream);
            assert!(head.starts_with("HTTP/1.1 200 OK\r\n") && !head.contains("Connection:"), "{head}");
            assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["id"], id);
        }
        send(next(&front), json!({"isError": false, "content": [], "structuredContent": {"revision": 3}}));
        assert_eq!(reply(&mut stream).1, r#"{"ok":true,"result":{"revision":3},"revision":3}"#);
    }

    #[test]
    fn a_stalled_request_is_told_and_an_idle_connection_is_closed() {
        let front = front(SHORT);
        let mut stalled = connect(&front);
        stalled.write_all(b"POST /mcp HTTP/1.1\r\n").unwrap();
        let mut body = connect(&front);
        body.write_all(post("/mcp", "{}").strip_suffix('}').unwrap().as_bytes()).unwrap();
        for stream in [&mut stalled, &mut body] {
            let (head, text) = reply(stream);
            assert!(head.starts_with("HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n"), "{head}");
            assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["error"]["code"], "request_timeout");
            assert!(is_closed(stream));
        }
        let mut idle = connect(&front);
        idle.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        reply(&mut idle);
        let since = Instant::now();
        assert!(is_closed(&mut idle), "without a 408");
        assert!(since.elapsed() >= Duration::from_millis(700), "{:?}", since.elapsed());
        assert!(is_closed(&mut connect(&front)));
    }

    #[test]
    fn a_connection_over_the_limit_is_refused_and_a_free_place_is_used_again() {
        let front = front(Limits { request: Duration::from_secs(20), ..SHORT });
        let mut held: Vec<_> = (0..SHORT.connections).map(|_| connect(&front)).collect();
        let mut over = connect(&front);
        over.write_all(rpc(1).as_bytes()).unwrap();
        let (head, body) = reply(&mut over);
        assert!(head.starts_with("HTTP/1.1 503 ") && head.contains("\r\nRetry-After: 1\r\n"), "{head}");
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["error"]["code"], "busy");
        drop(over);
        held.pop();
        thread::sleep(Duration::from_millis(200));
        let mut stream = connect(&front);
        stream.write_all(rpc(2).as_bytes()).unwrap();
        send(next(&front), json!({}));
        assert!(reply(&mut stream).0.starts_with("HTTP/1.1 200 "));
    }

    #[test]
    fn a_client_that_vanishes_in_the_queue_is_skipped_and_the_rest_goes_on() {
        let front = front(LIMITS);
        let mut leaving = connect(&front);
        leaving.write_all(rpc(1).as_bytes()).unwrap();
        let abandoned = next(&front);
        assert!(!abandoned.reply.cancelled());
        drop(leaving);
        let since = Instant::now();
        while !abandoned.reply.cancelled() {
            assert!(since.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(10));
        }
        assert!(abandoned.caller.cancel.is_cancelled(), "the running call sees it too");
        // A tracked reply that nobody reads reports that it was not delivered.
        let (delivered, receipt) = sync_channel(1);
        let message = json!({"jsonrpc": "2.0", "id": 1, "result": {}});
        abandoned.reply.send(RpcReply::tracked(&abandoned.message, Some(message), delivered));
        assert!(receipt.recv().is_err());
        let mut stream = connect(&front);
        stream.write_all(rpc(2).as_bytes()).unwrap();
        send(next(&front), json!({}));
        assert!(reply(&mut stream).0.starts_with("HTTP/1.1 200 "));
    }

    #[test]
    fn a_cancelled_call_is_answered_and_an_ambiguous_id_cancels_nothing() {
        let front = front(LIMITS);
        let cancel = |id: u64| {
            let mut stream = connect(&front);
            let body = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}}).to_string();
            stream.write_all(post("/mcp", &body).as_bytes()).unwrap();
            assert!(reply(&mut stream).0.starts_with("HTTP/1.1 204 "));
        };
        let mut streams: Vec<_> = [7, 7, 8].into_iter().map(|id| {
            let mut stream = connect(&front);
            stream.write_all(rpc(id).as_bytes()).unwrap();
            (stream, next(&front))
        }).collect();
        cancel(7);
        cancel(8);
        let cancelled: Vec<_> = streams.iter().map(|(_, call)| call.reply.cancelled()).collect();
        assert_eq!(cancelled, [false, false, true]);
        let (mut stream, call) = streams.pop().unwrap();
        drop(call);
        let answer: Value = serde_json::from_str(&reply(&mut stream).1).unwrap();
        assert_eq!((&answer["id"], &answer["result"]["structuredContent"]["error"]["code"]), (&json!(8), &json!("cancelled")));
        let (mut stream, call) = streams.pop().unwrap();
        drop(call);
        let answer: Value = serde_json::from_str(&reply(&mut stream).1).unwrap();
        assert_eq!(answer["result"]["structuredContent"]["error"]["code"], "internal_error", "{answer}");
        // The id is free again.
        cancel(7);
        assert!(streams[0].1.reply.cancelled());
    }

    #[test]
    fn a_tracked_reply_closes_the_connection_and_reports_its_delivery() {
        let front = front(LIMITS);
        for request in [rpc(1), post("/api/undo", "{}")] {
            let mut stream = connect(&front);
            stream.write_all(request.as_bytes()).unwrap();
            let call = next(&front);
            let (delivered, receipt) = sync_channel(1);
            let message = json!({"jsonrpc": "2.0", "id": call.message["id"], "result": {"isError": false, "content": []}});
            call.reply.send(RpcReply::tracked(&call.message, Some(message), delivered));
            let (head, _) = reply(&mut stream);
            assert!(head.starts_with("HTTP/1.1 200 OK\r\nConnection: close\r\n"), "{head}");
            assert!(is_closed(&mut stream));
            drop(stream);
            assert_eq!(receipt.recv().unwrap(), Ok(()));
        }
    }

    #[test]
    fn dropping_the_front_ends_the_listener_and_every_connection() {
        let front = front(LIMITS);
        // Every thread of the front holds it, the one with the listener too. The port says nothing: another test may
        // have it by then.
        let threads = Arc::downgrade(&front.shared);
        let mut idle = connect(&front);
        let mut waiting = connect(&front);
        waiting.write_all(post("/api/wait_for_change", r#"{"timeoutMs":30000}"#).as_bytes()).unwrap();
        let mut events = connect(&front);
        events.write_all(b"GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret\r\n\r\n").unwrap();
        reply(&mut events);
        let since = Instant::now();
        drop(front);
        assert!(since.elapsed() < Duration::from_secs(1), "{:?}", since.elapsed());
        for stream in [&mut idle, &mut waiting, &mut events] {
            assert!(!matches!(stream.read(&mut [0]), Ok(1)));
        }
        while threads.strong_count() > 0 {
            assert!(since.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn an_open_front_stays_on_this_computer() {
        let options = |host: &str| FrontOptions {
            host: host.into(), port: 0, auth: Auth::Open, kind: HostKind::Editor, events: Arc::default(),
            tools: Arc::new(|_| Vec::new()), studio: None,
        };
        assert!(Front::start(options("0.0.0.0"), Arc::new(|| {})).err().unwrap().contains(ENV_BEARER));
        assert!(Front::start(options("127.0.0.1"), Arc::new(|| {})).is_ok());
    }

    #[test]
    fn a_studio_call_reaches_the_owner_only_without_a_link() {
        let call = post("/api/studio_status", "");
        let linked = Front::start(FrontOptions { studio: Some(Arc::default()), ..options() }, Arc::new(|| {})).unwrap();
        let mut stream = connect(&linked);
        stream.write_all(call.as_bytes()).unwrap();
        assert!(reply(&mut stream).1.contains("studio_offline"), "nobody reads the queue");
        let front = front(LIMITS);
        connect(&front).write_all(call.as_bytes()).unwrap();
        assert_eq!(next(&front).message["params"]["name"], "studio_status");
    }

    #[test]
    fn a_silent_event_stream_sends_comments() {
        let front = front(SHORT);
        let mut stream = connect(&front);
        stream.write_all(b"GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret\r\n\r\n").unwrap();
        reply(&mut stream);
        let mut comments = [0; 6];
        stream.read_exact(&mut comments).unwrap();
        assert_eq!(&comments, b":\n\n:\n\n");
    }

    #[test]
    fn event_streams_have_their_own_limit() {
        let front = front(LIMITS);
        let open = || {
            let mut stream = connect(&front);
            stream.write_all(b"GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret\r\n\r\n").unwrap();
            let status = reply(&mut stream).0[9..12].to_owned();
            (stream, status)
        };
        let streams: Vec<_> = (0..MAX_STREAMS).map(|_| open()).collect();
        assert!(streams.iter().all(|(_, status)| status == "200"));
        assert_eq!(open().1, "503");
        drop(streams);
        thread::sleep(POLL * 3);
        assert_eq!(open().1, "200");
    }

    #[test]
    fn every_kind_of_tool_reply_becomes_a_result_or_a_coded_error() {
        let ok = |result: Value| outcome(json!({"result": result})).unwrap();
        assert_eq!(ok(json!({"content": [{"type": "text", "text": "[1,2]"}]})), (json!([1, 2]), vec![]));
        assert_eq!(ok(json!({"content": [{"type": "text", "text": "plain"}]})).0, "plain");
        let picture = json!({"content": [{"type": "image", "mimeType": "image/png", "data": "AA=="}, {"type": "text", "text": "{}"}],
            "structuredContent": {"width": 1}});
        assert_eq!(ok(picture), (json!({"width": 1}), vec![json!({"mimeType": "image/png", "data": "AA=="})]));
        let failed = |reply: Value| outcome(reply).unwrap_err();
        let text = json!({"isError": true, "content": [{"type": "text", "text": "node 9 was not found"}]});
        assert_eq!(failed(json!({"result": text})).code, "not_found");
        let studio = ApiError::with_details("held_by_operator", "no", json!({"command": 1}));
        assert_eq!(failed(json!({"result": studio.tool_result()})), studio);
        let unknown = json!({"error": {"code": -32602, "message": "x", "data": {"code": "unknown_tool", "details": {"suggestions": []}}}});
        assert_eq!(failed(unknown), ApiError::with_details("unknown_tool", "x", json!({"suggestions": []})));
        assert_eq!(failed(json!({"error": {"code": -32602, "message": "x"}})).code, "invalid_argument");
        assert_eq!(failed(Value::Null).code, "internal_error");
    }
}
