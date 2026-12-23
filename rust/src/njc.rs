//! The command line of every Soul2D host: MCP over HTTP or stdio, or a project opened in this process.

use crate::api_error::classify;
use crate::caller::Caller;
use crate::host_registry::{self, HostAuth, HostKind, HostRecord};
use crate::Session;
use base64::Engine;
use serde_json::{json, Map, Value};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const USAGE: &str = "Usage:
  njc [options] call <tool> [key=text] [key:=json] [--json <object>|@<file>|-]
  njc [options] tools list | describe <name>... | search <words>...
  njc [options] tools call <name> [--json <object>|@<file>|-]
  njc [options] resources list | templates | read <uri>
  njc [options] prompts list | get <name> [--json <object>]
  njc [options] find <selector>
  njc [options] read <uuid-or-uri>
  njc [options] rpc <method> [--json <params>]
  njc [options] wait [--types a,b]        block until the document or the window changes
  njc [options] events [--types a,b]      print one JSON event per line until interrupted
  njc hosts [--json]                      list the hosts that run on this computer
  njc start core|editor|studio [-- <arguments of the host>...]
  njc open studio [--port <port>]         show the desk of a headless Studio in the browser of this computer
  njc [options] stop                      ask the host to end; it may refuse, and nothing is killed
  njc [options] bridge                    serve stdio MCP and pass it to the HTTP host

Which host (without these: the one on port 8088, else the only one that runs):
  --port <port>       MCP port
  --kind <kind>       core, editor or studio
  --host <host>       MCP host, default 127.0.0.1
  --path <path>       MCP HTTP path, default /mcp
  --url <url>         HTTP MCP endpoint; SOUL2D_MCP_URL is also honored
  --bearer <token>    Authorization bearer token; SOUL2D_MCP_BEARER is also honored. The token that a host wrote to
                      mcp-<port>.token in the config directory is found without it
  --project <file>    no host: open the file here, run the command and exit
  --save, --save-as <file>  with --project: write the document after the command
  --stdio <program> [<argument>...] --  no HTTP: start this stdio MCP server and talk to it

call and tools call:
  key=text sends text. key:=json sends a number, true, false, a list or an object
  --save-image <path>  write the returned picture there; more pictures get -2, -3 before the extension
  --full              call: ask for the full reply instead of the brief one
  --result            tools call: print only the result, as call does
  --ignore-tool-error tools call: exit 0 when the tool refused

Output:
  --json              Alias for the default raw JSON-RPC output
  --summary           Print a human-readable summary for list/template commands
  --json-errors       write errors to stderr as one JSON object
  --timeout <seconds> longest time for the whole command, 0 for no limit. Default 300; start 20; events and
                      bridge no limit
  --version, --help

Exit status: 0 success; 1 the tool refused; 2 wrong usage; 3 no host, connection lost, timeout or unauthorized.
";

/// First MCP version with brief replies, titles and error codes; `call`, `tools describe` and `tools search` speak it.
const MODERN: &str = "2025-06-18";
/// The version of the commands that print the raw JSON-RPC response.
const LEGACY: &str = "2024-11-05";
const DEFAULT_PORT: u16 = 8088;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
/// Tools that start a job on a thread of the session. The end of the session cancels it.
const JOB_TOOLS: [&str; 3] = ["export_video_start", "export_video_probe", "animation_motionsync_start"];
const STUDIO_START: &str = "studio_start";
const MAX_INPUT: u64 = 8 * 1024 * 1024;
const MAX_RESPONSE: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub path: String,
    pub bearer: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub endpoint: Endpoint,
    pub command: Vec<String>,
    pub help: bool,
    pub raw_json: bool,
    pub summary: bool,
    version: bool,
    json_errors: bool,
    /// The address came from the environment, so `--kind` still chooses.
    env_address: bool,
    port_given: bool,
    host_given: bool,
    bearer_given: bool,
    kind: Option<HostKind>,
    /// Zero: no limit.
    timeout: Option<Duration>,
    project: Option<String>,
    save: bool,
    save_as: Option<String>,
    /// The program of `--stdio` and its arguments.
    stdio: Vec<String>,
    /// What follows `--` after `start`.
    server_args: Vec<String>,
    types: Vec<String>,
    save_image: Option<PathBuf>,
    full: bool,
    result: bool,
    ignore_tool_error: bool,
}

/// Why njc ends with a status other than 0, and what to do next.
#[derive(Debug, Clone, PartialEq)]
struct Failure {
    status: i32,
    code: String,
    message: String,
    details: Value,
    next: Option<String>,
    /// The host refused the call; otherwise njc itself failed.
    refused: bool,
}

impl Failure {
    fn new(status: i32, code: &str, message: impl Into<String>) -> Self {
        Self { status, code: code.into(), message: message.into(), details: json!({}), next: None, refused: false }
    }

    fn next(mut self, next: impl Into<String>) -> Self {
        self.next = Some(next.into());
        self
    }

    /// `error` is the object `{code, message, details}` of the contract.
    fn refused(error: &Value, tool: &str) -> Self {
        let code = text(error, "code");
        Self {
            details: error.get("details").cloned().unwrap_or_else(|| json!({})),
            next: next_step(code, tool),
            refused: true,
            ..Self::new(1, code, text(error, "message"))
        }
    }

    fn report(&self, as_json: bool) -> String {
        if as_json {
            let mut error = json!({"code": self.code, "message": self.message, "details": self.details});
            if let Some(next) = &self.next {
                error["next"] = json!(next);
            }
            return format!("{error}\n");
        }
        let mut report = format!("{}: {}\n", if self.refused { &self.code } else { "njc" }, self.message);
        if self.details.as_object().is_some_and(|details| !details.is_empty()) {
            report.push_str(&format!("details: {}\n", self.details));
        }
        if let Some(next) = &self.next {
            report.push_str(&format!("{next}\n"));
        }
        report
    }
}

/// Parsing and command errors: the command line is wrong.
impl From<String> for Failure {
    fn from(message: String) -> Self {
        let next = (!message.contains("--help")).then(|| "`njc --help` shows the commands and options.".to_owned());
        Self { next, ..Self::new(2, "usage", message) }
    }
}

/// The step after a refusal, where the message of the host does not name an njc command.
fn next_step(code: &str, tool: &str) -> Option<String> {
    Some(match code {
        "unknown_tool" => "Find the tool with `njc tools search WORDS`.".into(),
        "invalid_argument" => format!("`njc tools describe {tool}` shows the arguments. key=value sends text; key:=value \
            sends a number, true, false, a list or an object."),
        "revision_conflict" => "The document changed. Read it again (`njc call history_summary` has the revision), then \
            repeat with that expectedRevision.".into(),
        "unsaved_changes" => format!("Save first (`njc call save path=FILE`), or discard the changes: `njc call {tool} \
            discardUnsaved:=true expectedRevision:=N` with the other arguments."),
        "needs_editor" => "Start an editor with `njc start editor`, or use a running one with --kind editor.".into(),
        "studio_offline" => "Start a Studio with `njc call studio_start models:='[\"/path/avatar.inx\"]'`.".into(),
        "desk_offline" | "studio_starting" => "Repeat `njc call studio_status` until connected is true, then try again.".into(),
        "busy" | "rate_limited" => "Nothing was done. Wait a moment and repeat the call.".into(),
        "paused_by_operator" => "A person paused the agent at the desk and has to resume it there. studio_stop and \
            reading still work.".into(),
        "held_by_operator" => "A person did this at the desk. Leave it until they undo it.".into(),
        "grant_required" => "A person has to allow this: with a checkbox on the desk, which `njc open studio` shows \
            them, or with SOUL2D_STUDIO_ALLOW before the host starts.".into(),
        "result_too_large" => "Ask for less, or repeat with --full.".into(),
        _ => return None,
    })
}

fn parse_port(text: &str) -> Result<u16, String> {
    match text.parse::<u16>() {
        Ok(port) if port >= 1 => Ok(port),
        _ => Err("port must be in 1..65535".into()),
    }
}

fn apply_url(endpoint: &mut Endpoint, url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or("--url supports only plain HTTP MCP endpoints")?;
    let (authority, path) = match rest.find('/') {
        Some(slash) => rest.split_at(slash),
        None => (rest, "/mcp"),
    };
    // `[::1]:8088` is how the hosts print an IPv6 endpoint.
    let (host, port) = match authority.strip_prefix('[') {
        Some(bracketed) => {
            let (host, after) = bracketed.split_once(']').ok_or("IPv6 endpoint host needs a closing bracket")?;
            match after.strip_prefix(':') {
                Some(port) => (host, Some(parse_port(port)?)),
                None if after.is_empty() => (host, None),
                None => return Err("endpoint authority is malformed".into()),
            }
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(parse_port(port)?)),
            None => (authority, None),
        },
    };
    if host.is_empty() {
        return Err("endpoint host is empty".into());
    }
    endpoint.host = host.into();
    endpoint.path = path.into();
    if let Some(port) = port {
        endpoint.port = port;
    }
    Ok(())
}

fn parse_kind(text: &str) -> Result<HostKind, String> {
    match text {
        "core" => Ok(HostKind::Core),
        "editor" => Ok(HostKind::Editor),
        "studio" => Ok(HostKind::Studio),
        _ => Err("the kind of a host is core, editor or studio".into()),
    }
}

fn kind_name(kind: HostKind) -> &'static str {
    match kind {
        HostKind::Core => "core",
        HostKind::Editor => "editor",
        HostKind::Studio => "studio",
    }
}

fn parse_timeout(text: &str) -> Result<Duration, String> {
    text.parse().ok().and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .filter(|timeout| timeout.as_secs() <= 31_536_000)
        .ok_or("--timeout needs seconds, 0 for no limit".into())
}

/// `args` excludes the program name; the two environment values come from
/// `SOUL2D_MCP_URL` and `SOUL2D_MCP_BEARER`.
pub fn parse_options(args: &[String], env_url: &str, env_bearer: &str) -> Result<Options, String> {
    let mut options = Options {
        endpoint: Endpoint {
            host: "127.0.0.1".into(),
            port: DEFAULT_PORT,
            path: "/mcp".into(),
            bearer: env_bearer.into(),
        },
        command: Vec::new(),
        help: false,
        raw_json: false,
        summary: false,
        version: false,
        json_errors: false,
        env_address: !env_url.is_empty(),
        port_given: false,
        host_given: false,
        bearer_given: false,
        kind: None,
        timeout: None,
        project: None,
        save: false,
        save_as: None,
        stdio: Vec::new(),
        server_args: Vec::new(),
        types: Vec::new(),
        save_image: None,
        full: false,
        result: false,
        ignore_tool_error: false,
    };
    if !env_url.is_empty() {
        apply_url(&mut options.endpoint, env_url)?;
    }
    // Options that only some commands read: (option, the commands).
    let mut limited: Vec<(&str, &[&str])> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        index += 1;
        let mut value = || {
            let value = args.get(index).ok_or(format!("{arg} requires a value"));
            index += 1;
            value
        };
        match arg {
            "-h" | "--help" => options.help = true,
            "--version" => options.version = true,
            "--url" => {
                apply_url(&mut options.endpoint, value()?)?;
                (options.port_given, options.host_given) = (true, true);
            }
            "--host" => {
                options.endpoint.host = value()?.clone();
                options.host_given = true;
            }
            "--port" => {
                options.endpoint.port = parse_port(value()?)?;
                options.port_given = true;
            }
            "--path" => {
                let path = value()?;
                options.endpoint.path = if path.starts_with('/') {
                    path.clone()
                } else {
                    format!("/{path}")
                };
            }
            "--bearer" => {
                options.endpoint.bearer = value()?.clone();
                options.bearer_given = true;
            }
            "--kind" => options.kind = Some(parse_kind(value()?)?),
            "--timeout" => options.timeout = Some(parse_timeout(value()?)?),
            "--project" => options.project = Some(value()?.clone()),
            "--save" => options.save = true,
            "--save-as" => options.save_as = Some(value()?.clone()),
            "--stdio" => {
                let end = args[index..].iter().position(|arg| arg == "--")
                    .ok_or("--stdio needs `--` between the program and the command: njc --stdio PROGRAM -- call TOOL")?;
                options.stdio = args[index..index + end].to_vec();
                index += end + 1;
                if options.stdio.is_empty() {
                    return Err("--stdio requires a program".into());
                }
            }
            "--types" => {
                options.types = value()?.split(',').map(String::from).collect();
                let known = crate::events::EVENT_TYPES;
                if options.types.iter().any(|kind| !known.contains(&kind.as_str())) {
                    return Err(format!("--types takes a list of {}", known.join(",")));
                }
                limited.push((arg, &["wait", "events"]));
            }
            "--save-image" => {
                options.save_image = Some(PathBuf::from(value()?));
                limited.push((arg, &["call", "tools call"]));
            }
            "--full" => {
                options.full = true;
                limited.push((arg, &["call"]));
            }
            "--result" => {
                options.result = true;
                limited.push((arg, &["tools call"]));
            }
            "--ignore-tool-error" => {
                options.ignore_tool_error = true;
                limited.push((arg, &["tools call"]));
            }
            "--json-errors" => options.json_errors = true,
            "--summary" => options.summary = true,
            "--json" if options.command.is_empty() => options.raw_json = true,
            "--json" => {
                options.command.push(arg.into());
                if options.command[0] != "hosts" {
                    // The value may look like an option.
                    options.command.extend(args.get(index).cloned());
                    index += 1;
                }
            }
            "--" if options.command.first().is_some_and(|command| command == "start") => {
                options.server_args = args[index..].to_vec();
                index = args.len();
            }
            _ if arg.starts_with("--") => return Err(format!("unknown option: {arg}; use --help")),
            _ => options.command.push(arg.into()),
        }
    }
    if options.help || options.version {
        return Ok(options);
    }
    if options.command.is_empty() {
        return Err("missing command; use --help".into());
    }
    let words = options.command.iter().map(String::as_str).take(2).collect::<Vec<_>>().join(" ");
    for (option, commands) in limited {
        if !commands.iter().any(|command| words == *command || words.starts_with(&format!("{command} "))) {
            return Err(format!("{option} belongs to {}", commands.join(" and ")));
        }
    }
    if (options.save || options.save_as.is_some()) && options.project.is_none() {
        return Err("--save and --save-as belong to --project; a host saves with `njc call save path=FILE`".into());
    }
    if options.command[0] == "start" && (options.host_given || options.kind.is_some() || options.bearer_given || options.project.is_some()
        || !options.stdio.is_empty()) {
        return Err("start takes only --port and --timeout; options of the host follow `--`, such as \
            njc start core -- --project FILE".into());
    }
    if options.command[0] == "open" && (options.host_given || options.kind.is_some() || options.project.is_some()
        || !options.stdio.is_empty()) {
        return Err("open studio takes only --port".into());
    }
    let addressed = options.port_given || options.host_given || options.kind.is_some();
    if [addressed, options.project.is_some(), !options.stdio.is_empty()].iter().filter(|given| **given).count() > 1 {
        return Err("choose one of a host (--port, --kind, --host, --url), --project and --stdio".into());
    }
    if (options.project.is_some() || !options.stdio.is_empty())
        && ["hosts", "stop", "wait", "events", "bridge"].contains(&options.command[0].as_str()) {
        return Err(format!("{} needs an HTTP host, not --project or --stdio", options.command[0]));
    }
    Ok(options)
}

/// Percent-encode everything outside the URI unreserved set, as `encodeURIComponent` does.
fn encode_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn json_option(args: &[String]) -> Result<Value, String> {
    match args {
        [] => Ok(json!({})),
        [flag, text] if flag == "--json" => {
            serde_json::from_str(&input(text)?).map_err(|error| format!("invalid JSON: {error}"))
        }
        _ => Err("expected --json <json>".into()),
    }
}

/// The value of `--json`: the text itself, `@FILE`, or `-` for standard input.
fn input(text: &str) -> Result<String, String> {
    let read = |source: &mut dyn Read, name: &str| {
        let mut content = String::new();
        source.take(MAX_INPUT + 1).read_to_string(&mut content).map_err(|error| format!("cannot read {name}: {error}"))?;
        if content.len() as u64 > MAX_INPUT {
            return Err(format!("{name} is larger than 8 MiB"));
        }
        Ok(content)
    };
    match text.strip_prefix('@') {
        Some(path) => {
            read(&mut std::fs::File::open(path).map_err(|error| format!("cannot open {path}: {error}"))?, path)
        }
        None if text == "-" => read(&mut io::stdin().lock(), "standard input"),
        None => Ok(text.into()),
    }
}

/// The arguments of `call`: `key=text` and `key:=json` over the object of `--json`.
fn call_arguments(words: &[String]) -> Result<Map<String, Value>, String> {
    let mut base = None;
    let mut given = Map::new();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if word == "--json" {
            if base.is_some() {
                return Err("--json is given twice".into());
            }
            let text = words.next().ok_or("expected --json <json>")?;
            match serde_json::from_str(&input(text)?) {
                Ok(Value::Object(object)) => base = Some(object),
                Ok(_) => return Err("--json needs an object, such as '{\"name\":\"Head\"}'".into()),
                Err(error) => return Err(format!("invalid JSON: {error}")),
            }
            continue;
        }
        let (key, text) = word.split_once('=')
            .ok_or(format!("expected key=text or key:=json, not {word}"))?;
        let (key, value) = match key.strip_suffix(':') {
            Some(key) => (key, serde_json::from_str(text)
                .map_err(|error| format!("the value of {key}:= is not JSON ({error}); {key}=... sends text"))?),
            None => (key, json!(text)),
        };
        if key.is_empty() {
            return Err(format!("no key before = in {word}"));
        }
        if given.insert(key.into(), value).is_some() {
            return Err(format!("{key} is given twice"));
        }
    }
    let mut arguments = base.unwrap_or_default();
    arguments.extend(given);
    Ok(arguments)
}

fn read_request(uri: String) -> (String, Value) {
    ("resources/read".into(), json!({ "uri": uri }))
}

/// Map a command line onto the JSON-RPC method and params it sends.
pub fn rpc_for(command: &[String]) -> Result<(String, Value), String> {
    let words: Vec<&str> = command.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => Err("missing command".into()),
        ["tools"] => Err("tools requires list, describe, search or call".into()),
        ["tools", "list"] => Ok(("tools/list".into(), json!({}))),
        ["tools", "list", ..] => Err("tools list takes no arguments".into()),
        ["tools", "call"] => Err("tools call requires a tool name".into()),
        ["tools", "call", name, ..] => Ok((
            "tools/call".into(),
            json!({ "name": name, "arguments": json_option(&command[3..])? }),
        )),
        ["prompts", "list"] => Ok(("prompts/list".into(), json!({}))),
        ["prompts", "get", name, ..] => Ok((
            "prompts/get".into(),
            json!({ "name": name, "arguments": json_option(&command[3..])? }),
        )),
        ["prompts", ..] => Err("prompts requires list, or get and a name".into()),
        ["resources"] => Err("resources requires list, templates, or read".into()),
        ["resources", "list"] => Ok(("resources/list".into(), json!({}))),
        ["resources", "list", ..] => Err("resources list takes no arguments".into()),
        ["resources", "templates"] => Ok(("resources/templates/list".into(), json!({}))),
        ["resources", "templates", ..] => Err("resources templates takes no arguments".into()),
        ["resources", "read", uri] => Ok(read_request((*uri).into())),
        ["resources", "read", ..] => Err("resources read requires a URI".into()),
        ["find", selector] => Ok(read_request(format!(
            "resource://soul2d/resources/find?selector={}",
            encode_component(selector)
        ))),
        ["find", ..] => Err("find requires one selector".into()),
        ["read", uri] if uri.starts_with("resource://") => Ok(read_request((*uri).into())),
        ["read", uuid] => Ok(read_request(format!(
            "resource://soul2d/resources/{}",
            encode_component(uuid)
        ))),
        ["read", ..] => Err("read requires a resource UUID or URI".into()),
        ["rpc"] => Err("rpc requires a method".into()),
        ["rpc", method, ..] => Ok(((*method).into(), json_option(&command[2..])?)),
        [other, ..] => Err(format!("unknown command: {other}")),
    }
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut position = 0;
    loop {
        let line_end = body[position..]
            .windows(2)
            .position(|pair| pair == b"\r\n")
            .ok_or("invalid chunked response")?
            + position;
        let size_text = String::from_utf8_lossy(&body[position..line_end]);
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = if size_text.is_empty() {
            0
        } else {
            usize::from_str_radix(size_text, 16).map_err(|_| "invalid chunk size")?
        };
        position = line_end + 2;
        if size == 0 {
            return Ok(out);
        }
        let end = position
            .checked_add(size)
            .filter(|end| end.checked_add(2).is_some_and(|after| after <= body.len()))
            .ok_or("truncated chunked response")?;
        out.extend_from_slice(&body[position..end]);
        position = end + 2;
    }
}

/// The status line, the header in lower case and the body of one complete HTTP/1.1 response.
fn split_response(data: &[u8]) -> Result<(String, String, Vec<u8>), String> {
    let separator = data
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("invalid HTTP response")?;
    let header = String::from_utf8_lossy(&data[..separator]);
    let status = header.lines().next().unwrap_or("").to_owned();
    let header = header.to_lowercase();
    let body = &data[separator + 4..];
    let body = if header.contains("transfer-encoding: chunked") { decode_chunked(body)? } else { body.to_vec() };
    Ok((status, header, body))
}

fn succeeded(status: &str) -> bool {
    [" 200 ", " 202 ", " 204 "].iter().any(|code| status.contains(code))
}

fn body_json(body: &[u8]) -> Result<Value, String> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({ "jsonrpc": "2.0", "result": null }));
    }
    serde_json::from_slice(body).map_err(|error| format!("invalid JSON response: {error}"))
}

/// Extract the JSON body from one complete HTTP/1.1 response.
pub fn parse_http_response(data: &[u8]) -> Result<Value, String> {
    let (status, _, body) = split_response(data)?;
    if !succeeded(&status) {
        return Err(format!("MCP server returned {status}"));
    }
    body_json(&body)
}

impl Endpoint {
    fn authority(&self) -> String {
        // An IPv6 literal is bracketed in the Host header.
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("{host}:{}", self.port)
    }

    fn authorization(&self) -> String {
        if self.bearer.is_empty() { String::new() } else { format!("Authorization: Bearer {}\r\n", self.bearer) }
    }

    /// `version` is the negotiated MCP version, `None` before that and for the oldest one. `agent` names the client.
    fn post(&self, body: &str, version: Option<&str>, agent: &str) -> String {
        let version = version.map(|version| format!("MCP-Protocol-Version: {version}\r\nUser-Agent: {agent}\r\n"))
            .unwrap_or_default();
        format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n\
             Accept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{version}{}\r\n{body}",
            self.path,
            self.authority(),
            body.len(),
            self.authorization(),
        )
    }

    fn unreachable(&self, error: impl std::fmt::Display) -> Failure {
        Failure::new(3, "no_host", format!("no Soul2D host answers at {}: {error}", self.authority()))
            .next("`njc hosts` lists the hosts that run. `njc start core` starts one.")
    }

    fn connect(&self, deadline: Option<Instant>) -> Result<TcpStream, Failure> {
        let mut last = io::Error::from(ErrorKind::AddrNotAvailable);
        for address in (self.host.as_str(), self.port).to_socket_addrs().map_err(|error| self.unreachable(error))? {
            let limit = left(deadline).map_err(|error| self.unreachable(error))?.unwrap_or(DEFAULT_TIMEOUT);
            match TcpStream::connect_timeout(&address, limit) {
                Ok(stream) => return Ok(stream),
                Err(error) => last = error,
            }
        }
        Err(self.unreachable(last))
    }

    /// Connects and writes `request`. The reply is read with [`Endpoint::receive`].
    fn send(&self, request: &str, deadline: Option<Instant>) -> Result<TcpStream, Failure> {
        let mut stream = self.connect(deadline)?;
        let sent = left(deadline).and_then(|limit| stream.set_write_timeout(limit))
            .and_then(|()| stream.write_all(request.as_bytes()));
        match sent {
            Err(error) if timed_out(&error) => Err(no_reply()),
            // A host that refuses a request by its header closes early, and its reply says why.
            _ => Ok(stream),
        }
    }

    fn receive(&self, stream: &mut TcpStream, deadline: Option<Instant>) -> Result<Vec<u8>, Failure> {
        let lost = |error: &dyn std::fmt::Display| {
            Failure::new(3, "connection_lost", format!("lost the connection to {} before the reply was complete: {error}",
                self.authority()))
                .next("The call may have run. Check with `njc hosts`, and read the state before you repeat it.")
        };
        let mut data = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        let mut length = None;
        loop {
            if length.flatten().is_some_and(|length| data.len() >= length) {
                return Ok(data);
            }
            let read = left(deadline).and_then(|limit| stream.set_read_timeout(limit)).and_then(|()| stream.read(&mut chunk));
            match read {
                Ok(0) if data.is_empty() => return Err(lost(&"empty response")),
                Ok(0) if length.flatten().is_some() => return Err(lost(&"it was cut off")),
                Ok(0) => return Ok(data),
                Ok(count) => data.extend_from_slice(&chunk[..count]),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if timed_out(&error) => return Err(no_reply()),
                Err(error) => return Err(lost(&error)),
            }
            if data.len() > MAX_RESPONSE {
                return Err(Failure::new(1, "result_too_large", "MCP response exceeds the size limit"));
            }
            if length.is_none() {
                length = response_length(&data);
            }
        }
    }

    fn exchange(&self, request: &str, deadline: Option<Instant>) -> Result<Vec<u8>, Failure> {
        let mut stream = self.send(request, deadline)?;
        self.receive(&mut stream, deadline)
    }

    /// The JSON-RPC response in the HTTP response `data`, or what the host refused the request with.
    fn rpc_response(&self, data: &[u8]) -> Result<Value, Failure> {
        let invalid = |message: String| Failure::new(3, "bad_response", message)
            .next(format!("Is {} a Soul2D host? `njc hosts` lists them.", self.authority()));
        let (status, _, body) = split_response(data).map_err(invalid)?;
        if !succeeded(&status) {
            return Err(self.http_failure(&status, &body));
        }
        let response = body_json(&body).map_err(invalid)?;
        if !response.is_object() {
            return Err(invalid("MCP response is not a JSON object".into()));
        }
        Ok(response)
    }

    fn http_failure(&self, status: &str, body: &[u8]) -> Failure {
        let error = serde_json::from_slice::<Value>(body).map(|body| body["error"].clone()).unwrap_or_default();
        let unauthorized = status.contains(" 401 ");
        let code = error["code"].as_str().unwrap_or(if unauthorized { "unauthorized" } else { "http_error" });
        let mut failure = Failure::new(3, code, format!("MCP server returned {status}"));
        if !error.is_null() {
            failure.details = json!({ "error": error });
        }
        if unauthorized {
            let token = crate::mcp_http::token_file(self.port).map(|path| path.display().to_string()).unwrap_or_default();
            failure.next(format!("The host wants its own bearer token. A host that made one wrote it to {token}, which njc \
                reads by itself. Otherwise pass the host's SOUL2D_MCP_BEARER, or --bearer."))
        } else if code == "busy" {
            failure.next("Wait a moment and repeat the call.")
        } else if status.contains(" 404 ") || status.contains(" 405 ") {
            failure.next(format!("Is {} a Soul2D host? `njc hosts` lists them.", self.authority()))
        } else {
            failure
        }
    }
}

/// The time until `deadline`, as the socket timeouts take it.
fn left(deadline: Option<Instant>) -> io::Result<Option<Duration>> {
    match deadline.map(|deadline| deadline.saturating_duration_since(Instant::now())) {
        Some(Duration::ZERO) => Err(ErrorKind::TimedOut.into()),
        left => Ok(left),
    }
}

fn timed_out(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

fn no_reply() -> Failure {
    Failure::new(3, "timeout", "no reply in time")
        .next("The call may still finish. Read the state before you repeat it, or give it longer with --timeout SECONDS.")
}

/// `None` until the header is complete, then the size of the whole response if the header names it.
fn response_length(data: &[u8]) -> Option<Option<usize>> {
    let header = data.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    let text = String::from_utf8_lossy(&data[..header]).to_lowercase();
    Some(text.lines().find_map(|line| line.strip_prefix("content-length:")?.trim().parse::<usize>().ok())
        .map(|body| header.saturating_add(body)))
}

/// `GET /health` of a host, if it answers within `limit`.
pub(crate) fn health(address: SocketAddr, limit: Duration) -> Option<Value> {
    let endpoint = Endpoint {
        host: reachable(address).ip().to_string(), port: address.port(), path: "/health".into(), bearer: String::new(),
    };
    let request = format!("GET /health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", endpoint.authority());
    let data = endpoint.exchange(&request, Some(Instant::now() + limit)).ok()?;
    parse_http_response(&data).ok()
}

/// A host that listens on every address is reached over loopback.
fn reachable(mut address: SocketAddr) -> SocketAddr {
    if address.ip().is_unspecified() {
        address.set_ip(match address {
            SocketAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        });
    }
    address
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim()
}

fn text<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Human-readable listing for `--summary`; `None` when the command has no summary form.
pub fn summarize(command: &[String], response: &Value) -> Option<String> {
    let (title, key) = match (command.first()?.as_str(), command.get(1)?.as_str()) {
        ("resources", "list") => ("resources", "resources"),
        ("tools", "list") => ("tools", "tools"),
        ("resources", "templates") => ("resource templates", "resourceTemplates"),
        _ => return None,
    };
    let items = response.get("result")?.get(key)?.as_array()?;
    let mut out = format!("{title}: {}\n", items.len());
    for item in items {
        out.push_str(&format!("- {}\n", text(item, "name")));
        let location = if key == "resources" { "uri" } else { "uriTemplate" };
        if key != "tools" {
            out.push_str(&format!("  {location}: {}\n", text(item, location)));
        }
        let description = first_line(text(item, "description"));
        if !description.is_empty() {
            out.push_str(&format!("  {description}\n"));
        }
    }
    Some(out)
}

/// A running host and how to reach it. `record` is what it announced, if it did.
struct Target {
    endpoint: Endpoint,
    record: Option<HostRecord>,
}

fn describe(record: &HostRecord) -> String {
    format!("{} on port {} (pid {}{}{})", kind_name(record.kind), record.address.port(), record.pid,
        if record.title.is_empty() { "" } else { ", " }, record.title)
}

/// The host a command without an address goes to: of `kind` if given, else no Studio unless nothing else runs.
/// `Ok(None)` when nothing runs.
fn choose(live: &[HostRecord], kind: Option<HostKind>) -> Result<Option<&HostRecord>, Failure> {
    let of = |wanted: &dyn Fn(HostKind) -> bool| live.iter().filter(|host| wanted(host.kind)).collect::<Vec<_>>();
    let mut candidates = match kind {
        Some(kind) => of(&|other| other == kind),
        None => of(&|other| other != HostKind::Studio),
    };
    if candidates.is_empty() && kind.is_none() {
        candidates = of(&|_| true);
    }
    let on_default_port = candidates.iter().find(|host| host.address.port() == DEFAULT_PORT);
    match (on_default_port, candidates.as_slice(), kind) {
        (Some(host), ..) | (None, [host], _) => Ok(Some(host)),
        (None, [], None) => Ok(None),
        (None, [], Some(kind)) => {
            let kind = kind_name(kind);
            Err(Failure::new(3, "no_host", format!("no {kind} runs")).next(format!("Start one with `njc start {kind}`.")))
        }
        (None, several, _) => {
            let list = several.iter().map(|host| describe(host)).collect::<Vec<_>>().join("; ");
            Err(Failure::new(3, "ambiguous_host", format!("several hosts run: {list}")).next("Choose one with --port PORT."))
        }
    }
}

fn resolve(options: &Options) -> Result<Target, Failure> {
    let mut endpoint = options.endpoint.clone();
    let registry = |error: String| Failure::new(3, "no_host", error);
    let addressed = options.port_given || options.host_given || (options.env_address && options.kind.is_none());
    let record = if addressed {
        let asked: Option<std::net::IpAddr> = endpoint.host.parse().ok();
        let here = |host: &HostRecord| host.address.port() == endpoint.port
            && (!(options.host_given || options.env_address) || endpoint.host == "localhost"
                || asked == Some(reachable(host.address).ip()));
        host_registry::live(here).map_err(registry)?.pop()
    } else {
        choose(&host_registry::live(|_| true).map_err(registry)?, options.kind)?.cloned()
    };
    let token = |address: Option<SocketAddr>| {
        crate::mcp_http::read_token_file(address.map_or(endpoint.port, |address| address.port()))
            .filter(|(made_for, _)| address.is_none_or(|address| *made_for == address))
    };
    if let Some(record) = &record {
        let bearer = match record.auth {
            _ if options.bearer_given => endpoint.bearer.clone(),
            HostAuth::None => String::new(),
            HostAuth::TokenFile => token(Some(record.address)).map(|(_, token)| token).unwrap_or_default(),
            HostAuth::Env => endpoint.bearer.clone(),
        };
        let address = reachable(record.address);
        endpoint = Endpoint { host: address.ip().to_string(), port: address.port(), bearer, path: endpoint.path };
    } else if endpoint.bearer.is_empty() && crate::mcp_http::is_loopback_host(&endpoint.host) {
        if let Some((address, token)) = token(None) {
            // Connect to the address the token was made for, never to whatever else `localhost` resolves to.
            if endpoint.host == "localhost" || endpoint.host.parse::<std::net::IpAddr>() == Ok(address.ip()) {
                endpoint.host = address.ip().to_string();
                endpoint.bearer = token;
            }
        }
    }
    Ok(Target { endpoint, record })
}

/// A stdio MCP server that njc started. Dropping it closes its input, which is how such a server is told to end.
struct Server {
    child: Child,
    replies: Receiver<String>,
    initialized: bool,
}

impl Server {
    fn start(program: &[String]) -> Result<Self, Failure> {
        let mut child = Command::new(&program[0]).args(&program[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()
            .map_err(|error| Failure::new(3, "no_host", format!("cannot start {}: {error}", program[0]))
                .next("Give the path of a stdio MCP server, such as --stdio soul2d-core --mcp --."))?;
        let output = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let (sender, replies) = channel();
        std::thread::spawn(move || output.lines().map_while(Result::ok).try_for_each(|line| sender.send(line)));
        Ok(Self { child, replies, initialized: false })
    }

    fn send(&mut self, message: &Value) {
        // A server that is gone is noticed by the missing reply.
        if let Some(input) = &mut self.child.stdin {
            let _ = writeln!(input, "{message}").and_then(|()| input.flush());
        }
    }

    fn request(&mut self, message: &Value, deadline: Option<Instant>) -> Result<Value, Failure> {
        self.send(message);
        loop {
            let limit = left(deadline).map_err(|_| no_reply())?.unwrap_or(Duration::MAX);
            let line = self.replies.recv_timeout(limit).map_err(|error| match error {
                RecvTimeoutError::Timeout => no_reply(),
                RecvTimeoutError::Disconnected => {
                    Failure::new(3, "connection_lost", "the stdio server ended before it replied")
                        .next("Its own messages are above. Check that the program and its arguments start a stdio MCP server.")
                }
            })?;
            match serde_json::from_str::<Value>(&line) {
                Ok(reply) if reply["id"] == message["id"] && reply.get("method").is_none() => return Ok(reply),
                _ => {}
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        for _ in 0..100 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // A Studio keeps performing without its client, so it is not killed.
        let _ = writeln!(io::stderr(), "njc: the stdio server (pid {}) still runs", self.child.id());
    }
}

/// Where the commands that speak MCP send their requests.
enum Link {
    Http(Endpoint),
    Stdio(Server),
    Project(Box<Session>),
}

impl Link {
    fn open(options: &Options) -> Result<Self, Failure> {
        if !options.stdio.is_empty() {
            return Server::start(&options.stdio).map(Self::Stdio);
        }
        let Some(path) = &options.project else { return Ok(Self::Http(resolve(options)?.endpoint)) };
        let mut session = Session::new();
        if let Ok(dir) = crate::settings::config_dir() {
            session.set_config_dir(dir);
        }
        project_request(&mut session, &json!({"op": "open", "path": path})).map_err(|failure| {
            let next = "--project opens .inx, .inp, .cmo3 and .can3 files. `soul2d-core convert` makes one from other formats.";
            failure.next(next)
        })?;
        Ok(Self::Project(Box::new(session)))
    }

    /// One JSON-RPC request in `version`. The response may hold an error.
    fn request(&mut self, version: &str, method: &str, params: Value, deadline: Option<Instant>) -> Result<Value, Failure> {
        let modern = version != LEGACY;
        // Hosts cancel by id, so a modern request has one that no other client uses.
        let id = if modern { json!(format!("njc-{}", std::process::id())) } else { json!(2) };
        let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": { "name": "njc", "version": env!("CARGO_PKG_VERSION") },
        } });
        let accepted = |response: Value| match response {
            response if response.get("error").is_some() => Err(rpc_error(&response["error"])),
            response if response.get("result").is_none() => {
                Err(Failure::new(3, "bad_response", "initialize response has no result"))
            }
            _ => Ok(()),
        };
        let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}});
        let timed_out = |response: &Result<Value, Failure>| response.as_ref().is_err_and(|failure| failure.code == "timeout");
        let mut message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        match self {
            Self::Http(endpoint) => {
                let protocol = modern.then_some(version);
                let post = |message: &Value| {
                    let data = endpoint.exchange(&endpoint.post(&message.to_string(), protocol, "njc"), deadline)?;
                    endpoint.rpc_response(&data)
                };
                // HTTP hosts keep nothing between requests: a modern one reads the version from the header.
                if !modern {
                    accepted(post(&initialize)?)?;
                }
                let response = post(&message);
                if modern && timed_out(&response) {
                    let _ = endpoint.exchange(&endpoint.post(&cancel.to_string(), protocol, "njc"),
                        Some(Instant::now() + Duration::from_secs(1)));
                }
                response
            }
            Self::Stdio(server) => {
                if !server.initialized {
                    accepted(server.request(&initialize, deadline)?)?;
                    server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
                    server.initialized = true;
                }
                let response = server.request(&message, deadline);
                if timed_out(&response) {
                    server.send(&cancel);
                }
                response
            }
            Self::Project(session) => {
                if let Err(error) = crate::mcp_discovery::canonical_call(&mut message) {
                    return Ok(json!({ "result": error.tool_result() }));
                }
                if let Some(tool) = message["params"]["name"].as_str().filter(|tool| JOB_TOOLS.contains(tool)) {
                    return Err(Failure::new(2, "usage", format!("{tool} goes on after its reply, but --project ends with it"))
                        .next("`soul2d-core export IN OUT` writes a video and waits for it. For any other job start a host \
                            with `njc start core -- --project FILE` and leave out --project."));
                }
                if message["params"]["name"] == STUDIO_START {
                    return Err(Failure::new(2, "usage", "the Studio goes on after the reply, but --project ends with it")
                        .next("Use `njc start studio -- FILE`, or start a host with `njc start core -- --project FILE` and \
                            leave out --project."));
                }
                Ok(session.with_caller(Caller::mcp(Some(version), "njc"), |session| session.handle_mcp(&message))
                    .unwrap_or_default())
            }
        }
    }

    /// Runs a tool in the modern form and gives its `tools/call` result.
    fn call(&mut self, name: &str, arguments: Value, deadline: Option<Instant>) -> Result<Value, Failure> {
        let mut response = self.request(MODERN, "tools/call", json!({"name": name, "arguments": arguments}), deadline)?;
        if let Some(error) = response.get("error") {
            let mut known = classify(text(error, "message").into()).error();
            if let Some(data) = error.get("data").filter(|data| data["code"].is_string()) {
                known["code"] = data["code"].clone();
                known["details"] = data.clone();
                known["details"].as_object_mut().expect("it has a code").remove("code");
            }
            return Err(Failure::refused(&known, name));
        }
        let result = response["result"].take();
        match tool_error(&result) {
            Some(error) => Err(Failure::refused(&error, name)),
            None => Ok(result),
        }
    }

    fn tools(&mut self, version: &str, deadline: Option<Instant>) -> Result<Vec<Value>, Failure> {
        let mut response = self.request(version, "tools/list", json!({}), deadline)?;
        if let Some(error) = response.get("error") {
            return Err(rpc_error(error));
        }
        match response["result"]["tools"].take() {
            Value::Array(tools) => Ok(tools),
            _ => Err(Failure::new(3, "bad_response", "the host sent no tool list")),
        }
    }
}

fn project_request(session: &mut Session, request: &Value) -> Result<(), Failure> {
    let response = session.handle_request(request);
    if response["succeeded"] == true {
        return Ok(());
    }
    Err(Failure::refused(&session.failure(text(&response, "message").into()).error(), text(request, "op")))
}

/// Writes the project after its command, or says that a change is lost.
fn save_project(session: &mut Session, options: &Options) -> Result<(), Failure> {
    let edited = session.is_modified();
    let path = match (&options.save_as, &options.project) {
        (Some(path), _) => path,
        (None, Some(path)) if options.save && edited => path,
        _ => {
            if edited {
                let _ = writeln!(io::stderr(), "njc: the change was not saved; add --save or --save-as FILE");
            }
            return Ok(());
        }
    };
    project_request(session, &json!({"op": "save", "path": path}))
}

fn rpc_error(error: &Value) -> Failure {
    let code = error["data"]["code"].as_str().unwrap_or("rpc_error");
    Failure::new(1, code, format!("MCP error: {error}"))
}

/// The error object of a refused `tools/call` result. A host before the error codes sends only the text.
fn tool_error(result: &Value) -> Option<Value> {
    if result["isError"] != true {
        return None;
    }
    let error = &result["structuredContent"]["error"];
    Some(if error["code"].is_string() { error.clone() } else { classify(content_text(result)).error() })
}

fn content_text(result: &Value) -> String {
    result["content"].as_array().into_iter().flatten().filter(|item| item["type"] == "text")
        .map(|item| text(item, "text")).collect::<Vec<_>>().join("\n")
}

/// The result of a tool without its MCP wrapping. Pictures go to `save_image`, or only their size is told.
fn plain_result(result: &Value, save_image: Option<&Path>) -> Result<Value, Failure> {
    let unsaved = |message: String| Failure::new(1, "image_not_saved", message)
        .next("The tool itself succeeded. Read the state before you repeat the call.");
    let mut images = Vec::new();
    for item in result["content"].as_array().into_iter().flatten().filter(|item| item["type"] == "image") {
        let bytes = base64::engine::general_purpose::STANDARD.decode(text(item, "data"))
            .map_err(|error| unsaved(format!("the picture is not valid base64: {error}")))?;
        let mut image = json!({"mimeType": item["mimeType"], "bytes": bytes.len()});
        if let Some(path) = save_image {
            let path = numbered(path, images.len() + 1);
            std::fs::write(&path, bytes).map_err(|error| unsaved(format!("cannot write {}: {error}", path.display())))?;
            image["saved"] = json!(path);
        }
        images.push(image);
    }
    if images.is_empty() && save_image.is_some() {
        return Err(unsaved("the tool returned no picture".into()));
    }
    let mut plain = match result.get("structuredContent") {
        Some(structured) => structured.clone(),
        None => {
            let text = content_text(result);
            serde_json::from_str(&text).unwrap_or(if text.is_empty() { Value::Null } else { json!(text) })
        }
    };
    if images.is_empty() {
        return Ok(plain);
    }
    if plain.is_null() || plain.is_object() && plain.get("images").is_none() {
        plain["images"] = json!(images);
        return Ok(plain);
    }
    Ok(json!({ "result": plain, "images": images }))
}

/// `shot.png`, `shot-2.png`, `shot-3.png`.
fn numbered(path: &Path, number: usize) -> PathBuf {
    if number == 1 {
        return path.into();
    }
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(format!("-{number}"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

/// Writes to standard output. False when its reader is gone, which is no error: `njc tools list | head`.
fn write_out(out: &mut dyn Write, text: &str) -> Result<bool, Failure> {
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(false),
        Err(error) => Err(Failure::new(1, "output_failed", format!("cannot write the output: {error}"))
            .next("The command itself ran. Read the state before you repeat it.")),
    }
}

fn write_json(out: &mut dyn Write, value: &Value) -> Result<(), Failure> {
    write_out(out, &format!("{value:#}\n")).map(drop)
}

/// The tools whose name, title or description has the words, best first.
fn search<'a>(tools: &'a [Value], words: &[String]) -> Vec<&'a Value> {
    let words: Vec<String> = words.iter().flat_map(|word| word.split_whitespace()).map(str::to_lowercase).collect();
    let mut found: Vec<((usize, usize), &Value)> = tools.iter().filter_map(|tool| {
        let fields = [("name", 3), ("title", 2), ("description", 1)]
            .map(|(key, weight)| (text(tool, key).to_lowercase(), weight));
        let scores: Vec<usize> = words.iter()
            .map(|word| fields.iter().filter(|(field, _)| field.contains(word.as_str())).map(|(_, weight)| weight).sum())
            .collect();
        let matched = scores.iter().filter(|score| **score > 0).count();
        (matched > 0).then(|| ((matched, scores.iter().sum()), tool))
    }).collect();
    found.sort_by(|(a, one), (b, other)| b.cmp(a).then_with(|| text(one, "name").cmp(text(other, "name"))));
    found.into_iter().map(|(_, tool)| tool).collect()
}

fn describe_tools(link: &mut Link, names: &[String], deadline: Option<Instant>, out: &mut dyn Write) -> Result<(), Failure> {
    let mut tools = link.tools(MODERN, deadline)?;
    let known = |tools: &[Value], name: &String| tools.iter().any(|tool| tool["name"] == **name);
    if !names.iter().all(|name| known(&tools, name)) {
        // A modern list leaves out the old names, which still work.
        let mut all = link.tools(LEGACY, deadline)?;
        all.retain(|tool| !tools.iter().any(|known| known["name"] == tool["name"]));
        tools.append(&mut all);
    }
    let items: Vec<&Value> = names.iter().filter_map(|name| tools.iter().find(|tool| tool["name"] == **name)).collect();
    if !items.is_empty() {
        write_json(out, &json!(items))?;
    }
    let Some(missing) = names.iter().find(|name| !known(&tools, name)) else { return Ok(()) };
    let words: Vec<String> = missing.split('_').map(String::from).collect();
    let near: Vec<&str> = search(&tools, &words).into_iter().take(5).map(|tool| text(tool, "name")).collect();
    let failure = Failure::new(1, "unknown_tool", format!("this host has no tool {missing}"));
    Err(if near.is_empty() { failure.next("`njc tools search WORDS` finds tools.") } else {
        failure.next(format!("Similar: {}", near.join(", ")))
    })
}

fn search_tools(link: &mut Link, words: &[String], deadline: Option<Instant>, out: &mut dyn Write) -> Result<(), Failure> {
    const LIMIT: usize = 20;
    let tools = link.tools(MODERN, deadline)?;
    let found = search(&tools, words);
    let items: Vec<Value> = found.iter().take(LIMIT).map(|tool| {
        let description = first_line(text(tool, "description"));
        json!({
            "name": tool["name"],
            "summary": description.split_inclusive(". ").next().unwrap_or("").trim_end(),
            "required": tool["inputSchema"].get("required").cloned().unwrap_or_else(|| json!([])),
        })
    }).collect();
    write_json(out, &json!({"items": items, "total": found.len()}))
}

/// Names the first `key=value` that looks like JSON but was sent as text, the usual slip behind a wrong type.
/// An argument that the tool does not have is another slip.
fn with_text_hint(failure: Failure, words: &[String]) -> Failure {
    let slip = words.iter().filter_map(|word| word.split_once('='))
        .find(|(key, value)| !key.ends_with(':') && serde_json::from_str::<Value>(value).is_ok_and(|value| !value.is_string()));
    match slip {
        Some((key, value)) if failure.details.get("unknown").is_none() && ["invalid_argument", "operation_failed"].contains(&failure.code.as_str()) => {
            failure.next(format!("{key}={value} sent text. If {key} is not text, write {key}:={value}"))
        }
        _ => failure,
    }
}

/// `njc wait`: `wait_for_change` as often as the time allows.
fn wait(link: &mut Link, options: &Options, deadline: Option<Instant>, out: &mut dyn Write) -> Result<(), Failure> {
    const ROUND: Duration = Duration::from_secs(25);
    let mut arguments = json!({});
    if !options.types.is_empty() {
        arguments["types"] = json!(options.types);
    }
    loop {
        let round = left(deadline).unwrap_or(Some(Duration::ZERO)).map_or(ROUND, |left| left.min(ROUND));
        arguments["timeoutMs"] = json!(round.as_millis() as u64);
        let reply_by = Some(Instant::now() + round + Duration::from_secs(10));
        let result = link.call("wait_for_change", arguments.clone(), reply_by).map_err(|failure| {
            if failure.code != "unknown_tool" { failure } else {
                failure.next("This host cannot announce changes. On a Studio use `njc call studio_wait`.")
            }
        })?;
        let changes = plain_result(&result, None)?;
        if changes["timedOut"] != true {
            return write_json(out, &changes);
        }
        if left(deadline).is_err() {
            write_json(out, &changes)?;
            return Err(Failure::new(3, "timeout", "nothing changed in time").next("Wait longer with --timeout SECONDS."));
        }
        arguments["sinceSeq"] = changes["seq"].clone();
    }
}

/// `njc events`: the event stream of the host, one JSON object per line. Ends well only by `--timeout`.
fn events(endpoint: &Endpoint, options: &Options, deadline: Option<Instant>, out: &mut dyn Write) -> Result<(), Failure> {
    /// The host writes at least a comment every 15 seconds.
    const SILENCE: Duration = Duration::from_secs(60);
    // HTTP/1.0, so that the host cannot send the stream in chunks.
    let request = format!("GET /api/events HTTP/1.0\r\nHost: {}\r\nAccept: text/event-stream\r\n{}\r\n",
        endpoint.authority(), endpoint.authorization());
    let stream = endpoint.send(&request, deadline)?;
    let lost = |error: io::Error| Failure::new(3, "connection_lost", format!("the event stream ended: {error}"))
        .next("The host ended or was restarted. `njc hosts` lists the hosts that run.");
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    let mut head = String::new();
    let mut in_head = true;
    loop {
        let limit = match left(deadline) {
            Ok(left) => left.map_or(SILENCE, |left| left.min(SILENCE)),
            Err(_) => return Ok(()),
        };
        match reader.get_ref().set_read_timeout(Some(limit)).and_then(|()| reader.read_until(b'\n', &mut line)) {
            Ok(0) => return Err(lost(ErrorKind::UnexpectedEof.into())),
            Ok(_) => {}
            // What arrived of the line stays in `line`.
            Err(error) if timed_out(&error) && limit < SILENCE => return Ok(()),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(lost(error)),
        }
        let text = String::from_utf8_lossy(&line).trim_end().to_owned();
        line.clear();
        if in_head {
            head.push_str(&text);
            head.push_str("\r\n");
            in_head = !text.is_empty();
            let status = head.lines().next().unwrap_or("");
            if !in_head && !status.contains(" 200 ") {
                let mut body = Vec::new();
                let _ = reader.take(64 * 1024).read_to_end(&mut body);
                let failure = endpoint.http_failure(status, &body);
                return Err(if !status.contains(" 404 ") { failure } else {
                    failure.next("This host has no event stream. On a Studio use `njc call studio_wait`.")
                });
            }
            continue;
        }
        let Some(event) = text.strip_prefix("data:").map(str::trim) else { continue };
        let kind = serde_json::from_str::<Value>(event).map(|event| event["type"].clone()).unwrap_or_default();
        // `reset` tells every reader that events are missing.
        let wanted = options.types.is_empty() || kind == "reset" || options.types.iter().any(|wanted| kind == **wanted);
        if wanted && !write_out(out, &format!("{event}\n"))? {
            return Ok(());
        }
    }
}

fn hosts(words: &[String], out: &mut dyn Write) -> Result<(), Failure> {
    let as_json = match words {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => return Err("hosts takes only --json".to_owned().into()),
    };
    let live = host_registry::live(|_| true).map_err(|error| Failure::new(3, "no_host", error))?;
    if as_json {
        return write_json(out, &json!(live));
    }
    if live.is_empty() {
        return write_out(out, "no host runs; start one with `njc start core`\n").map(drop);
    }
    let mut table = String::new();
    for host in live {
        table.push_str(format!("{:<7} {:<21} pid {:<8} {:<8} {}", kind_name(host.kind), host.address, host.pid,
            host.version, host.title).trim_end());
        table.push('\n');
    }
    write_out(out, &table).map(drop)
}

/// The pid that a Studio prints with `--announce`: it is not the process njc started, but a child of it.
fn announced_pid(log: &Path) -> Option<u32> {
    std::fs::read_to_string(log).ok()?.lines().find_map(|line| {
        let line: Value = serde_json::from_str(line).ok()?;
        line["port"].as_u64()?;
        line["pid"].as_u64()?.try_into().ok()
    })
}

/// Why a host ended, as the end of a sentence, and its last lines. A core and an editor print the reason and then
/// their usage, Python prints it last.
fn failure_reason(log: &str) -> (String, Vec<&str>) {
    let lines: Vec<&str> = log.lines().filter(|line| !line.trim().is_empty()).collect();
    let told = lines.iter().find_map(|line| line.strip_prefix("soul2d-core: ").or(line.strip_prefix("soul2d-editor: ")));
    let reason = told.or(lines.last().copied()).map(|reason| format!(": {reason}")).unwrap_or_default();
    let usage = lines.iter().position(|line| line.starts_with("usage: ")).filter(|_| told.is_some());
    let output = &lines[..usage.unwrap_or(lines.len())];
    (reason, output[output.len().saturating_sub(20)..].to_vec())
}

/// `njc open studio`: shows the desk of a headless Studio to the person at this computer. Its address is a secret,
/// so it is in no output.
fn open_desk(options: &Options, out: &mut dyn Write) -> Result<(), Failure> {
    if options.command.len() != 2 || options.command[1] != "studio" {
        return Err("open requires studio".to_owned().into());
    }
    let failed = |message: String| Failure::new(3, "open_failed", message);
    let port = options.endpoint.port;
    let asked = |host: &HostRecord| host.kind == HostKind::Studio && (!options.port_given || host.address.port() == port);
    let live = host_registry::live(asked).map_err(failed)?;
    if live.is_empty() && options.port_given {
        return Err(Failure::new(3, "no_host", format!("no studio listens on port {port}")).next("`njc hosts` lists the hosts."));
    }
    let studio = choose(&live, Some(HostKind::Studio))?.expect("it is there or a failure");
    let port = studio.address.port();
    let file = crate::settings::config_dir().map_err(failed)?.join(format!("mcp-{port}.desk"));
    let url = std::fs::read_to_string(file).unwrap_or_default();
    let url = url.trim_end();
    if !url.starts_with(&format!("http://{}/", studio.address)) || url.contains(char::is_whitespace) {
        return Err(failed(format!("the studio on port {port} offers no address of its desk"))
            .next("Only a headless Studio does. Any other one opened its desk in the browser of the person who started it."));
    }
    crate::studio_host::open_in_browser(url).map_err(failed)?;
    write_json(out, &json!({"opened": "studio", "port": port, "pid": studio.pid}))
}

fn start(options: &Options, out: &mut dyn Write) -> Result<(), Failure> {
    let [_, kind] = options.command.as_slice() else {
        return Err("start requires core, editor or studio; arguments of the host follow `--`".to_owned().into());
    };
    let kind = parse_kind(kind)?;
    let failed = |message: String| Failure::new(3, "start_failed", message);
    let here = std::env::current_exe().map_err(|error| failed(format!("cannot find the folder of njc: {error}")))?;
    // Packages install the editor under the name of the application.
    let names: &[&str] = if kind == HostKind::Editor { &["soul2d-editor", "soul2d"] } else { &["soul2d-core"] };
    let program = names.iter().map(|name| here.with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .find(|path| path.is_file())
        .ok_or_else(|| failed(format!("{} is not beside {}", names[0], here.display()))
            .next("Build or install it there: ./tools/build-rust-core.sh builds the core, with --features gui also the editor."))?;
    let port = if options.port_given { options.endpoint.port } else { 0 }.to_string();
    let mut command = Command::new(program);
    match kind {
        HostKind::Studio => command.args(["--studio", "--mcp-http", "--announce", "--port", &port]),
        _ => command.args(["--mcp-port", &port]),
    };
    let logs = crate::settings::config_dir().map_err(failed)?.join("logs");
    let new_log = logs.join(format!("{}-njc-{}.log", kind_name(kind), std::process::id()));
    let mut create = std::fs::OpenOptions::new();
    create.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut create, 0o600);
    let (output, errors) = std::fs::create_dir_all(&logs).and_then(|()| create.open(&new_log))
        .and_then(|file| Ok((file.try_clone()?, file)))
        .map_err(|error| failed(format!("cannot write {}: {error}", new_log.display())))?;
    command.args(&options.server_args).stdin(Stdio::null()).stdout(output).stderr(errors);
    // Ctrl-C in this terminal is not for the host.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0200); // no window, own process group
    let mut child = command.spawn().map_err(|error| failed(format!("cannot start the {}: {error}", kind_name(kind))))?;
    let log = logs.join(format!("{}-{}.log", kind_name(kind), child.id()));
    let log = if std::fs::rename(&new_log, &log).is_ok() { log } else { new_log };

    let deadline = deadline(options, Duration::from_secs(20));
    loop {
        let pid = if kind == HostKind::Studio { announced_pid(&log) } else { Some(child.id()) };
        let live = host_registry::live(|host| Some(host.pid) == pid && host.kind == kind).map_err(failed)?;
        if let Some(host) = live.first() {
            return write_json(out, &json!(host));
        }
        if let Ok(Some(status)) = child.try_wait() {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let (reason, output) = failure_reason(&text);
            let mut failure = failed(format!("the {} ended at once ({status}){reason}", kind_name(kind)))
                .next(format!("Its output is in {}.", log.display()));
            failure.details = json!({ "output": output });
            return Err(failure);
        }
        if left(deadline).is_err() {
            return Err(failed(format!("the {} (pid {}) runs but does not answer yet", kind_name(kind), child.id()))
                .next(format!("Its output is in {}. `njc hosts` shows it once it answers.", log.display())));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Asks the host to end and waits until it has. Never sends a signal: a refusal protects a person's work.
fn stop(options: &Options, deadline: Option<Instant>, out: &mut dyn Write) -> Result<(), Failure> {
    let target = resolve(options)?;
    let address = (target.endpoint.host.as_str(), target.endpoint.port).to_socket_addrs().ok()
        .and_then(|mut all| all.next());
    let health = || address.and_then(|address| health(address, Duration::from_secs(1)));
    let before = health().unwrap_or_default();
    let pid = before["pid"].as_u64().or(target.record.as_ref().map(|record| record.pid.into()));
    let kind = target.record.as_ref().map(|record| record.kind)
        .or_else(|| parse_kind(text(&before, "kind")).ok()).or(options.kind)
        .ok_or_else(|| {
            // Tell a host that is not there from one that does not say what it is.
            target.endpoint.connect(deadline).err().unwrap_or_else(|| {
                Failure::new(3, "unknown_host", format!("the host at {} does not say what it is", target.endpoint.authority()))
                    .next("It is older than this njc. End it the way it was started.")
            })
        })?;
    let (tool, kind) = match kind {
        HostKind::Core => ("host_shutdown", "core"),
        HostKind::Editor => ("editor_quit", "editor"),
        HostKind::Studio => ("studio_quit", "Studio"),
    };
    Link::Http(target.endpoint.clone()).call(tool, json!({}), deadline).map_err(|mut failure| {
        if failure.refused {
            let next = failure.next.take().map(|next| format!(" {next}")).unwrap_or_default();
            let quit = if failure.code == "paused_by_operator" { " They can also press Quit on the desk." } else { "" };
            failure = failure.next(format!("The {kind} still runs.{next}{quit}"));
        }
        failure
    })?;
    // The reply comes before the host ends, and its port is free only after that.
    let gone = || match health() {
        Some(now) => pid.is_some() && now["pid"].as_u64() != pid,
        None => address.is_none_or(|address| TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err()),
    };
    let patience = Instant::now() + Duration::from_secs(30);
    while !gone() {
        if Instant::now() >= deadline.map_or(patience, |deadline| deadline.min(patience)) {
            return Err(Failure::new(3, "still_running", format!("the {kind} accepted the request but still runs"))
                .next("It may be saving, or asking a person. `njc hosts` shows whether it has ended."));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    write_json(out, &json!({"stopped": kind.to_lowercase(), "port": target.endpoint.port, "pid": pid}))
}

/// `njc bridge`: every line of `input` is one JSON-RPC message for the HTTP host. Requests are written in order and
/// answered as the host finishes them, so a long wait holds up nothing.
fn bridge(options: &Options, input: impl BufRead, out: &mut (dyn Write + Send)) -> Result<(), Failure> {
    #[derive(Default)]
    struct State {
        endpoint: Option<Endpoint>,
        version: Option<String>,
        client: String,
    }
    fn lock<T: ?Sized>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }
    let state = Mutex::new(State { client: "njc".into(), ..State::default() });
    let out = Mutex::new(out);
    let answer = |id: &Value, failure: Failure| {
        let next = failure.next.map(|next| format!(". {next}")).unwrap_or_default();
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("{}{next}", failure.message),
            "data": {"code": failure.code, "details": failure.details}}})
    };
    let reply = |response: &Value| {
        // The client is gone when this fails, and then the input ends too.
        let _ = write_out(&mut **lock(&out), &format!("{response}\n"));
    };
    std::thread::scope(|scope| {
        for line in input.split(b'\n') {
            let line = line.map_err(|error| Failure::new(1, "input_failed", format!("cannot read the input: {error}")))?;
            if line.trim_ascii().is_empty() {
                continue;
            }
            let parsed = String::from_utf8(line).map_err(|error| error.to_string()).and_then(|line| {
                serde_json::from_str::<Value>(&line).map(|message| (line, message)).map_err(|error| error.to_string())
            });
            let (line, message) = match parsed {
                Ok(parsed) => parsed,
                Err(error) => {
                    reply(&json!({"jsonrpc": "2.0", "id": null,
                        "error": {"code": -32700, "message": format!("parse error: {error}")}}));
                    continue;
                }
            };
            if let Some(name) = message["params"]["clientInfo"]["name"].as_str() {
                let name: String = name.chars().filter(char::is_ascii_graphic).take(64).collect();
                if !name.is_empty() {
                    lock(&state).client = name;
                }
            }
            let id = message.get("id").filter(|id| !id.is_null()).cloned();
            let deadline = deadline(options, Duration::ZERO);
            let send = || {
                let mut state = lock(&state);
                if state.endpoint.is_none() {
                    state.endpoint = Some(resolve(options)?.endpoint);
                }
                let endpoint = state.endpoint.clone().expect("it was just found");
                let request = endpoint.post(&line, state.version.as_deref(), &state.client);
                drop(state);
                endpoint.send(&request, deadline).map(|stream| (endpoint, stream))
            };
            // Without a connection nothing was sent, so a host that was restarted elsewhere gets the message.
            let sent = send().or_else(|failure| if failure.code == "no_host" {
                lock(&state).endpoint = None;
                send()
            } else {
                Err(failure)
            });
            let (endpoint, mut stream) = match (sent, &id) {
                (Ok(sent), _) => sent,
                (Err(failure), Some(id)) => {
                    reply(&answer(id, failure));
                    continue;
                }
                (Err(_), None) => continue,
            };
            let (state, reply, answer) = (&state, &reply, &answer);
            scope.spawn(move || {
                let response = endpoint.receive(&mut stream, deadline).and_then(|data| endpoint.rpc_response(&data));
                // Perhaps another host with another token: the next message looks again. A host that is only busy or
                // slow stays, or the next edit could go to the document of another host.
                const GONE: [&str; 4] = ["connection_lost", "bad_response", "unauthorized", "http_error"];
                if response.as_ref().is_err_and(|failure| GONE.contains(&failure.code.as_str())) {
                    lock(state).endpoint = None;
                }
                let Some(id) = id else {
                    // The host refuses what is neither a request nor a notification, such as a list.
                    if let Some(refusal) = response.ok().filter(|response| response.get("error").is_some()) {
                        reply(&refusal);
                    }
                    return;
                };
                let response = response.and_then(|response| match response.get("id") {
                    Some(_) => Ok(response),
                    None => Err(Failure::new(3, "bad_response", "the host sent no reply")),
                }).unwrap_or_else(|failure| answer(&id, failure));
                if let Some(version) = response["result"]["protocolVersion"].as_str() {
                    lock(state).version = Some(version.into());
                }
                reply(&response);
            });
        }
        Ok(())
    })
}

/// The commands that speak MCP over any [`Link`].
fn speak(link: &mut Link, options: &Options, out: &mut dyn Write) -> Result<(), Failure> {
    let deadline = deadline(options, DEFAULT_TIMEOUT);
    let words = &options.command[1..];
    if let Some(folder) = options.save_image.as_deref().and_then(Path::parent) {
        if !folder.as_os_str().is_empty() && !folder.is_dir() {
            return Err(format!("the folder of --save-image does not exist: {}", folder.display()).into());
        }
    }
    match (options.command[0].as_str(), words.first().map(String::as_str)) {
        ("call", Some(name)) if !name.contains('=') && name != "--json" => {
            let mut arguments = call_arguments(&words[1..])?;
            if options.full {
                arguments.insert("reply".into(), json!("full"));
            }
            let result = link.call(name, Value::Object(arguments), deadline)
                .map_err(|failure| with_text_hint(failure, &words[1..]))?;
            write_json(out, &plain_result(&result, options.save_image.as_deref())?)
        }
        ("call", _) => Err("call requires a tool name; `njc tools search WORDS` finds one".to_owned().into()),
        ("tools", Some("describe")) => match &words[1..] {
            [] => Err("tools describe requires a tool name".to_owned().into()),
            names => describe_tools(link, names, deadline, out),
        },
        ("tools", Some("search")) => match &words[1..] {
            [] => Err("tools search requires a word".to_owned().into()),
            words => search_tools(link, words, deadline, out),
        },
        ("wait", None) => wait(link, options, deadline, out),
        ("wait", _) => Err("wait takes only --types and --timeout".to_owned().into()),
        _ => {
            let (method, params) = rpc_for(&options.command)?;
            let response = link.request(LEGACY, &method, params, deadline)?;
            if let Some(error) = response.get("error") {
                return Err(rpc_error(error));
            }
            let refusal = if method == "tools/call" { tool_error(&response["result"]) } else { None };
            let plain = (options.result || options.save_image.is_some()) && refusal.is_none();
            let output = if plain {
                format!("{:#}\n", plain_result(&response["result"], options.save_image.as_deref())?)
            } else if options.summary && !options.raw_json {
                summarize(&options.command, &response).unwrap_or_else(|| format!("{response}\n"))
            } else {
                format!("{response}\n")
            };
            write_out(out, &output)?;
            match refusal {
                Some(error) if !options.ignore_tool_error => Err(Failure::refused(&error, &options.command[2])),
                _ => Ok(()),
            }
        }
    }
}

/// `default` applies without `--timeout`; zero means no limit.
fn deadline(options: &Options, default: Duration) -> Option<Instant> {
    let timeout = options.timeout.unwrap_or(default);
    (!timeout.is_zero()).then(|| Instant::now() + timeout)
}

fn execute(options: &Options, out: &mut (dyn Write + Send)) -> Result<(), Failure> {
    if options.help {
        return write_out(out, &format!("{USAGE}\n")).map(drop);
    }
    if options.version {
        return write_out(out, &format!("njc {}\n", env!("CARGO_PKG_VERSION"))).map(drop);
    }
    match options.command[0].as_str() {
        "hosts" => return hosts(&options.command[1..], out),
        "start" => return start(options, out),
        "open" => return open_desk(options, out),
        "stop" | "events" | "bridge" if options.command.len() > 1 => {
            return Err(format!("{} takes no words", options.command[0]).into());
        }
        "stop" => return stop(options, deadline(options, DEFAULT_TIMEOUT), out),
        "bridge" => return bridge(options, io::stdin().lock(), out),
        // It runs until interrupted unless a time is given.
        "events" => {
            let deadline = deadline(options, Duration::ZERO);
            return events(&resolve(options)?.endpoint, options, deadline, out);
        }
        _ => {}
    }
    let mut link = Link::open(options)?;
    speak(&mut link, options, out)?;
    match &mut link {
        Link::Project(session) => save_project(session, options),
        _ => Ok(()),
    }
}

/// Run one njc invocation and return the text it prints on standard output.
pub fn run(args: &[String], env_url: &str, env_bearer: &str) -> Result<String, String> {
    let mut output = Vec::new();
    execute(&parse_options(args, env_url, env_bearer)?, &mut output).map_err(|failure| failure.message)?;
    String::from_utf8(output).map_err(|error| error.to_string())
}

/// Run one njc invocation on the standard streams and return its exit status.
pub fn main(args: &[String], env_url: &str, env_bearer: &str) -> i32 {
    let options = parse_options(args, env_url, env_bearer);
    let json_errors = match &options {
        Ok(options) => options.json_errors,
        Err(_) => args.iter().any(|arg| arg == "--json-errors"),
    };
    match options.map_err(Failure::from).and_then(|options| execute(&options, &mut io::stdout())) {
        Ok(()) => 0,
        Err(failure) => {
            let _ = io::stderr().write_all(failure.report(json_errors).as_bytes());
            failure.status
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(kind: HostKind, port: u16) -> HostRecord {
        HostRecord::new(kind, SocketAddr::from(([127, 0, 0, 1], port)), HostAuth::None, "")
    }

    /// The other rules of the choice run against real sockets in `tests/njc_cli.rs`; port 8088 may be taken there.
    #[test]
    fn the_host_on_the_default_port_comes_first_but_no_studio_unasked() {
        let port = |live: &[HostRecord], kind| choose(live, kind).map(|host| host.map(|host| host.address.port()))
            .map_err(|failure| failure.code);
        let cores = [host(HostKind::Core, 9001), host(HostKind::Editor, DEFAULT_PORT), host(HostKind::Core, 9002)];
        assert_eq!(port(&cores, None), Ok(Some(DEFAULT_PORT)));
        assert_eq!(port(&cores, Some(HostKind::Core)), Err("ambiguous_host".into()));
        let studio = [host(HostKind::Studio, DEFAULT_PORT), host(HostKind::Core, 9001)];
        assert_eq!(port(&studio, None), Ok(Some(9001)));
        assert_eq!(port(&studio, Some(HostKind::Studio)), Ok(Some(DEFAULT_PORT)));
        assert_eq!(port(&[], None), Ok(None));
    }
}
