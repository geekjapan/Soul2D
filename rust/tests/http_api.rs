//! `soul2d-core --mcp-port` over its socket: routes, checks, errors, events and the end of the host.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const TOKEN: &str = "test-token";
const PATIENCE: Duration = Duration::from_secs(30);

struct Host {
    child: Child,
    port: u16,
    config: PathBuf,
    /// The lines on stderr after the address.
    log: BufReader<std::process::ChildStderr>,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.config);
    }
}

fn host(args: &[&str], bearer: Option<&str>) -> Host {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let config = std::env::temp_dir()
        .join(format!("soul2d-http-api-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&config).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_soul2d-core"));
    command.args(["--mcp-port", "0"]).args(args).env("INOCHI_CONFIG_PATH", &config).env_remove("SOUL2D_MCP_BEARER")
        .env("SOUL2D_RHUBARB", config.join("rhubarb")).stderr(Stdio::piped());
    if let Some(bearer) = bearer {
        command.env("SOUL2D_MCP_BEARER", bearer);
    }
    let mut child = command.spawn().unwrap();
    let mut log = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    log.read_line(&mut line).unwrap();
    let port = line.trim().rsplit(':').next().and_then(|rest| rest.strip_suffix("/mcp")?.parse().ok());
    Host { child, port: port.unwrap_or_else(|| panic!("unexpected first line: {line:?}")), config, log }
}

fn started() -> Host {
    host(&[], Some(TOKEN))
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("{}{}", self.head, String::from_utf8_lossy(&self.body)))
    }

    fn code(&self) -> String {
        let body = self.json();
        assert_eq!(body["ok"], false, "{body}");
        assert!(body["error"]["message"].is_string() && body["error"]["details"].is_object(), "{body}");
        body["error"]["code"].as_str().unwrap().to_owned()
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
    }
}

/// One kept connection.
struct Client(BufReader<TcpStream>);

impl Client {
    fn new(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        Self(BufReader::new(stream))
    }

    fn send(&mut self, bytes: &[u8]) {
        self.0.get_mut().write_all(bytes).unwrap();
    }

    fn head(&mut self) -> String {
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(self.0.read_line(&mut head).unwrap() > 0, "the connection ended after {head:?}");
        }
        head
    }

    fn reply(&mut self) -> Reply {
        let head = self.head();
        let length = head.lines().find_map(|line| line.strip_prefix("Content-Length: ")).map_or(0, |length| length.parse().unwrap());
        let mut body = vec![0; length];
        self.0.read_exact(&mut body).unwrap();
        Reply { status: head[9..12].parse().unwrap(), head, body }
    }

    fn request(&mut self, method: &str, path: &str, headers: &str, body: &str) -> Reply {
        self.send(request(method, path, headers, body).as_bytes());
        self.reply()
    }

    fn api(&mut self, tool: &str, arguments: Value) -> Reply {
        self.request("POST", &format!("/api/{tool}"), "", &arguments.to_string())
    }

    /// The result of a call that has to work.
    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let reply = self.api(tool, arguments);
        let mut body = reply.json();
        assert_eq!((reply.status, &body["ok"]), (200, &json!(true)), "{tool}: {body}");
        body["result"].take()
    }

    fn mcp(&mut self, headers: &str, message: Value) -> Reply {
        self.request("POST", "/mcp", headers, &message.to_string())
    }

    fn is_closed(&mut self) -> bool {
        matches!(self.0.read(&mut [0]), Ok(0))
    }
}

/// `headers` replaces the usual Host and Authorization lines it names.
fn request(method: &str, path: &str, headers: &str, body: &str) -> String {
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    for (name, line) in [("Host:", "Host: 127.0.0.1\r\n"), ("Authorization:", "Authorization: Bearer test-token\r\n")] {
        if !headers.contains(name) {
            head.push_str(line);
        }
    }
    format!("{head}{headers}Content-Length: {}\r\n\r\n{body}", body.len())
}

/// Arguments of a `parameter_create`, the edit these tests make.
fn parameter() -> Value {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    json!({"dimensions": 1, "name": format!("P{}", NEXT.fetch_add(1, Ordering::Relaxed))})
}

const ROUTES: [(&str, &str); 8] = [
    ("POST", "/mcp"), ("GET", "/mcp"), ("POST", "/api/undo"), ("GET", "/api/undo"), ("GET", "/api"),
    ("GET", "/openapi.json"), ("GET", "/api/events"), ("GET", "/health"),
];

#[test]
fn every_route_checks_host_origin_and_bearer_before_anything_else() {
    let host = started();
    for (method, path) in ROUTES {
        for headers in ["Host: evil.example\r\n", "Host: 127.0.0.1.evil.example\r\n", "Host: \r\n",
            "Origin: http://evil.example\r\n", "Origin: null\r\n", "Host: 127.0.0.1\r\nOrigin: https://127.0.0.1@evil.example\r\n"] {
            let mut client = Client::new(host.port);
            let reply = client.request(method, path, headers, "");
            assert_eq!((reply.status, reply.code().as_str()), (403, "forbidden_origin"), "{method} {path} {headers}");
            assert!(client.is_closed());
        }
        for headers in ["Authorization: Bearer wrong\r\n", "Authorization: Basic test-token\r\n", "Authorization: \r\n"] {
            let reply = Client::new(host.port).request(method, path, headers, "");
            if path == "/health" {
                assert_eq!(reply.status, 200, "health needs no bearer");
                continue;
            }
            assert_eq!((reply.status, reply.code().as_str()), (401, "unauthorized"), "{method} {path} {headers}");
            assert_eq!(reply.header("WWW-Authenticate"), Some("Bearer"));
        }
        // A body is not read before the checks: this one never arrives.
        let mut client = Client::new(host.port);
        client.send(format!("{method} {path} HTTP/1.1\r\nHost: evil.example\r\nContent-Length: 8000000\r\n\r\n").as_bytes());
        assert_eq!(client.reply().status, 403);
    }
    let health = Client::new(host.port).request("GET", "/health", "Origin: http://localhost:3000\r\n", "").json();
    assert_eq!(health, json!({"service": "soul2d", "kind": "core", "version": env!("CARGO_PKG_VERSION"), "pid": host.child.id()}));
}

/// Without a bearer nothing tells the page of another program from a client.
#[test]
fn a_host_without_a_bearer_takes_no_origin_at_all() {
    let host = host(&["--no-auth"], None);
    for (method, path) in ROUTES {
        for origin in ["http://localhost:3000", "http://127.0.0.1", "null"] {
            let reply = Client::new(host.port).request(method, path, &format!("Origin: {origin}\r\n"), "");
            assert_eq!((reply.status, reply.code().as_str()), (403, "forbidden_origin"), "{method} {path} {origin}");
        }
    }
    assert_eq!(Client::new(host.port).api("history_summary", json!({})).status, 200);
}

/// What `kill -9` leaves behind goes with the next host. A token without a record can belong to an older version.
#[test]
fn a_starting_host_removes_the_files_of_a_killed_one() {
    let mut killed = host(&[], None);
    killed.log.read_line(&mut String::new()).unwrap();
    let file = |host: &Host, kind: &str| killed.config.join(format!("mcp-{}.{kind}", host.port));
    killed.child.kill().unwrap();
    killed.child.wait().unwrap();
    std::fs::write(file(&killed, "desk"), "address").unwrap();
    std::fs::write(killed.config.join("mcp-1.token"), "127.0.0.1:1\nsecret\n").unwrap();
    assert!(file(&killed, "json").exists() && file(&killed, "token").exists());
    let mut next = Command::new(env!("CARGO_BIN_EXE_soul2d-core")).args(["--mcp-port", "0"])
        .env("INOCHI_CONFIG_PATH", &killed.config).env_remove("SOUL2D_MCP_BEARER").stderr(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(next.stderr.take().unwrap()).lines();
    let ready = lines.nth(1);
    let left = ["json", "token", "desk"].map(|kind| file(&killed, kind).exists());
    let kept = killed.config.join("mcp-1.token").exists();
    next.kill().unwrap();
    next.wait().unwrap();
    assert!(ready.unwrap().unwrap().starts_with("bearer token written to"));
    assert_eq!((left, kept), ([false; 3], true));
}

/// Ctrl+C and `kill`: as `host_shutdown`, but nobody gave the changes up.
#[cfg(unix)]
#[test]
fn a_signal_ends_the_host_in_order_with_a_snapshot_of_unsaved_work() {
    for signal in ["INT", "TERM", "HUP"] {
        let mut host = started();
        assert_eq!(Client::new(host.port).api("parameter_create", parameter()).status, 200);
        assert!(Command::new("kill").args(["-s", signal, &host.child.id().to_string()]).status().unwrap().success());
        assert_eq!(host.child.wait().unwrap().code(), Some(0), "{signal}");
        assert!(!host.config.join(format!("mcp-{}.json", host.port)).exists());
        assert_eq!(std::fs::read_dir(host.config.join("RustRecovery")).unwrap().count(), 1, "{signal}");
    }
}

#[test]
fn requests_that_are_not_understood_get_their_status_and_the_connection_ends() {
    let host = started();
    let auth = "Host: 127.0.0.1\r\nAuthorization: Bearer test-token\r\n";
    let many = "X-Many: 1\r\n".repeat(120);
    for (bytes, status, code) in [
        (request("GET", "/nope", "", ""), 404, "not_found"),
        (request("GET", "/events", "", ""), 404, "not_found"),
        (request("GET", "/api/", "", ""), 404, "not_found"),
        (request("GET", "/mcp", "", ""), 405, "method_not_allowed"),
        (request("DELETE", "/api/undo", "", ""), 405, "method_not_allowed"),
        (request("POST", "/health", "", ""), 405, "method_not_allowed"),
        (format!("POST /mcp HTTP/1.1\r\n{auth}\r\n"), 411, "length_required"),
        (format!("POST /api/undo HTTP/1.1\r\n{auth}Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n"), 411, "length_required"),
        (format!("POST /api/undo HTTP/1.1\r\n{auth}Content-Length: 1\r\nContent-Length: 2\r\n\r\n"), 400, "bad_request"),
        ("nonsense\r\n\r\n".to_owned(), 400, "bad_request"),
        (request("GET", "/api", &format!("X-Long: {}\r\n", "x".repeat(20_000)), ""), 431, "headers_too_large"),
        (request("GET", "/api", &many, ""), 431, "headers_too_large"),
    ] {
        let mut client = Client::new(host.port);
        client.send(bytes.as_bytes());
        let reply = client.reply();
        assert_eq!((reply.status, reply.code().as_str()), (status, code), "{}", &bytes[..bytes.len().min(80)]);
        assert_eq!(reply.header("Connection"), Some("close"));
        assert!(client.is_closed());
        if status == 405 {
            assert!(reply.header("Allow").is_some());
        }
    }
    // The whole body is sent: the reply must survive it.
    let mut client = Client::new(host.port);
    let reply = client.request("POST", "/api/undo", "", &" ".repeat(9 * 1024 * 1024));
    assert_eq!((reply.status, reply.code().as_str()), (413, "too_large"));
    // Refusals that leave the framing intact keep the connection.
    let mut client = Client::new(host.port);
    for (reply, status, code) in [
        (client.request("POST", "/api/undo", "", "{no json"), 400, "bad_request"),
        (client.request("POST", "/api/undo", "", "[]"), 400, "invalid_argument"),
        (client.request("GET", "/api?tools=some", "", ""), 400, "invalid_argument"),
        (client.request("GET", "/api/events?since=x", "", ""), 400, "invalid_argument"),
        (client.request("GET", "/api/no_such_tool", "", ""), 404, "unknown_tool"),
        (client.api("no_such_tool", json!({})), 404, "unknown_tool"),
        (client.api("node_rename", json!({"id": 1, "name": "x", "_no": 1})), 400, "invalid_argument"),
        (client.api("node_rename", json!({"id": 1, "name": "x", "expectedRevision": 99})), 409, "revision_conflict"),
        (client.api("editor_quit", json!({})), 501, "needs_editor"),
        (client.api("open", json!({"path": "/no/such/file.inx"})), 422, "operation_failed"),
        (client.api("tool_call", json!({"name": "tool_call"})), 400, "invalid_argument"),
        (client.mcp("MCP-Protocol-Version: 1999-01-01\r\n", json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})), 400, "unsupported_protocol"),
    ] {
        assert_eq!((reply.status, reply.code().as_str()), (status, code), "{}", reply.json());
        assert_eq!(reply.header("Connection"), None);
    }
    assert_eq!(client.ok("history_summary", json!({}))["revision"], 0);
}

#[test]
fn a_tool_is_the_same_over_api_and_mcp() {
    let host = started();
    let mut client = Client::new(host.port);
    client.ok("parameter_create", parameter());
    let wrapped = client.api("tool_call", json!({"name": "history_summary"})).json();
    let plain = client.api("history_summary", json!({})).json();
    assert_eq!(wrapped, plain);
    assert_eq!((&plain["result"]["revision"], &plain["revision"]), (&json!(1), &json!(1)));
    let mut call = |headers: &str| {
        let reply = client.mcp(headers, json!({"jsonrpc": "2.0", "id": "a", "method": "tools/call",
            "params": {"name": "tool_call", "arguments": {"name": "history_summary"}}}));
        assert_eq!(reply.status, 200);
        reply.json()
    };
    for headers in ["", "MCP-Protocol-Version: 2025-06-18\r\n"] {
        let reply = call(headers);
        assert_eq!((&reply["id"], &reply["result"]["isError"]), (&json!("a"), &json!(false)));
        assert_eq!(reply["result"]["structuredContent"]["position"], plain["result"]["position"]);
    }
    // `curl -X POST` without data sends no Content-Length.
    client.send(b"POST /api/undo HTTP/1.1\r\nHost: localhost\r\nAuthorization: bearer test-token\r\n\r\n");
    assert_eq!(client.reply().json()["ok"], true);
    assert_eq!(client.request("POST", "/api/redo", "", "").json()["ok"], true);

    let mut result = |path: &str| {
        let mut reply = client.request("GET", path, "", "").json();
        assert_eq!(reply["ok"], true, "{path}: {reply}");
        reply["result"].take()
    };
    let definition = result("/api/node_rename");
    let listed = result("/api")["tools"].take();
    let listed = listed.as_array().unwrap();
    assert!(listed.contains(&definition));
    let named = |name: &str| listed.iter().filter(|tool| tool["name"] == name).count();
    assert_eq!((named("editor_state"), named("editor_quit")), (1, 0), "only one of them answers without a window");
    let core = result("/api?tools=core");
    assert!(core["tools"].as_array().unwrap().len() < listed.len());
    assert_eq!(client.api("editor_state", json!({})).status, 200);
    let openapi = client.request("GET", "/openapi.json", "", "").json();
    assert_eq!(openapi["openapi"], "3.1.0");
    assert_eq!(openapi["servers"][0]["url"], format!("http://127.0.0.1:{}", host.port));
    assert_eq!(openapi["paths"]["/api/node_rename"]["post"]["requestBody"]["content"]["application/json"]["schema"],
        definition["inputSchema"]);
}

#[test]
fn mcp_notifications_and_broken_messages_are_answered_as_the_version_wants() {
    let host = started();
    let mut client = Client::new(host.port);
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(client.mcp("", note.clone()).status, 204);
    let accepted = client.mcp("MCP-Protocol-Version: 2025-11-25\r\n", note);
    assert_eq!((accepted.status, accepted.header("Content-Length")), (202, Some("0")));
    let broken = client.request("POST", "/mcp", "", "{");
    assert_eq!((broken.status, &broken.json()["error"]["code"]), (200, &json!(-32700)));
    assert_eq!(client.mcp("", json!([])).json()["error"]["code"], -32600);
    assert_eq!(client.mcp("", json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).json()["result"], json!({}));
    for close in ["HTTP/1.1\r\nConnection: close\r\n", "HTTP/1.0\r\n"] {
        let mut client = Client::new(host.port);
        client.send(format!("GET /health {close}Host: 127.0.0.1\r\n\r\n").as_bytes());
        assert_eq!(client.reply().header("Connection"), Some("close"));
        assert!(client.is_closed());
    }
}

#[test]
fn a_picture_comes_as_json_or_as_the_file() {
    let host = started();
    let mut client = Client::new(host.port);
    let size = json!({"width": 16, "height": 16, "bounds": [0, 0, 16, 16]});
    let body = client.api("render", size.clone()).json();
    let images = body["images"].as_array().unwrap_or_else(|| panic!("{body}"));
    assert_eq!((images.len(), &images[0]["mimeType"]), (1, &json!("image/png")));
    let png = client.request("POST", "/api/render", "Accept: image/png\r\n", &size.to_string());
    assert_eq!((png.status, png.header("Content-Type")), (200, Some("image/png")));
    assert!(png.body.starts_with(b"\x89PNG\r\n"));
    let refused = client.request("POST", "/api/render", "Accept: image/png\r\n", r#"{"width":-1}"#);
    assert_eq!((refused.header("Content-Type"), refused.json()["ok"].clone()), (Some("application/json"), json!(false)));
}

#[test]
fn a_waiting_client_sees_the_edit_of_another_and_holds_nobody_up() {
    let host = started();
    let port = host.port;
    let mut other = Client::new(port);
    let seq = other.ok("wait_for_change", json!({"timeoutMs": 0}))["seq"].clone();
    let waiting = thread::spawn(move || {
        let started = Instant::now();
        (Client::new(port).ok("wait_for_change", json!({"sinceSeq": seq, "types": ["document"], "timeoutMs": 30000})), started.elapsed())
    });
    thread::sleep(Duration::from_millis(600));
    let created = other.request("POST", "/api/parameter_create", "User-Agent: agent-b/1.0 (x)\r\n", r#"{"dimensions":1,"name":"P"}"#);
    assert_eq!(created.status, 200, "an edit goes on during the wait");
    let (found, took) = waiting.join().unwrap();
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_eq!((&found["timedOut"], &found["reset"]), (&json!(false), &json!(false)));
    let event = &found["events"][0];
    assert_eq!((&event["type"], &event["revision"], &event["client"]), (&json!("document"), &json!(1), &json!("agent-b")));
    let late = other.ok("wait_for_change", json!({"sinceSeq": found["seq"], "timeoutMs": 1}));
    assert_eq!((&late["timedOut"], &late["events"]), (&json!(true), &json!([])));
    for wrong in [json!({"timeoutMs": 30001}), json!({"types": ["mood"]}), json!({"sinceSeq": -1}), json!({"since": 1})] {
        assert_eq!(other.api("wait_for_change", wrong.clone()).code(), "invalid_argument", "{wrong}");
    }
}

#[test]
fn a_wait_ends_when_it_is_cancelled_or_its_client_leaves() {
    let host = started();
    let wait = |id: u64| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": "wait_for_change", "arguments": {"timeoutMs": 30000}}});
    let mut waiting = Client::new(host.port);
    waiting.send(request("POST", "/mcp", "", &wait(5).to_string()).as_bytes());
    let mut leaving: Vec<_> = (0..40).map(|_| {
        let mut client = Client::new(host.port);
        client.send(request("POST", "/api/wait_for_change", "", r#"{"timeoutMs":30000}"#).as_bytes());
        client
    }).collect();
    thread::sleep(Duration::from_millis(300));
    let mut client = Client::new(host.port);
    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 5}});
    assert_eq!(client.mcp("", cancel).status, 204);
    let started = Instant::now();
    assert_eq!(waiting.reply().json()["result"]["structuredContent"]["error"]["code"], "cancelled");
    leaving.clear();
    // The places of those that left are free long before their 30 seconds are over.
    thread::sleep(Duration::from_millis(600));
    let clients: Vec<_> = (0..50).map(|_| {
        let mut client = Client::new(host.port);
        assert_eq!(client.request("GET", "/health", "", "").status, 200);
        client
    }).collect();
    assert_eq!(clients.len(), 50);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_queued_call_that_was_cancelled_or_left_behind_does_not_run() {
    let host = started();
    // The first call keeps the session busy until the others have given up.
    let mut busy = Client::new(host.port);
    busy.send(request("POST", "/api/render", "", r#"{"width":4096,"height":4096,"bounds":[0,0,1,1]}"#).as_bytes());
    thread::sleep(Duration::from_millis(100));
    let mut waiting = Client::new(host.port);
    let edit = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "parameter_create", "arguments": parameter()}});
    waiting.send(request("POST", "/mcp", "", &edit.to_string()).as_bytes());
    let mut leaving = Client::new(host.port);
    leaving.send(request("POST", "/api/parameter_create", "", &parameter().to_string()).as_bytes());
    thread::sleep(Duration::from_millis(100));
    drop(leaving);
    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 5}});
    assert_eq!(Client::new(host.port).mcp("", cancel).status, 204);
    assert_eq!(waiting.reply().json()["result"]["structuredContent"]["error"]["code"], "cancelled");
    assert_eq!(busy.reply().status, 200);
    assert_eq!(busy.ok("history_summary", json!({}))["revision"], 0);
}

#[test]
fn a_running_frame_export_stops_when_cancelled_and_removes_its_files() {
    let host = started();
    let mut client = Client::new(host.port);
    client.ok("node_create", json!({"className": "Camera"}));
    client.ok("animation_create", json!({"name": "Long"}));
    let folder = host.config.join("frames");
    std::fs::create_dir(&folder).unwrap();
    let count = || std::fs::read_dir(&folder).unwrap().count();
    let export = json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "export_frames",
        "arguments": {"path": folder.join("a.png"), "animation": "Long", "loops": 6}}});
    let mut running = Client::new(host.port);
    running.send(request("POST", "/mcp", "", &export.to_string()).as_bytes());
    let deadline = Instant::now() + PATIENCE;
    while count() < 2 {
        assert!(Instant::now() < deadline, "the export made no files");
        thread::sleep(Duration::from_millis(5));
    }
    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 6}});
    assert_eq!(client.mcp("", cancel).status, 204);
    assert_eq!(running.reply().json()["result"]["structuredContent"]["error"]["code"], "cancelled");
    assert_eq!(count(), 0);
}

#[test]
fn an_event_stream_resumes_where_the_client_stopped() {
    let host = started();
    let mut client = Client::new(host.port);
    let open = |headers: &str, query: &str| {
        let mut stream = Client::new(host.port);
        stream.send(request("GET", &format!("/api/events{query}"), headers, "").as_bytes());
        let head = stream.head();
        assert!(head.starts_with("HTTP/1.1 200 ") && head.contains("\r\nContent-Type: text/event-stream\r\n"), "{head}");
        stream
    };
    let event = |stream: &mut Client| {
        let mut text = String::new();
        while !text.ends_with("\n\n") {
            assert!(stream.0.read_line(&mut text).unwrap() > 0);
        }
        let mut lines = text.lines();
        let id: u64 = lines.next().unwrap().strip_prefix("id: ").unwrap().parse().unwrap();
        let kind = lines.next().unwrap().strip_prefix("event: ").unwrap().to_owned();
        let data: Value = serde_json::from_str(lines.next().unwrap().strip_prefix("data: ").unwrap()).unwrap();
        assert_eq!((&data["seq"], &data["type"]), (&json!(id), &json!(kind)));
        (id, kind, data["revision"].clone())
    };
    let mut live = open("", "");
    for _ in 0..3 {
        client.ok("parameter_create", parameter());
    }
    let first = event(&mut live);
    assert_eq!((first.1.as_str(), &first.2), ("document", &json!(1)));
    let second = event(&mut live);
    drop(live);
    let mut resumed = open(&format!("Last-Event-ID: {}\r\n", first.0), "");
    assert_eq!(event(&mut resumed), second);
    assert_eq!(event(&mut resumed).2, 3);
    let mut resumed = open("", &format!("?since={}", second.0));
    assert_eq!(event(&mut resumed).2, 3);
    let (_, kind, _) = event(&mut open("", "?since=99999"));
    assert_eq!(kind, "reset");
}

/// Nobody calls while the job runs, so only the host's own tick can notice its end.
#[cfg(unix)]
#[test]
fn a_job_that_ends_by_itself_is_announced() {
    use std::os::unix::fs::PermissionsExt;
    let host = started();
    let (script, sound) = (host.config.join("rhubarb"), host.config.join("sound.wav"));
    std::fs::write(&script, "#!/bin/sh\nsleep 1\nexit 1\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    // One silent 16-bit sample at 8 kHz.
    std::fs::write(&sound, b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0").unwrap();
    let mut client = Client::new(host.port);
    let arguments = json!({"path": sound}).to_string();
    let reply = client.request("POST", "/api/animation_motionsync_start", "User-Agent: starter\r\n", &arguments);
    assert_eq!(reply.status, 200, "{}", reply.json());
    let mut wait = |since: &Value| client.ok("wait_for_change", json!({"sinceSeq": since, "types": ["job"], "timeoutMs": 20000}));
    let found = wait(&json!(0));
    let event = &found["events"][0];
    assert_eq!((&event["job"], &event["state"], &event["client"]), (&json!("motionsync:1"), &json!("running"), &json!("starter")));
    let found = wait(&found["seq"]);
    let event = &found["events"][0];
    assert_eq!((&event["job"], &event["state"], &event["client"]), (&json!("motionsync:1"), &json!("failed"), &json!("")));
}

#[test]
fn a_studio_call_is_answered_without_the_session() {
    let host = started();
    let mut client = Client::new(host.port);
    let reply = client.api("studio_status", json!({}));
    assert_eq!((reply.status, reply.code().as_str()), (503, "studio_offline"));
    let reply = client.mcp("", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "studio_status"}}));
    assert_eq!(reply.json()["result"]["structuredContent"]["error"]["code"], "studio_offline");
}

#[test]
fn many_agents_edit_one_document_and_every_edit_counts() {
    let host = started();
    let port = host.port;
    let _silent: Vec<_> = (0..8).map(|_| Client::new(port)).collect();
    let agents: Vec<_> = (0..8).map(|_| thread::spawn(move || {
        let mut client = Client::new(port);
        (0..10).map(|_| {
            let started = Instant::now();
            client.ok("parameter_create", parameter());
            started.elapsed()
        }).max().unwrap()
    })).collect();
    for agent in agents {
        let slowest = agent.join().unwrap();
        assert!(slowest < Duration::from_secs(5), "{slowest:?}");
    }
    assert_eq!(Client::new(port).ok("history_summary", json!({}))["revision"], 80);
}

#[test]
fn a_host_announces_itself_and_leaves_nothing_behind_after_host_shutdown() {
    let mut host = host(&[], None);
    let port = host.port;
    let mut line = String::new();
    host.log.read_line(&mut line).unwrap();
    let token_path = host.config.join(format!("mcp-{port}.token"));
    assert_eq!(line.trim(), format!("bearer token written to {}", token_path.display()));
    let token = std::fs::read_to_string(&token_path).unwrap().lines().nth(1).unwrap().to_owned();
    let record_path = host.config.join(format!("mcp-{port}.json"));
    let record: Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    assert_eq!((&record["kind"], &record["pid"], &record["auth"]), (&json!("core"), &json!(host.child.id()), &json!("token-file")));
    assert!(!record.to_string().contains(&token));

    let auth = format!("Authorization: Bearer {token}\r\n");
    let mut client = Client::new(port);
    let mut call = |tool: &str, arguments: Value| client.request("POST", &format!("/api/{tool}"), &auth, &arguments.to_string());
    assert_eq!(call("parameter_create", parameter()).status, 200);
    let refused = call("host_shutdown", json!({}));
    assert_ne!(refused.status, 200);
    assert!(refused.json()["error"]["message"].as_str().unwrap().contains("unsaved changes"), "{}", refused.json());
    assert_eq!(call("host_shutdown", json!({"discardUnsaved": true, "expectedRevision": 0})).code(), "revision_conflict");
    let closed = call("host_shutdown", json!({"discardUnsaved": true, "expectedRevision": 1}));
    assert_eq!((closed.status, closed.header("Connection"), &closed.json()["result"]["closing"]), (200, Some("close"), &json!(true)));
    drop(client);
    assert_eq!(host.child.wait().unwrap().code(), Some(0));
    assert!(!token_path.exists() && !record_path.exists());
}

#[test]
fn the_core_profile_of_the_host_shortens_every_list() {
    let host = host(&["--tools", "core"], Some(TOKEN));
    let mut client = Client::new(host.port);
    let listed = client.request("GET", "/api", "", "").json();
    let over_mcp = client.mcp("", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).json();
    for tools in [&listed["result"]["tools"], &over_mcp["result"]["tools"]] {
        let names: Vec<_> = tools.as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"node_rename") && !names.contains(&"history_clear"), "{names:?}");
    }
    assert_eq!(client.request("GET", "/api/history_clear", "", "").status, 200, "a tool that is not listed can be read");
    assert_eq!(client.api("history_clear", json!({})).status, 200, "and called");
}
