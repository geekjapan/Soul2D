//! The `njc` binary: exit status, output and errors, against `soul2d-core` and against small fake hosts for the
//! routes and refusals that need another host.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const NJC: &str = env!("CARGO_BIN_EXE_njc");
const CORE: &str = env!("CARGO_BIN_EXE_soul2d-core");

/// A config directory of its own, removed afterwards.
struct Config(PathBuf);

impl Config {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("soul2d-njc-cli-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn command(&self, program: impl AsRef<Path>) -> Command {
        let mut command = Command::new(program.as_ref());
        command.env("INOCHI_CONFIG_PATH", &self.0).env_remove("SOUL2D_MCP_URL").env_remove("SOUL2D_MCP_BEARER");
        command.stdin(Stdio::null());
        command
    }

    fn njc(&self, args: &[&str]) -> Ran {
        Ran::from(self.command(NJC).args(args).output().unwrap())
    }

    fn njc_with_input(&self, args: &[&str], input: &[u8]) -> Ran {
        let mut child = self.command(NJC).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().unwrap();
        // njc may stop reading early, for example at its size limit.
        let _ = child.stdin.take().unwrap().write_all(input);
        Ran::from(child.wait_with_output().unwrap())
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }

    /// Writes the file with which `fake` would announce itself.
    fn announce(&self, fake: &Fake, kind: &str, title: &str) {
        let address = fake.address.to_string();
        let record = json!({"schema": 1, "kind": kind, "pid": fake.pid, "address": address,
            "url": format!("http://{address}/mcp"), "auth": "none", "version": "1.2.3", "title": title,
            "startedAt": "2026-12-23T10:00:00Z"});
        std::fs::write(self.0.join(format!("mcp-{}.json", fake.address.port())), record.to_string()).unwrap();
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Ran {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

impl From<Output> for Ran {
    fn from(output: Output) -> Self {
        let text = |bytes| String::from_utf8(bytes).unwrap();
        Self { status: output.status.code(), stdout: text(output.stdout), stderr: text(output.stderr) }
    }
}

impl Ran {
    fn json(&self) -> Value {
        assert_eq!(self.status, Some(0), "{self:?}");
        serde_json::from_str(&self.stdout).unwrap_or_else(|_| panic!("{self:?}"))
    }

    /// The run failed with `status`, wrote nothing to stdout, and its stderr has all of `parts`.
    fn failed(&self, status: i32, parts: &[&str]) {
        assert_eq!((self.status, self.stdout.as_str()), (Some(status), ""), "{self:?}");
        for part in parts {
            assert!(self.stderr.contains(part), "{part:?} is not in {self:?}");
        }
    }
}

/// `soul2d-core --mcp-port 0`, with the token file in the config directory.
struct Core(Child, String);

impl Core {
    fn start(config: &Config) -> Self {
        let mut child = config.command(CORE).args(["--mcp-port", "0"]).stderr(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let line = lines.next().unwrap().unwrap();
        let port = line.trim_end_matches("/mcp").rsplit(':').next().unwrap().to_owned();
        assert!(lines.next().unwrap().unwrap().starts_with("bearer token written to"));
        Self(child, port)
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Clone, Debug)]
struct Request {
    /// Method and path.
    line: String,
    head: String,
    body: Value,
}

enum Reply {
    Json(u16, Value),
    /// These lines of an event stream, then the end of the connection.
    Events(&'static str),
    /// Nothing until the client goes away.
    Silence,
    /// The reply, and the host is gone.
    Last(Value),
}

/// A host that answers from `handler` and `/health` by itself.
struct Fake {
    address: SocketAddr,
    pid: u32,
    seen: Arc<Mutex<Vec<Request>>>,
}

impl Fake {
    fn start(kind: &'static str, handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        Self::with_pid(kind, std::process::id(), handler)
    }

    fn with_pid(kind: &'static str, pid: u32, handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let ended = Arc::new(AtomicUsize::new(0));
        let (log, handler) = (seen.clone(), Arc::new(handler));
        thread::spawn(move || for stream in listener.incoming() {
            if ended.load(Ordering::SeqCst) == 1 {
                return;
            }
            let (log, handler, ended, mut stream) = (log.clone(), handler.clone(), ended.clone(), stream.unwrap());
            thread::spawn(move || {
                let Some(request) = read_request(&mut stream) else { return };
                let mut json = |status: u16, body: Value| {
                    let body = if body.is_null() { String::new() } else { body.to_string() };
                    let _ = write!(stream, "HTTP/1.1 {status} Status\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                };
                if request.line == "GET /health" {
                    return json(200, json!({"service": "soul2d", "kind": kind, "version": "1.2.3", "pid": pid}));
                }
                log.lock().unwrap().push(request.clone());
                match handler(&request) {
                    Reply::Json(status, body) => json(status, body),
                    Reply::Last(body) => {
                        ended.store(1, Ordering::SeqCst);
                        json(200, body);
                    }
                    Reply::Events(lines) => {
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n{lines}");
                    }
                    Reply::Silence => {
                        let _ = stream.read(&mut [0; 1]);
                    }
                }
            });
        });
        Self { address, pid, seen }
    }

    fn port(&self) -> String {
        self.address.port().to_string()
    }

    /// The bodies of the requests so far.
    fn bodies(&self) -> Vec<Value> {
        self.seen.lock().unwrap().iter().map(|request| request.body.clone()).collect()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if reader.read_line(&mut head).ok()? == 0 {
            return None;
        }
    }
    let length = head.lines().find_map(|line| line.strip_prefix("Content-Length: ")).map_or(0, |text| text.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let line = head.lines().next().unwrap().rsplit_once(' ').unwrap().0.to_owned();
    Some(Request { line, head, body: serde_json::from_slice(&body).unwrap_or_default() })
}

/// The JSON-RPC reply to `request`.
fn rpc(request: &Request, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": request.body["id"], "result": result})
}

fn tool_result(structured: Value) -> Value {
    json!({"isError": false, "content": [{"type": "text", "text": structured.to_string()}], "structuredContent": structured})
}

fn refusal(code: &str, message: &str, details: Value) -> Value {
    json!({"isError": true, "content": [{"type": "text", "text": message}],
        "structuredContent": {"error": {"code": code, "message": message, "details": details}}})
}

/// A host whose every tool answers with its own name and arguments.
fn echo(kind: &'static str) -> Fake {
    Fake::start(kind, |request| Reply::Json(200, rpc(request, tool_result(request.body["params"].clone()))))
}

#[test]
fn call_sends_text_and_json_and_prints_the_plain_result() {
    let config = Config::new();
    let core = Core::start(&config);
    let port = ["--port", &core.1];
    let run = |args: &[&str]| config.njc(&[&port, args].concat());

    let created = run(&["call", "node_create", "className=Node"]).json();
    let id = format!("id:={}", created["created"][0]["uuid"]);
    // Options may stand after the command.
    let renamed = config.njc(&["call", "node_rename", &id, "name=Head = 1", "--port", &core.1]).json();
    assert_eq!(renamed["name"], "Head = 1");
    // An array comes as text over MCP and is JSON here.
    assert_eq!(run(&["call", "nodes_list"]).json()["items"][1]["name"], "Head = 1");
    assert_eq!(run(&["tools", "call", "nodes_list", "--result"]).json()[1]["name"], "Head = 1");

    run(&["call", "node_rename", &id]).failed(1, &["invalid_argument: ", "name", "njc tools describe node_rename"]);
    let text = run(&["call", "node_rename", "id=2", "name=Neck"]);
    text.failed(1, &["id=2 sent text. If id is not text, write id:=2"]);
    run(&["call", "no_such_tool"]).failed(1, &["unknown_tool: ", "njc tools search"]);
}

#[test]
fn a_refused_tools_call_prints_the_response_and_exits_1() {
    let config = Config::new();
    let core = Core::start(&config);
    let call = ["--port", &core.1, "tools", "call", "open", "--json", "{\"path\":\"/no/such/file.inx\"}"];
    let refused = config.njc(&call);
    let response: Value = serde_json::from_str(&refused.stdout).unwrap();
    assert_eq!(response["result"]["isError"], true);
    let message = response["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(refused.status, Some(1));
    assert!(refused.stderr.contains(message), "{refused:?}");

    let ignored = config.njc(&[&["--ignore-tool-error"], call.as_slice()].concat());
    assert_eq!((ignored.status, ignored.stdout, ignored.stderr.as_str()), (Some(0), refused.stdout, ""));
    config.njc(&["--port", &core.1, "resources", "read", "resource://soul2d/none"]).failed(1, &["njc: MCP error: "]);
}

#[test]
fn a_closed_pipe_ends_njc_quietly_with_the_status_of_the_call() {
    let config = Config::new();
    let core = Core::start(&config);
    for (args, status) in [(["tools", "list"].as_slice(), 0), (&["tools", "call", "open"], 1)] {
        let mut child = config.command(NJC).args(["--port", &core.1]).args(args)
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        drop(child.stdout.take());
        let ran = Ran::from(child.wait_with_output().unwrap());
        assert_eq!(ran.status, Some(status), "{ran:?}");
        assert!(!ran.stderr.contains("panicked") && !ran.stderr.to_lowercase().contains("pipe"), "{ran:?}");
        assert_eq!(ran.stderr.is_empty(), status == 0, "{ran:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn output_that_cannot_be_written_is_an_error_that_says_the_command_ran() {
    let config = Config::new();
    let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let ran = Ran::from(config.command(NJC).args(["--port", &echo("core").port(), "call", "x"]).stdout(full)
        .stderr(Stdio::piped()).spawn().unwrap().wait_with_output().unwrap());
    ran.failed(1, &["cannot write the output", "The command itself ran"]);
}

#[test]
fn a_wrong_command_line_exits_2_and_says_what_is_right() {
    let config = Config::new();
    let missing = config.path("none/shot.png");
    for (args, part) in [
        (["call"].as_slice(), "requires a tool name"),
        (&["call", "x", "word"], "key=text or key:=json"),
        (&["call", "x", "id:=abc"], "id=... sends text"),
        (&["call", "x", "id=1", "id:=2"], "id is given twice"),
        (&["call", "x", "=1"], "no key"),
        (&["call", "x", "--json", "[1]"], "needs an object"),
        (&["call", "x", "--json", "{}", "--json", "{}"], "given twice"),
        (&["call", "x", "--json", "@/no/such/file"], "/no/such/file"),
        (&["call", "x", "--save-image", &missing], "folder of --save-image"),
        (&["call", "x", "--result"], "--result belongs to tools call"),
        (&["call", "x", "--save"], "belong to --project"),
        (&["call", "x", "--port", "1", "--project", "a.inx"], "choose one"),
        (&["wait", "--types", "document,no"], "document,pose"),
        (&["stop", "--project", "a.inx"], "needs an HTTP host"),
        (&["--stdio", "server", "call", "x"], "`--`"),
        (&["--timeout", "-1", "call", "x"], "--timeout needs seconds"),
        (&["start", "browser"], "core, editor or studio"),
        (&["start", "core", "--host", "0.0.0.0"], "follow `--`"),
        (&["start", "core", "--project", "a.inx"], "follow `--`"),
        (&["launch"], "unknown command"),
        (&["open"], "open requires studio"),
        (&["open", "core"], "open requires studio"),
        (&["open", "studio", "--kind", "studio"], "takes only --port"),
        (&["call", "x", "--lauch"], "unknown option: --lauch"),
        (&[], "--help"),
    ] {
        config.njc(args).failed(2, &["njc: ", part, "--help"]);
    }
    let version = config.njc(&["--version"]);
    assert_eq!((version.status, version.stdout), (Some(0), format!("njc {}\n", env!("CARGO_PKG_VERSION"))));
}

#[test]
fn arguments_come_from_a_file_or_standard_input_and_words_win() {
    let config = Config::new();
    let fake = echo("core");
    let port = fake.port();
    let file = config.path("arguments.json");
    std::fs::write(&file, r#"{"a": 1, "b": {"c": [2]}}"#).unwrap();
    let from_file = config.njc(&["--port", &port, "call", "x", "a=text", "--json", &format!("@{file}")]).json();
    assert_eq!(from_file, json!({"name": "x", "arguments": {"a": "text", "b": {"c": [2]}}}));
    // More than an operating system takes in one argument.
    let long = "x".repeat(300_000);
    let input = json!({"long": long}).to_string();
    let from_input = config.njc_with_input(&["--port", &port, "tools", "call", "x", "--json", "-"], input.as_bytes()).json();
    assert_eq!(from_input["result"]["structuredContent"]["arguments"]["long"], long);
    let too_long = vec![b' '; 8 * 1024 * 1024 + 1];
    config.njc_with_input(&["--port", &port, "call", "x", "--json", "-"], &too_long).failed(2, &["larger than 8 MiB"]);
}

#[test]
fn call_speaks_the_modern_protocol_and_shows_the_whole_error() {
    let config = Config::new();
    let fake = Fake::start("core", |request| Reply::Json(200, match request.body["params"]["name"].as_str() {
        Some("lost") => json!({"jsonrpc": "2.0", "id": request.body["id"], "error": {"code": -32602,
            "message": "unknown tool: lost", "data": {"code": "unknown_tool", "suggestions": ["list"]}}}),
        Some("other") => rpc(request, refusal("invalid_argument", "unknown argument", json!({"unknown": ["b"]}))),
        Some("edit") => rpc(request, refusal("revision_conflict", "model edit revision conflict", json!({"actual": 9}))),
        _ => rpc(request, tool_result(json!({"revision": 3}))),
    }));
    let port = fake.port();
    assert_eq!(config.njc(&["--port", &port, "call", "x", "--full", "a:=1"]).json(), json!({"revision": 3}));
    {
        let seen = fake.seen.lock().unwrap();
        let [request] = seen.as_slice() else { panic!("{seen:?}") };
        assert_eq!(request.line, "POST /mcp");
        assert!(request.head.contains("\r\nMCP-Protocol-Version: 2025-06-18\r\nUser-Agent: njc\r\n"), "{}", request.head);
        assert_eq!(request.body["params"], json!({"name": "x", "arguments": {"a": 1, "reply": "full"}}));
    }
    let edit = config.njc(&["--port", &port, "call", "edit"]);
    edit.failed(1, &["revision_conflict: model edit revision conflict\n", "details: {\"actual\":9}\n", "expectedRevision"]);
    let edit = config.njc(&["--port", &port, "--json-errors", "call", "edit"]);
    let error: Value = serde_json::from_str(&edit.stderr).unwrap();
    assert_eq!((edit.status, &error["code"], &error["details"]["actual"]), (Some(1), &json!("revision_conflict"), &json!(9)));
    assert!(error["next"].is_string(), "{error}");
    let other = config.njc(&["--port", &port, "call", "other", "b=1"]);
    other.failed(1, &["njc tools describe other"]);
    assert!(!other.stderr.contains("b:="), "{other:?}");
    config.njc(&["--port", &port, "call", "lost"]).failed(1, &["unknown_tool: ", "{\"suggestions\":[\"list\"]}"]);
}

#[test]
fn pictures_are_saved_or_described_but_never_printed() {
    let config = Config::new();
    let fake = Fake::start("core", |request| {
        let count = request.body["params"]["arguments"]["count"].as_u64().unwrap() as usize;
        let pictures = [("image/png", "Zmlyc3Q="), ("image/jpeg", "c2Vjb25kLg==")];
        let content: Vec<Value> = pictures[..count].iter()
            .map(|(kind, data)| json!({"type": "image", "mimeType": kind, "data": data})).collect();
        Reply::Json(200, rpc(request, json!({"isError": false, "content": content, "structuredContent": {"width": 4}})))
    });
    let port = fake.port();
    let shot = config.path("shot.png");
    let saved = config.njc(&["--port", &port, "call", "render", "count:=2", "--save-image", &shot]).json();
    let second = config.path("shot-2.png");
    assert_eq!(saved, json!({"width": 4, "images": [{"mimeType": "image/png", "bytes": 5, "saved": shot},
        {"mimeType": "image/jpeg", "bytes": 7, "saved": second}]}));
    assert_eq!((std::fs::read(&shot).unwrap(), std::fs::read(&second).unwrap()), (b"first".into(), b"second.".into()));
    let told = config.njc(&["--port", &port, "call", "render", "count:=1"]).json();
    assert_eq!(told, json!({"width": 4, "images": [{"mimeType": "image/png", "bytes": 5}]}));
    config.njc(&["--port", &port, "call", "render", "count:=0", "--save-image", &shot])
        .failed(1, &["no picture", "The tool itself succeeded"]);
}

#[test]
fn tools_are_described_and_found_by_words() {
    let config = Config::new();
    let fake = Fake::start("studio", |request| {
        let mut tools = json!([
            {"name": "blink", "title": "Close the eyes", "description": "Shuts both. For a moment.", "inputSchema": {"required": ["ms"]}},
            {"name": "eye_scale", "description": "Resize.", "inputSchema": {}},
            {"name": "render", "description": "Draw what an eye sees.", "inputSchema": {}},
        ]);
        if !request.head.contains("MCP-Protocol-Version") {
            tools.as_array_mut().unwrap().push(json!({"name": "OldCommand", "inputSchema": {}}));
        }
        Reply::Json(200, rpc(request, json!({"tools": tools})))
    });
    let port = fake.port();
    let found = config.njc(&["--port", &port, "tools", "search", "EYE", "close"]).json();
    // Both words first, then the word in the name before the word in the description.
    let names: Vec<&str> = found["items"].as_array().unwrap().iter().map(|item| item["name"].as_str().unwrap()).collect();
    assert_eq!((names, &found["total"]), (vec!["blink", "eye_scale", "render"], &json!(3)));
    assert_eq!(found["items"][0], json!({"name": "blink", "summary": "Shuts both.", "required": ["ms"]}));
    let described = config.njc(&["--port", &port, "tools", "describe", "OldCommand", "blink"]).json();
    assert_eq!((&described[0]["name"], &described[1]["title"]), (&json!("OldCommand"), &json!("Close the eyes")));
    config.njc(&["--port", &port, "tools", "describe", "eye_size"]).failed(1, &["no tool eye_size", "Similar: eye_scale"]);
}

#[test]
fn wait_repeats_until_something_changes_or_the_time_is_up() {
    let config = Config::new();
    let rounds = AtomicUsize::new(0);
    let fake = Fake::start("core", move |request| {
        let changed = rounds.fetch_add(1, Ordering::SeqCst) == 1;
        let events = if changed { json!([{"seq": 8, "type": "document"}]) } else { json!([]) };
        Reply::Json(200, rpc(request, tool_result(json!({"seq": 7, "events": events, "reset": false, "timedOut": !changed}))))
    });
    let port = fake.port();
    let changed = config.njc(&["--port", &port, "wait", "--types", "document,draft"]).json();
    assert_eq!(changed["events"][0]["seq"], 8);
    let arguments: Vec<Value> = fake.bodies().iter().map(|body| body["params"]["arguments"].clone()).collect();
    assert_eq!(arguments, [json!({"types": ["document", "draft"], "timeoutMs": 25000}),
        json!({"types": ["document", "draft"], "timeoutMs": 25000, "sinceSeq": 7})]);
    let quiet = config.njc(&["--port", &port, "wait", "--timeout", "0.2"]);
    assert_eq!(quiet.status, Some(3));
    assert_eq!(serde_json::from_str::<Value>(&quiet.stdout).unwrap()["timedOut"], true);
    let studio = Fake::start("studio", |request| {
        Reply::Json(200, rpc(request, refusal("unknown_tool", "unknown tool: wait_for_change", json!({}))))
    });
    config.njc(&["--port", &studio.port(), "wait"]).failed(1, &["studio_wait"]);
}

#[test]
fn events_print_one_json_line_each_until_the_stream_ends() {
    let config = Config::new();
    let fake = Fake::start("core", |request| {
        assert_eq!(request.line, "GET /api/events");
        Reply::Events("id: 1\nevent: document\ndata: {\"seq\":1,\"type\":\"document\"}\n\n: still here\n\n\
            data: {\"seq\":2,\"type\":\"pose\"}\n\ndata: {\"seq\":9,\"type\":\"reset\"}\n\n")
    });
    let all = config.njc(&["--port", &fake.port(), "events"]);
    assert_eq!(all.stdout, "{\"seq\":1,\"type\":\"document\"}\n{\"seq\":2,\"type\":\"pose\"}\n{\"seq\":9,\"type\":\"reset\"}\n");
    assert_eq!(all.status, Some(3), "{all:?}");
    assert!(all.stderr.contains("the event stream ended"), "{all:?}");
    // A reader has to know that events are missing, whatever it asked for.
    let some = config.njc(&["--port", &fake.port(), "events", "--types", "pose"]);
    assert_eq!(some.stdout, "{\"seq\":2,\"type\":\"pose\"}\n{\"seq\":9,\"type\":\"reset\"}\n");

    let silent = Fake::start("core", |_| Reply::Silence);
    let ended = config.njc(&["--port", &silent.port(), "events", "--timeout", "0.3"]);
    assert_eq!((ended.status, ended.stdout.as_str()), (Some(0), ""), "{ended:?}");
    let studio = Fake::start("studio", |_| {
        Reply::Json(404, json!({"ok": false, "error": {"code": "not_found", "message": "no such route", "details": {}}}))
    });
    config.njc(&["--port", &studio.port(), "events"]).failed(3, &["studio_wait"]);
}

#[test]
fn a_timeout_exits_3_and_cancels_the_call() {
    let config = Config::new();
    let fake = Fake::start("core", |request| match request.body["method"].as_str() {
        Some("notifications/cancelled") => Reply::Json(202, Value::Null),
        _ => Reply::Silence,
    });
    let began = Instant::now();
    config.njc(&["--port", &fake.port(), "--timeout", "0.3", "call", "slow"]).failed(3, &["no reply in time", "--timeout"]);
    assert!(began.elapsed() < Duration::from_secs(10));
    let [call, cancel] = fake.bodies().try_into().unwrap();
    assert_eq!(cancel["method"], "notifications/cancelled");
    assert!(call["id"].is_string() && cancel["params"]["requestId"] == call["id"], "{call} {cancel}");
}

#[test]
fn a_host_that_is_missing_or_wants_another_token_exits_3() {
    let config = Config::new();
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    config.njc(&["--port", &closed, "call", "x"]).failed(3, &["no Soul2D host answers", "njc hosts", "njc start core"]);
    let core = Core::start(&config);
    config.njc(&["--port", &core.1, "--bearer", "wrong", "call", "nodes_list"])
        .failed(3, &["401 Unauthorized", &format!("mcp-{}.token", core.1), "--bearer"]);
    let busy = Fake::start("core", |_| {
        Reply::Json(503, json!({"ok": false, "error": {"code": "busy", "message": "64 connections", "details": {}}}))
    });
    config.njc(&["--port", &busy.port(), "call", "x"]).failed(3, &["503", "64 connections", "repeat"]);
}

#[test]
fn hosts_are_listed_and_chosen_by_kind_or_when_only_one_runs() {
    let config = Config::new();
    let none = config.njc(&["hosts"]);
    assert_eq!(none.status, Some(0));
    assert!(none.stdout.contains("njc start core"), "{none:?}");
    assert_eq!(config.njc(&["hosts", "--json"]).json(), json!([]));

    let named = |kind: &'static str, name: &'static str| {
        Fake::start(kind, move |request| Reply::Json(200, rpc(request, tool_result(json!({"host": name})))))
    };
    let host = |args: &[&str]| config.njc(&[&["call", "who"], args].concat()).json()["host"].as_str().unwrap().to_owned();
    let studio = named("studio", "studio");
    config.announce(&studio, "studio", "");
    assert_eq!(host(&[]), "studio", "the only host");
    let core = named("core", "first");
    config.announce(&core, "core", "face.inx");
    assert_eq!(host(&[]), "first", "a Studio is not chosen unasked");
    assert_eq!(host(&["--kind", "studio"]), "studio");
    assert_eq!(host(&["--port", &studio.port()]), "studio");
    config.njc(&["call", "who", "--kind", "editor"]).failed(3, &["no editor runs", "njc start editor"]);

    let other = named("core", "second");
    config.announce(&other, "core", "body.inx");
    config.njc(&["call", "who"]).failed(3, &["several hosts run", "face.inx", "body.inx", &other.port(), "--port"]);
    let listed = config.njc(&["hosts", "--json"]).json();
    assert_eq!(listed.as_array().unwrap().len(), 3);
    let table = config.njc(&["hosts"]).stdout;
    let line = table.lines().find(|line| line.contains("face.inx")).unwrap();
    assert!(line.starts_with("core ") && line.contains(&core.address.to_string()), "{line}");
}

#[test]
fn each_host_gets_the_bearer_it_announced() {
    let config = Config::new();
    let fake = echo("core");
    let port = fake.address.port();
    // This host listens on every address and is reached over loopback.
    let everywhere = format!("0.0.0.0:{port}");
    std::fs::write(config.0.join(format!("mcp-{port}.token")), format!("{everywhere}\nfrom-file\n")).unwrap();
    for (auth, words, sent) in [
        ("token-file", [].as_slice(), Some("from-file")),
        ("env", &[], Some("from-env")),
        ("none", &[], None),
        ("token-file", &["--bearer", "given"], Some("given")),
    ] {
        let record = json!({"schema": 1, "kind": "core", "pid": fake.pid, "address": everywhere, "url": "", "auth": auth,
            "version": "1", "title": "", "startedAt": ""});
        std::fs::write(config.0.join(format!("mcp-{port}.json")), record.to_string()).unwrap();
        let ran = config.command(NJC).env("SOUL2D_MCP_BEARER", "from-env").args(["call", "x"]).args(words).output().unwrap();
        assert!(ran.status.success(), "{ran:?}");
        let request = fake.seen.lock().unwrap().pop().unwrap();
        let bearer = request.head.lines().find_map(|line| line.strip_prefix("Authorization: Bearer "));
        assert_eq!(bearer, sent, "{auth}");
        assert!(request.head.contains(&format!("\r\nHost: 127.0.0.1:{port}\r\n")), "{}", request.head);
    }
}

#[test]
fn stop_shows_the_refusal_of_a_studio_and_leaves_it_running() {
    let config = Config::new();
    // The pid of a process that would notice a signal.
    let mut child = config.command(CORE).arg("--mcp").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let studio = Fake::with_pid("studio", child.id(), |request| {
        Reply::Json(200, rpc(request, refusal("paused_by_operator", "A person paused the agent", json!({}))))
    });
    config.announce(&studio, "studio", "");
    config.njc(&["stop"]).failed(1, &["paused_by_operator: A person paused the agent", "The Studio still runs", "Quit on the desk"]);
    let [call] = studio.bodies().try_into().unwrap();
    assert_eq!(call["params"], json!({"name": "studio_quit", "arguments": {}}));
    assert!(child.try_wait().unwrap().is_none(), "njc ended the host by force");
    drop(child.stdin.take());
    child.wait().unwrap();
}

#[test]
fn stop_asks_each_kind_with_its_own_tool_and_waits_for_the_end() {
    for (kind, tool) in [("core", "host_shutdown"), ("editor", "editor_quit"), ("studio", "studio_quit")] {
        let config = Config::new();
        let fake = Fake::start(kind, |request| Reply::Last(rpc(request, tool_result(json!({"accepted": true})))));
        // Not announced: `/health` tells the kind.
        let stopped = config.njc(&["stop", "--port", &fake.port()]).json();
        assert_eq!((&stopped["stopped"], &stopped["pid"]), (&json!(kind), &json!(fake.pid)));
        assert_eq!(fake.bodies()[0]["params"]["name"], tool);
        assert!(TcpStream::connect(fake.address).is_err(), "njc returned before the host had ended");
    }
}

#[test]
fn stop_does_not_take_a_host_that_was_slow_to_answer_for_a_new_one() {
    let config = Config::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = Fake { address: listener.local_addr().unwrap(), pid: std::process::id(), seen: Arc::default() };
    config.announce(&host, "core", "");
    thread::spawn(move || for (index, stream) in listener.incoming().enumerate() {
        let mut stream = stream.unwrap();
        let Some(request) = read_request(&mut stream) else { continue };
        let body = match request.line.as_str() {
            // The second question for the state gets no answer.
            "GET /health" if index == 1 => continue,
            "GET /health" => json!({"kind": "core", "pid": std::process::id()}),
            _ => rpc(&request, tool_result(json!({"accepted": true}))),
        }.to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    });
    config.njc(&["stop", "--timeout", "1"]).failed(3, &["accepted the request but still runs", "njc hosts"]);
}

/// `njc` in a folder with a stand-in for `soul2d-core`. Another process writes the files: a descriptor of this one
/// that a parallel test inherits while it starts a program would make them "text file busy".
#[cfg(unix)]
fn njc_beside(config: &Config, script: &str) -> PathBuf {
    let folder = config.0.join("bin");
    std::fs::create_dir_all(&folder).unwrap();
    let made = Command::new("sh").current_dir(&folder)
        .args(["-c", "cp \"$0\" njc && printf '#!/bin/sh\\n%s\\n' \"$1\" > soul2d-core && chmod 755 soul2d-core", NJC, script])
        .status().unwrap();
    assert!(made.success());
    folder.join("njc")
}

#[cfg(unix)]
#[test]
fn start_waits_for_the_host_and_leaves_it_running() {
    // The stand-in writes its pid and arguments and waits; the test then answers and announces in its place.
    for (kind, script, expected) in [
        ("core", "echo $$ > \"$INOCHI_CONFIG_PATH/pid\"; echo \"$@\" > \"$INOCHI_CONFIG_PATH/arguments\"; exec sleep 60",
            "--mcp-port 0 --project a b.inx"),
        // The Studio is a child of the process njc starts, and names its own pid.
        ("studio", "sleep 60 & echo $! > \"$INOCHI_CONFIG_PATH/pid\"; echo \"$@\" > \"$INOCHI_CONFIG_PATH/arguments\"
            echo \"{\\\"port\\\":1,\\\"pid\\\":$!}\"; wait", "--studio --mcp-http --announce --port 0 --project a b.inx"),
    ] {
        let config = Config::new();
        let njc = njc_beside(&config, script);
        let starting = config.command(&njc).args(["start", kind, "--", "--project", "a b.inx"])
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let pid: u32 = loop {
            match std::fs::read_to_string(config.0.join("pid")).map(|text| text.trim().parse()) {
                Ok(Ok(pid)) => break pid,
                _ => assert!(Instant::now() < deadline, "the host was not started"),
            }
            thread::sleep(Duration::from_millis(20));
        };
        let fake = Fake::with_pid(kind, pid, |_| Reply::Silence);
        config.announce(&fake, kind, "b.inx");
        let host = Ran::from(starting.wait_with_output().unwrap()).json();
        assert_eq!((&host["pid"], &host["kind"], &host["address"]),
            (&json!(pid), &json!(kind), &json!(fake.address.to_string())));
        assert_eq!(std::fs::read_to_string(config.0.join("arguments")).unwrap().trim(), expected);
        assert!(std::fs::read_dir(config.0.join("logs")).unwrap().count() == 1);
        let group = |pid: u32| {
            String::from_utf8(Command::new("ps").args(["-o", "pgid=", "-p", &pid.to_string()]).output().unwrap().stdout).unwrap()
        };
        assert_ne!(group(pid), group(std::process::id()), "Ctrl-C in the terminal of njc would end the host");
        let ended = Command::new("kill").arg(pid.to_string()).status().unwrap();
        assert!(ended.success(), "the host ended together with njc");
    }
}

#[cfg(unix)]
#[test]
fn start_reports_what_a_host_said_before_it_ended() {
    let config = Config::new();
    let njc = njc_beside(&config, "echo 'cannot listen on port 5' >&2; exit 4");
    let failed = Ran::from(config.command(&njc).args(["start", "core", "--port", "5"]).output().unwrap());
    failed.failed(3, &["ended at once", "cannot listen on port 5", "logs/core-"]);
    let editor = Ran::from(config.command(&njc).args(["start", "editor"]).output().unwrap());
    editor.failed(3, &["soul2d-editor is not beside", "build-rust-core.sh"]);
}

/// The reason stands before the usage of a core and an editor, and at the end of what Python prints.
#[cfg(unix)]
#[test]
fn start_gives_the_reason_and_not_the_end_of_the_help() {
    let config = Config::new();
    let usage = "usage: soul2d-core [options]\n  --help";
    for (script, reason, hidden) in [
        (format!("echo 'soul2d-core: unknown option: --x\n{usage}' >&2; exit 2"), ": unknown option: --x\n", "[options]"),
        ("echo 'usage: soul2d studio [-h]\n\nsoul2d studio: error: no such model' >&2; exit 2".into(), "studio: error: no such model\n", "\0"),
    ] {
        let failed = Ran::from(config.command(njc_beside(&config, &script)).args(["start", "core"]).output().unwrap());
        failed.failed(3, &["ended at once", reason]);
        assert!(!failed.stderr.contains(hidden), "{failed:?}");
    }
    let core = Ran::from(config.command(NJC).args(["start", "core", "--", "--no-such-option"]).output().unwrap());
    core.failed(3, &[": unknown option: --no-such-option\n"]);
    assert!(!core.stderr.contains("--mcp-port"), "{core:?}");
    let started = config.njc(&["start", "core", "--", "--illustration-provider", "local-v1"]).json();
    config.njc(&["stop", "--port", &started["address"].as_str().unwrap().rsplit(':').next().unwrap()]).json();
}

/// The address of the desk is a secret. The person's browser gets it, the output of njc does not.
#[cfg(unix)]
#[test]
fn the_desk_of_a_headless_studio_opens_in_the_browser_and_its_address_stays_secret() {
    use std::os::unix::fs::PermissionsExt;
    let config = Config::new();
    let (browser, page) = (config.path("browser"), config.path("page"));
    std::fs::write(&browser, format!("#!/bin/sh\nprintf %s \"$1\" >'{page}'\n")).unwrap();
    std::fs::set_permissions(&browser, PermissionsExt::from_mode(0o755)).unwrap();
    let open = |args: &[&str]| Ran::from(config.command(NJC).args(["open", "studio"]).args(args).env("BROWSER", &browser).output().unwrap());
    open(&[]).failed(3, &["no studio runs", "njc start studio"]);
    let studio = echo("studio");
    config.announce(&studio, "studio", "");
    open(&["--port", "1"]).failed(3, &["no studio listens on port 1"]);
    let port = studio.port();
    let desk = config.0.join(format!("mcp-{port}.desk"));
    // One with a page of its own has no file, and an address elsewhere is not followed.
    open(&["--port", &port]).failed(3, &["offers no address of its desk", "headless"]);
    for wrong in ["http://evil.example/#desk=hush", "file:///etc/passwd#hush"] {
        std::fs::write(&desk, wrong).unwrap();
        let refused = open(&["--port", &port]);
        refused.failed(3, &["offers no address of its desk"]);
        assert!(!refused.stderr.contains("hush"), "{refused:?}");
    }
    assert!(!Path::new(&page).exists());
    let url = format!("http://{}/#desk=hush", studio.address);
    std::fs::write(&desk, format!("{url}\n")).unwrap();
    for args in [&[][..], &["--port", &port]] {
        let opened = open(args);
        assert_eq!(opened.json(), json!({"opened": "studio", "port": studio.address.port(), "pid": studio.pid}));
        assert_eq!(std::fs::read_to_string(&page).unwrap(), url);
        assert!(!format!("{opened:?}").contains("hush"));
        std::fs::remove_file(&page).unwrap();
    }
    let nothing = Ran::from(config.command(NJC).args(["open", "studio"]).env("BROWSER", "false").env("PATH", "/nowhere").output().unwrap());
    nothing.failed(3, &["Python 3"]);
}

#[test]
fn the_bridge_answers_later_requests_during_a_long_one() {
    let config = Config::new();
    let released = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let gate = released.clone();
    let fake = Fake::start("core", move |request| match request.body["method"].as_str() {
        Some("initialize") => Reply::Json(200, rpc(request, json!({"protocolVersion": "2025-06-18"}))),
        Some("long") => {
            let open = gate.1.wait_timeout_while(gate.0.lock().unwrap(), Duration::from_secs(20), |open| !*open).unwrap();
            Reply::Json(200, rpc(request, json!({"released": *open.0})))
        }
        Some("release") => {
            *gate.0.lock().unwrap() = true;
            gate.1.notify_all();
            Reply::Json(202, Value::Null)
        }
        _ => Reply::Json(200, rpc(request, json!({}))),
    });
    let mut child = config.command(NJC).args(["bridge", "--port", &fake.port()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || serde_json::from_str::<Value>(&output.next().unwrap().unwrap()).unwrap();
    writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "clientInfo": {"name": "claude code"}}})).unwrap();
    assert_eq!(next()["result"]["protocolVersion"], "2025-06-18");
    writeln!(input, "not JSON").unwrap();
    assert_eq!(next()["error"]["code"], -32700);
    writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": "a", "method": "long"})).unwrap();
    writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": "b", "method": "ping"})).unwrap();
    assert_eq!(next()["id"], "b");
    writeln!(input, "{}", json!({"jsonrpc": "2.0", "method": "release"})).unwrap();
    drop(input);
    // The reply that is still due comes after the end of the input.
    assert_eq!(next(), json!({"jsonrpc": "2.0", "id": "a", "result": {"released": true}}));
    assert_eq!(child.wait().unwrap().code(), Some(0));
    let seen = fake.seen.lock().unwrap();
    assert!(!seen[0].head.contains("MCP-Protocol-Version"));
    for request in &seen[1..] {
        assert!(request.head.contains("\r\nMCP-Protocol-Version: 2025-06-18\r\nUser-Agent: claudecode\r\n"), "{}", request.head);
    }
}

#[test]
fn the_bridge_stays_with_a_busy_host_and_survives_lines_that_are_no_request() {
    let config = Config::new();
    let host = |name: &'static str| Fake::start("core", move |request| match request.body["method"].as_str() {
        None => Reply::Json(200, json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "no request"}})),
        Some("edit") => {
            Reply::Json(503, json!({"ok": false, "error": {"code": "busy", "message": "queue", "details": {}}}))
        }
        _ => Reply::Json(200, rpc(request, json!({"host": name}))),
    });
    let first = host("first");
    config.announce(&first, "core", "");
    let mut child = config.command(NJC).arg("bridge").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut ask = |line: &[u8]| {
        input.write_all(&[line, b"\n"].concat()).unwrap();
        serde_json::from_str::<Value>(&output.next().unwrap().unwrap()).unwrap()
    };
    assert_eq!(ask(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)["result"]["host"], "first");
    let second = host("second");
    config.announce(&second, "core", "");
    assert_eq!(ask(br#"{"jsonrpc":"2.0","id":2,"method":"edit"}"#)["error"]["data"]["code"], "busy");
    assert_eq!(ask(br#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#)["result"]["host"], "first");
    assert_eq!(ask(b"{\"method\":\"\xff\"}")["error"]["code"], -32700);
    input.write_all(b"[{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"ping\"}]\n").unwrap();
    drop(input);
    assert!(output.next().expect("a refused line has an answer").unwrap().contains("-32600"));
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn the_bridge_tells_the_client_what_to_do_and_finds_a_host_that_starts_later() {
    let config = Config::new();
    let mut child = config.command(NJC).args(["bridge", "--kind", "core"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut ping = |id: u32| {
        writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": id, "method": "ping"})).unwrap();
        serde_json::from_str::<Value>(&output.next().unwrap().unwrap()).unwrap()
    };
    let missing = ping(1);
    assert_eq!((&missing["id"], &missing["error"]["data"]["code"]), (&json!(1), &json!("no_host")));
    assert!(missing["error"]["message"].as_str().unwrap().contains("njc start core"), "{missing}");
    let first = Fake::start("core", |request| Reply::Last(rpc(request, json!({"host": 1}))));
    config.announce(&first, "core", "");
    assert_eq!(ping(2)["result"]["host"], 1);
    // The first host ends after one reply, and another one runs elsewhere.
    let _ = TcpStream::connect(first.address);
    while TcpStream::connect(first.address).is_ok() {
        thread::sleep(Duration::from_millis(10));
    }
    let second = Fake::start("core", |request| Reply::Json(200, rpc(request, json!({"host": 2}))));
    config.announce(&second, "core", "");
    assert_eq!(ping(3)["result"]["host"], 2);
    drop(input);
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn a_project_is_edited_without_a_host_and_saved_only_on_request() {
    let config = Config::new();
    let project = config.path("face.inx");
    let mut session = soul2d_core::Session::new();
    assert_eq!(session.handle_request(&json!({"op": "save", "path": project}))["succeeded"], true);
    let original = std::fs::read(&project).unwrap();
    let names = |file: &str| {
        let nodes = config.njc(&["--project", file, "call", "nodes_list"]).json();
        nodes["items"].as_array().unwrap().iter().skip(1).map(|node| node["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    let create = ["--project", &project, "call", "node_create", "className=Node"];

    let unsaved = config.njc(&create);
    assert_eq!(unsaved.status, Some(0));
    assert!(unsaved.stderr.contains("not saved; add --save"), "{unsaved:?}");
    assert_eq!(std::fs::read(&project).unwrap(), original);
    let copy = config.path("copy.inx");
    assert_eq!(config.njc(&[&create[..], &["--save-as", &copy]].concat()).stderr, "");
    assert_eq!((std::fs::read(&project).unwrap(), names(&copy)), (original, vec!["Unnamed Node".to_owned()]));
    assert_eq!(config.njc(&[&create[..], &["--save"]].concat()).status, Some(0));
    assert_eq!(names(&project), ["Unnamed Node"]);
    let video = config.path("video.mp4");
    config.njc(&["--project", &project, "call", "export_video_start", &format!("path={video}")])
        .failed(2, &["goes on after its reply", "soul2d-core export", "njc start core -- --project FILE"]);
    let models = format!("models:={}", json!([project]));
    for call in [&["call", "studio_start", &models][..], &["call", "tool_call", "name=studio_start"]] {
        config.njc(&[&["--project", &project], call].concat()).failed(2, &["the Studio goes on", "njc start studio -- FILE"]);
    }
    config.njc(&["--project", &config.path("none.inx"), "tools", "list"]).failed(1, &["none.inx", "--project opens"]);
}

#[test]
fn a_stdio_server_is_started_asked_and_ended() {
    let config = Config::new();
    let created = config.njc(&["--stdio", CORE, "--mcp", "--", "call", "node_create", "className=Node"]).json();
    assert_eq!(created["created"][0]["type"], "Node");
    config.njc(&["--stdio", CORE, "--help", "--", "call", "x"]).failed(3, &["ended before it replied"]);
    config.njc(&["--stdio", "/no/such/program", "--", "call", "x"]).failed(3, &["cannot start /no/such/program"]);
}
