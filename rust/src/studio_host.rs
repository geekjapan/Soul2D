//! The VTuber Studio this process started or joined, and the way `studio_*` calls take to it.
//!
//! The calls need no session: the connection threads, the stdio host and `Session::handle_mcp` share one
//! [`StudioLink`] and forward through [`forward`], so a long wait in the Studio holds up no edit.
//!
//! The Studio is a Python process. Its modules and its page are compiled into this library and reach it through
//! its stdin, which afterwards tells it that this process is still there.

use crate::api_error::{classify, known_code, ApiError, ARGUMENTS_NOT_OBJECT};
use crate::host_registry::{self, HostKind};
use crate::mcp_http::{random_token, read_token_file};
use crate::settings::app_config_dir;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Exists only where a Studio can be started; the Studio itself serves the others.
const START: &str = "studio_start";
/// How a person grants from outside. The Studio reads it too, unless it is started with `--agent-allow`.
const ALLOW: &str = "SOUL2D_STUDIO_ALLOW";
const GRANTS: [&str; 4] = ["record", "devices", "guest", "broadcast"];
/// How long `studio_start` waits for the desk before it answers `starting`.
const START_WAIT: Duration = Duration::from_secs(25);
/// Longer than the longest `timeoutMs` of a tool, 25 s.
const CALL_WAIT: Duration = Duration::from_secs(35);
/// For a request that the Studio answers at once.
const SHORT_WAIT: Duration = Duration::from_secs(5);
/// The Studio closes the connection on a longer body, and its reply can be lost with it.
const MAX_CALL: usize = 1024 * 1024;
/// A picture of 48 MiB in base64, and its facts.
const MAX_REPLY: u64 = 72 * 1024 * 1024;

const BOOT: &str = r#"
import importlib.util, json, os, sys
# A Studio that outlives its host must not hold the host's locks and pipes.
os.closerange(3, 1024)
payload = bytearray()
while b"\n" not in payload:
    chunk = os.read(0, 65536)
    if not chunk:
        sys.exit(1)
    payload.extend(chunk)
line, _, initial = payload.partition(b"\n")
files = json.loads(line)
modules = {k: files.pop(k) for k in list(files) if k.endswith(".py")}
class Embedded:
    def find_spec(self, name, path=None, target=None):
        return importlib.util.spec_from_loader(name, self) if name+".py" in modules else None
    def create_module(self, spec):
        return None
    def exec_module(self, module):
        name = module.__name__+".py"
        exec(compile(modules[name], name, "exec"), module.__dict__)
sys.meta_path.insert(0, Embedded())
exec(compile(modules["host.py"], "host.py", "exec"))
main({k:v.encode() for k,v in files.items()}, managed=True, initial=bytes(initial))
"#;

const TOOLS_JSON: &str = include_str!("../../tools/studio/tools.json");

macro_rules! embed {
    ($($name:literal)*) => { &[$(($name, include_str!(concat!("../../tools/studio/", $name)))),*] };
}

/// Every module of the host and every file of its page.
const FILES: &[(&str, &str)] = embed![
    "host.py" "control.py" "browser.py" "signals.py" "takes.py" "recording.py" "broadcast.py"
    "index.html" "studio.css" "desk.js" "agent_desk.js" "agent_motion.js" "voice.js" "library.js" "motion.js"
    "visemes.js" "hands.js" "wardrobe.js" "wardrobe_ui.js" "peer.js" "remote_motion.js" "guest.js" "performance.js"
    "performance_ui.js" "stage.js" "vision.js" "camera.js" "audio.js" "media.js" "webm.js" "live.js"
];

static DEFINITIONS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let mut file: Value = serde_json::from_str(TOOLS_JSON).expect("tools.json is JSON");
    serde_json::from_value(file["tools"].take()).expect("tools.json has a list of tools")
});

fn definition(name: &str) -> Option<&'static Value> {
    DEFINITIONS.iter().find(|tool| tool["name"] == name)
}

/// Whether [`forward`] answers the tool `name`.
pub fn route(name: &str) -> bool {
    definition(name).is_some()
}

/// The definitions of the Studio tools, as `tools/list` gives them.
pub(crate) fn tools() -> Vec<Value> {
    let public = |tool: &Value| -> Value {
        ["name", "title", "description", "inputSchema", "annotations"].into_iter()
            .map(|key| (key.to_owned(), tool[key].clone()))
            .collect()
    };
    DEFINITIONS.iter().map(public).collect()
}

/// The manifest's `effect` of a Studio tool.
pub(crate) fn effect(name: &str) -> Option<&'static str> {
    definition(name)?["effect"].as_str()
}

/// The open document, for a `studio_start` that names no model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentInfo {
    pub path: PathBuf,
    pub modified: bool,
}

#[derive(Clone)]
struct Endpoint {
    address: SocketAddr,
    token: String,
    pid: u32,
}

struct Running {
    /// `None` when the Studio was joined, not started.
    child: Option<Child>,
    /// Its end tells the Studio that this process is gone.
    stdin: Option<ChildStdin>,
    exits_with_client: bool,
    /// Empty until the Studio listens.
    endpoint: Arc<OnceLock<Endpoint>>,
}

impl Running {
    fn ended(&mut self) -> bool {
        match (&mut self.child, self.endpoint.get()) {
            (Some(child), _) => !matches!(child.try_wait(), Ok(None)),
            // A Studio removes its token file when it exits, and the next one on that port has another token.
            (None, Some(joined)) => read_token_file(joined.address.port())
                .is_none_or(|(address, token)| (address, token.as_str()) != (joined.address, &joined.token)),
            (None, None) => true,
        }
    }
}

/// At most one Studio, shared by every thread that forwards calls. Each method locks only to look at the slot or
/// to fill it: waiting for the Studio happens without the lock.
#[derive(Default)]
pub struct StudioLink {
    running: Mutex<Option<Running>>,
}

impl StudioLink {
    /// Starts or joins a Studio (`studio_start`) and waits until its desk is there, 25 s at most. `document` is the
    /// open one, `None` for a document with no file.
    pub fn start(&self, args: &Value, document: Option<DocumentInfo>) -> Result<Value, ApiError> {
        check_start(args)?;
        if let Some(port) = args["attach"].as_u64() {
            return self.attach(port as u16);
        }
        let models = models(args, document)?;
        let grants = grants(args, &person_grants())?;
        let mut options: Vec<OsString> = Vec::new();
        if args["headless"] != false {
            options.push("--headless".into());
        }
        if args["virtualCamera"] == true {
            options.push("--virtual-camera".into());
        }
        for (key, flag) in [("height", "--height"), ("workers", "--workers"), ("oscPort", "--osc-port")] {
            if let Some(number) = args[key].as_u64() {
                options.extend([flag.into(), number.to_string().into()]);
            }
        }
        for (key, flag) in [("recordings", "--recordings"), ("assets", "--assets")] {
            if let Some(folder) = args[key].as_str() {
                options.extend([flag.into(), absolute(key, folder)?.into()]);
            }
        }
        options.extend(models.into_iter().map(PathBuf::into_os_string));
        let mut log = log_file().map_err(|error| failed(format!("The VTuber Studio needs a temporary file. {error}")))?;
        let stderr = log.try_clone().map_err(|error| failed(error.to_string()))?;
        let (pid, endpoint) = self.launch(&grants, options, args["exitWithClient"] == true, stderr.into())?;
        let deadline = Instant::now() + START_WAIT;
        loop {
            // Another call can have ended this Studio and started the next.
            if !self.slot().as_ref().is_some_and(|running| Arc::ptr_eq(&running.endpoint, &endpoint)) {
                return Err(start_failure(&mut log));
            }
            let status = endpoint.get().and_then(|endpoint| post(endpoint, "studio_status", &json!({}), SHORT_WAIT).ok());
            let ready = status.is_some_and(|status| status["connected"] == true);
            if ready || Instant::now() >= deadline {
                return Ok(json!({
                    "state": if ready { "ready" } else { "starting" },
                    "port": endpoint.get().map(|endpoint| endpoint.address.port()),
                    "pid": endpoint.get().map_or(pid, |endpoint| endpoint.pid),
                    "grants": grants,
                }));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The editor's button: the desk of `model` in the person's browser. It ends with this process and does not wait
    /// for the desk.
    pub fn open_desk(&self, model: &Path) -> Result<(), ApiError> {
        let model = model.canonicalize().map_err(|error| ApiError::new("file_refused", error.to_string()))?;
        let mut options = Vec::new();
        if let Some(assets) = std::env::var_os("SOUL2D_STUDIO_ASSETS") {
            options.extend(["--assets".into(), assets]);
        }
        options.push(model.into_os_string());
        let grants = allowed(&person_grants())?;
        self.launch(&grants, options, true, Stdio::inherit()).map(drop)
    }

    /// The button again: ends the Studio, with its recording saved. It runs until then. Returns at once.
    pub fn stop(&self) -> Result<(), ApiError> {
        {
            let mut slot = self.slot();
            let Some(running) = slot.as_mut() else { return Ok(()) };
            if running.exits_with_client {
                running.stdin = None;
                return Ok(());
            }
        }
        let outcome = self.request("studio_quit", &json!({"wait": "none"}), SHORT_WAIT).map(drop);
        // What refuses an agent does not refuse the person. A signal leaves the Studio less time to save.
        #[cfg(unix)]
        if outcome.as_ref().is_err_and(|error| matches!(error.code, "paused_by_operator" | "studio_starting")) {
            if let Some(child) = self.slot().as_ref().and_then(|running| running.child.as_ref()) {
                // Nobody has waited for it yet, so this is still its number.
                unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                return Ok(());
            }
        }
        outcome
    }

    /// Calls `tool` of the running Studio and blocks until it answers. The result is the `result` object of the
    /// Studio's `/api` reply, with the reply's `images` as its member `images`.
    pub fn call(&self, tool: &str, args: &Value) -> Result<Value, ApiError> {
        crate::mcp::declared_arguments(tool, args)?;
        self.request(tool, args, CALL_WAIT)
    }

    pub fn running(&self) -> bool {
        self.slot().is_some()
    }

    /// The slot, emptied if its Studio has ended.
    fn slot(&self) -> MutexGuard<'_, Option<Running>> {
        let mut slot = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.as_mut().is_some_and(Running::ended) {
            *slot = None;
        }
        slot
    }

    fn free_slot(&self) -> Result<MutexGuard<'_, Option<Running>>, ApiError> {
        let slot = self.slot();
        if slot.is_some() {
            return Err(ApiError::new("already_active", "This host has a VTuber Studio. End it with studio_quit first."));
        }
        Ok(slot)
    }

    fn launch(&self, grants: &[&str], options: Vec<OsString>, exits_with_client: bool, stderr: Stdio)
        -> Result<(u32, Arc<OnceLock<Endpoint>>), ApiError> {
        let mut slot = self.free_slot()?;
        let mut command = host_command().map_err(failed)?;
        let grants = ["none"].iter().chain(grants).copied().collect::<Vec<_>>().join(",");
        command.args(["--mcp-http", "--announce", "--agent-allow", &grants]);
        if exits_with_client {
            command.arg("--exit-with-client");
        }
        command.args(options).stdout(Stdio::piped()).stderr(stderr);
        // Ctrl+C in the terminal of this process must not end a Studio that outlives it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x200); // CREATE_NEW_PROCESS_GROUP
        let mut child = spawn(&mut command).map_err(failed)?;
        let endpoint = Arc::<OnceLock<Endpoint>>::default();
        let (announced, stdout) = (endpoint.clone(), BufReader::new(child.stdout.take().unwrap()));
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if let Some(endpoint) = announcement(&line) {
                    let _ = announced.set(endpoint);
                }
            }
        });
        let pid = child.id();
        let stdin = child.stdin.take();
        *slot = Some(Running { child: Some(child), stdin, exits_with_client, endpoint: endpoint.clone() });
        Ok((pid, endpoint))
    }

    fn attach(&self, port: u16) -> Result<Value, ApiError> {
        drop(self.free_slot()?);
        let missing = || ApiError::new("not_found", "No VTuber Studio of this account listens on that port.");
        // Only a Studio: a core or an editor would send the calls on, perhaps back to this process.
        let host = host_registry::list().map_err(failed)?.into_iter()
            .find(|host| host.address.port() == port && host.kind == HostKind::Studio)
            .ok_or_else(missing)?;
        let (address, token) = read_token_file(port)
            .filter(|(address, _)| address.ip().is_loopback())
            .ok_or_else(missing)?;
        let endpoint = Endpoint { address, token, pid: host.pid };
        let status = post(&endpoint, "studio_status", &json!({}), SHORT_WAIT)?;
        let endpoint = Arc::new(endpoint.into());
        *self.free_slot()? = Some(Running { child: None, stdin: None, exits_with_client: false, endpoint });
        Ok(json!({
            "state": if status["connected"] == true { "ready" } else { "starting" },
            "port": port,
            "pid": host.pid,
            "grants": status["agent"]["grants"],
        }))
    }

    fn request(&self, tool: &str, args: &Value, limit: Duration) -> Result<Value, ApiError> {
        let endpoint = match self.slot().as_ref() {
            None => return Err(offline("No VTuber Studio is running. Call studio_start first.")),
            Some(running) => running.endpoint.get().cloned()
                .ok_or_else(|| ApiError::new("studio_starting", "The VTuber Studio is still starting. Try again."))?,
        };
        let result = post(&endpoint, tool, args, limit);
        // Every way of ending removes the slot at once: a Studio that quits exits after its reply, and one that was
        // joined and then killed leaves its token file.
        let quit = tool == "studio_quit" && result.as_ref().is_ok_and(|record| record["state"] == "ended");
        let lost = result.as_ref().is_err_and(|error| matches!(error.code, "studio_offline" | "unauthorized"));
        if quit || lost {
            let mut slot = self.slot();
            let same = |running: &&mut Running| running.endpoint.get().is_some_and(|now| now.token == endpoint.token);
            if slot.as_mut().filter(same).is_some_and(|running| quit || running.child.is_none()) {
                if let Some(mut child) = slot.take().and_then(|running| running.child) {
                    std::thread::spawn(move || child.wait());
                }
            }
        }
        result
    }
}

/// `soul2d-core --studio …` and `soul2d-editor --studio …`: runs a Studio in the foreground and gives its exit code.
pub fn run_cli(args: Vec<OsString>) -> i32 {
    run_foreground(&args).unwrap_or_else(|message| {
        eprintln!("{message}");
        1
    })
}

fn run_foreground(args: &[OsString]) -> Result<i32, String> {
    let mcp = args.iter().any(|arg| arg == "--mcp");
    let mut command = host_command()?;
    if !mcp {
        command.arg("--exit-with-client");
    }
    let mut child = spawn(command.args(args))?;
    // Without --mcp the pipe only tells the Studio that this process is there.
    let mut input = child.stdin.take();
    if let Some(mut input) = input.take_if(|_| mcp) {
        std::thread::spawn(move || {
            // Not io::copy: on Linux it splices, which holds the pipe while a socket on stdin is idle.
            let (mut stdin, mut chunk) = (io::stdin().lock(), [0; 8192]);
            loop {
                match stdin.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(length) => if input.write_all(&chunk[..length]).is_err() { break },
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
    }
    Ok(child.wait().map_err(|error| error.to_string())?.code().unwrap_or(1))
}

/// The Studio host with what every launch gives it. Options that follow win over these.
fn host_command() -> Result<Command, String> {
    let core = std::env::current_exe().map_err(|error| error.to_string())?
        .with_file_name(if cfg!(windows) { "soul2d-core.exe" } else { "soul2d-core" });
    if !core.is_file() {
        return Err("The VTuber Studio needs soul2d-core in the folder of this program.".into());
    }
    let mut command = Command::new(if cfg!(windows) { "python.exe" } else { "python3" });
    command.args(["-I", "-c", BOOT, "--core"]).arg(core)
        .arg("--config-dir").arg(app_config_dir()?)
        .stdin(Stdio::piped());
    Ok(command)
}

/// Starts the host and gives it its files.
fn spawn(command: &mut Command) -> Result<Child, String> {
    let mut child = command.spawn().map_err(|error| format!("The VTuber Studio needs Python 3. {error}"))?;
    let mut files: serde_json::Map<String, Value> =
        FILES.iter().map(|(name, text)| ((*name).into(), json!(text))).collect();
    files.insert("tools.json".into(), json!(TOOLS_JSON));
    files.insert("version".into(), json!(env!("CARGO_PKG_VERSION")));
    if let Err(error) = writeln!(child.stdin.as_mut().unwrap(), "{}", Value::Object(files)) {
        let _ = child.wait();
        return Err(format!("The VTuber Studio did not start. {error}"));
    }
    Ok(child)
}

/// The address and bearer of the Studio that printed `line`, if it is its announcement.
fn announcement(line: &str) -> Option<Endpoint> {
    let line: Value = serde_json::from_str(line).ok()?;
    let (address, token) = read_token_file(line["port"].as_u64()?.try_into().ok()?)?;
    address.ip().is_loopback().then_some(Endpoint { address, token, pid: line["pid"].as_u64()? as u32 })
}

/// What the Studio writes on stderr. It has no name, so it goes with the last process that holds it.
fn log_file() -> io::Result<File> {
    let path = std::env::temp_dir().join(format!("soul2d-studio-{}.log", random_token().map_err(io::Error::other)?));
    let mut options = std::fs::OpenOptions::new();
    options.read(true).append(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(&path)?;
    let _ = std::fs::remove_file(&path);
    Ok(file)
}

/// The last line of `log`: `code: message` from a Studio that knows why it cannot start.
fn start_failure(log: &mut File) -> ApiError {
    let mut text = Vec::new();
    let _ = log.rewind().and_then(|()| log.read_to_end(&mut text));
    let text = String::from_utf8_lossy(&text);
    let line = text.lines().rfind(|line| !line.trim().is_empty()).unwrap_or_default();
    match line.split_once(": ").and_then(|(code, message)| Some((known_code(code)?, message))) {
        Some((code, message)) => ApiError::new(code, message),
        None => ApiError::with_details("operation_failed", "The VTuber Studio did not start. details.log is its last line.",
            json!({"log": line})),
    }
}

fn failed(message: String) -> ApiError {
    ApiError::new("operation_failed", message)
}

fn offline(message: &str) -> ApiError {
    ApiError::new("studio_offline", message)
}

fn invalid(path: &str, message: impl Into<String>) -> ApiError {
    ApiError::with_details("invalid_argument", message, json!({"path": path}))
}

/// `POST /api/<tool>` of the Studio.
fn post(endpoint: &Endpoint, tool: &str, args: &Value, limit: Duration) -> Result<Value, ApiError> {
    let body = args.to_string();
    if body.len() > MAX_CALL {
        return Err(ApiError::new("too_large", "A call of the VTuber Studio has at most 1 MiB."));
    }
    let request = format!(
        "POST /api/{tool} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        endpoint.address, endpoint.token, body.len());
    let mut reply = Vec::new();
    let mut exchange = || -> io::Result<()> {
        let mut stream = TcpStream::connect_timeout(&endpoint.address, SHORT_WAIT)?;
        stream.set_read_timeout(Some(limit))?;
        stream.set_write_timeout(Some(limit))?;
        stream.write_all(request.as_bytes())?;
        stream.take(MAX_REPLY).read_to_end(&mut reply).map(drop)
    };
    let outcome = exchange();
    let body = reply.windows(4).position(|end| end == b"\r\n\r\n").map_or(&[][..], |end| &reply[end + 4..]);
    let Ok(mut body) = serde_json::from_slice::<Value>(body) else {
        return Err(match outcome {
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
                ApiError::new("timeout", "The VTuber Studio did not answer in time."),
            Ok(()) if !reply.is_empty() => ApiError::new("internal_error", "The VTuber Studio gave no valid reply."),
            _ => offline("The VTuber Studio does not answer. It may have ended."),
        });
    };
    if body["ok"] != true {
        let error = &body["error"];
        return Err(ApiError::with_details(error["code"].as_str().and_then(known_code).unwrap_or("internal_error"),
            error["message"].as_str().unwrap_or("The VTuber Studio refused the call."), error["details"].clone()));
    }
    let (mut result, images) = (body["result"].take(), body["images"].take());
    if let (Some(result), true) = (result.as_object_mut(), images.is_array()) {
        result.insert("images".into(), images);
    }
    Ok(result)
}

fn person_grants() -> String {
    std::env::var(ALLOW).unwrap_or_default()
}

/// The grants in the text of [`ALLOW`]: `record`, and each name. `none` takes away what came before it.
fn allowed(names: &str) -> Result<Vec<&'static str>, ApiError> {
    let mut given = vec!["record"];
    for name in names.split(',').map(str::trim).filter(|name| !name.is_empty()) {
        if name == "none" {
            given.clear();
        } else {
            given.push(GRANTS.into_iter().find(|grant| *grant == name)
                .ok_or_else(|| failed(format!("{ALLOW} is a list of none, {}.", GRANTS.join(", "))))?);
        }
    }
    Ok(GRANTS.into_iter().filter(|grant| given.contains(grant)).collect())
}

/// The grants of a `studio_start`: those of the person, or the ones among them that `args` names.
fn grants(args: &Value, person: &str) -> Result<Vec<&'static str>, ApiError> {
    let allowed = allowed(person)?;
    let Some(wanted) = args["grants"].as_array() else { return Ok(allowed) };
    let wanted: Vec<&str> = GRANTS.into_iter().filter(|grant| wanted.iter().any(|name| name == grant)).collect();
    if let Some(grant) = wanted.iter().find(|grant| !allowed.contains(grant)) {
        return Err(ApiError::with_details("grant_required",
            format!("A person must allow {grant} first: with {ALLOW} in the environment of this host."),
            json!({"grant": grant})));
    }
    Ok(allowed.into_iter().filter(|grant| wanted.contains(grant)).collect())
}

/// The models of a `studio_start`: those `args` names, or the open document.
fn models(args: &Value, document: Option<DocumentInfo>) -> Result<Vec<PathBuf>, ApiError> {
    if let Some(models) = args["models"].as_array() {
        return models.iter().enumerate().map(|(index, model)| {
            let key = format!("models[{index}]");
            let path = absolute(&key, model.as_str().unwrap_or_default())?;
            path.canonicalize().ok().filter(|path| path.is_file()).ok_or_else(|| ApiError::with_details("file_refused",
                format!("{key} is not a file that can be read."), json!({"path": key})))
        }).collect();
    }
    let document = document.ok_or_else(|| ApiError::new("no_document", "Name the models: no saved document is open."))?;
    if !document.path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("inx") || kind.eq_ignore_ascii_case("inp")) {
        return Err(ApiError::new("wrong_format", "The open document is not a saved INX or INP file. Name the models."));
    }
    if document.modified {
        return Err(ApiError::new("unsaved_changes", "Save the open document first, or name the models."));
    }
    Ok(vec![document.path])
}

fn absolute(key: &str, path: &str) -> Result<PathBuf, ApiError> {
    let path = PathBuf::from(path);
    if path.is_absolute() { Ok(path) } else { Err(invalid(key, format!("{key} must be an absolute path."))) }
}

/// `studio_start` is the one Studio tool whose values no Studio checks.
fn check_start(args: &Value) -> Result<(), ApiError> {
    let Some(given) = args.as_object() else { return Err(classify(ARGUMENTS_NOT_OBJECT.into())) };
    crate::mcp::declared_arguments(START, args)?;
    let start = definition(START).expect("tools.json defines studio_start");
    for (key, value) in given {
        check_value(key, value, &start["inputSchema"]["properties"][key])?;
    }
    let broken = [
        given.contains_key("attach") && given.len() > 1,
        args["workers"].as_u64() > Some(1) && args["models"].as_array().is_some_and(|models| models.len() > 1),
    ];
    match broken.iter().position(|broken| *broken) {
        Some(rule) => Err(invalid("", start["rules"][rule]["text"].as_str().unwrap_or_default())),
        None => Ok(()),
    }
}

/// The keywords that the schema of `studio_start` uses.
fn check_value(path: &str, value: &Value, schema: &Value) -> Result<(), ApiError> {
    let fits = match schema["type"].as_str() {
        Some("string") => value.is_string(),
        Some("boolean") => value.is_boolean(),
        Some("integer") => value.is_i64() || value.is_u64(),
        _ => value.is_array(),
    };
    if !fits {
        return Err(invalid(path, format!("{path} must be of type {}.", schema["type"].as_str().unwrap_or_default())));
    }
    if schema["enum"].as_array().is_some_and(|values| !values.contains(value)) {
        return Err(invalid(path, format!("{path} must be one of {}.", schema["enum"])));
    }
    let size = value.as_f64()
        .or(value.as_str().map(|text| text.chars().count() as f64))
        .or(value.as_array().map(|items| items.len() as f64));
    for (key, below, text) in [("minimum", true, "at least"), ("minLength", true, "of a length of at least"),
        ("minItems", true, "a list of at least"), ("maximum", false, "at most"), ("maxLength", false, "of a length of at most"),
        ("maxItems", false, "a list of at most")] {
        if schema[key].as_f64().zip(size).is_some_and(|(bound, size)| if below { size < bound } else { size > bound }) {
            return Err(invalid(path, format!("{path} must be {text} {}.", schema[key])));
        }
    }
    // The only pattern is the one of a model.
    let extension = value.as_str().and_then(|text| text.rsplit_once('.')).map(|(_, extension)| extension.to_ascii_lowercase());
    if schema["pattern"].is_string() && !matches!(extension.as_deref(), Some("inx" | "inp")) {
        return Err(invalid(path, format!("{path} must end in .inx or .inp.")));
    }
    for (index, item) in value.as_array().into_iter().flatten().enumerate() {
        check_value(&format!("{path}[{index}]"), item, &schema["items"])?;
    }
    Ok(())
}

/// Runs a tool that [`route`] accepts and gives the result of its MCP `tools/call`. Blocks.
pub fn forward(link: &StudioLink, name: &str, arguments: &Value, document: Option<DocumentInfo>) -> Value {
    tool_result(if name == START { link.start(arguments, document) } else { link.call(name, arguments) })
}

/// Pictures become image content; the rest is text and `structuredContent`.
fn tool_result(outcome: Result<Value, ApiError>) -> Value {
    let mut result = match outcome {
        Ok(result) => result,
        Err(error) => return error.tool_result(),
    };
    let images = result.as_object_mut().and_then(|result| result.remove("images"));
    let mut content: Vec<Value> = images.as_ref().and_then(Value::as_array).into_iter().flatten()
        .map(|image| json!({"type": "image", "mimeType": image["mimeType"], "data": image["data"]}))
        .collect();
    content.push(json!({"type": "text", "text": result.to_string()}));
    json!({"isError": false, "content": content, "structuredContent": result})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../tools/studio/fixtures/control.json")).unwrap()
    }

    #[test]
    fn a_studio_call_is_answered_studio_offline_and_leaves_the_session_alone() {
        fn shared<T: Send + Sync>(_: &T) {}
        let mut session = Session::new();
        shared(session.studio());
        assert!(!session.studio().running());
        let before = session.snapshot();
        for tool in DEFINITIONS.iter() {
            let reply = session.handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool["name"]}})).unwrap();
            assert_eq!(reply["result"]["isError"], true, "{}", tool["name"]);
            let code = match tool["name"].as_str().unwrap() {
                START => "no_document",
                _ if tool["inputSchema"].get("required").is_some() => "invalid_argument",
                _ => "studio_offline",
            };
            assert_eq!(reply["result"]["structuredContent"]["error"]["code"], code, "{}", tool["name"]);
        }
        assert_eq!(session.snapshot(), before);
        let link = session.studio().clone();
        session.handle_request(&json!({"op": "new"}));
        assert!(Arc::ptr_eq(&link, session.studio()), "a new document keeps the Studio");
    }

    #[test]
    fn the_tools_are_those_of_the_studio_without_its_own_keys() {
        assert_eq!(DEFINITIONS.len(), 17);
        for (public, own) in tools().iter().zip(DEFINITIONS.iter()) {
            let keys: Vec<&String> = public.as_object().unwrap().keys().collect();
            assert_eq!(keys, ["annotations", "description", "inputSchema", "name", "title"]);
            for key in keys {
                assert!(!public[key].is_null() && public[key] == own[key], "{key}");
            }
            assert!(route(public["name"].as_str().unwrap()));
        }
        assert_eq!((effect("studio_status"), effect("studio_record")), (Some("-"), Some("file-write")));
        assert!(!route("studio") && effect("new").is_none());
    }

    /// A file missing from [`FILES`] would only show in a Studio started by a binary, not in one run from the source.
    #[test]
    fn the_embedded_files_are_the_page_and_the_modules_of_the_host() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/studio");
        let source = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        let host = source("host.py");
        let page = host.split_once("\nWEB = (").unwrap().1.split_once(')').unwrap().0;
        let mut expected: Vec<String> = page.split('"').skip(1).step_by(2).map(str::to_owned).collect();
        assert!(expected.iter().any(|name| name == "index.html"), "{expected:?}");
        let mut modules = vec!["host.py".to_owned()];
        let mut next = 0;
        while let Some(module) = modules.get(next).cloned() {
            for line in source(&module).lines() {
                if !line.trim_start().starts_with("from ") && !line.trim_start().starts_with("import ") { continue; }
                for word in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                    let name = format!("{word}.py");
                    if folder.join(&name).is_file() && !modules.contains(&name) {
                        modules.push(name);
                    }
                }
            }
            next += 1;
        }
        expected.extend(modules);
        expected.sort();
        let mut embedded: Vec<&str> = FILES.iter().map(|(name, _)| *name).collect();
        embedded.sort();
        assert_eq!(embedded, expected);
    }

    #[test]
    fn studio_start_refuses_what_its_schema_and_rules_refuse() {
        let calls = &fixture()["calls"]["studio_start"];
        for args in calls["good"].as_array().unwrap() {
            assert_eq!(check_start(args), Ok(()), "{args}");
        }
        let bad = calls["bad"].as_array().unwrap().iter().map(|call| call["args"].clone());
        for args in bad.chain([json!([]), json!({"height": 720}), json!({"height": "540"}), json!({"height": null}),
            json!({"workers": 0}), json!({"workers": 5}), json!({"workers": 1.5}), json!({"oscPort": 80}),
            json!({"recordings": ""}), json!({"assets": "a".repeat(4097)}), json!({"models": ["/a.inx", "/b.inx", "/c.inx"]})]) {
            assert_eq!(check_start(&args).unwrap_err().code, "invalid_argument", "{args}");
        }
        assert_eq!(definition(START).unwrap()["rules"].as_array().unwrap().len(), 2, "check_start knows two rules");
        assert_eq!(check_start(&json!({"attach": 1, "headless": true})).unwrap_err().message, "attach takes no other argument.");
        assert_eq!(check_start(&json!({"grants": ["record", "all"]})).unwrap_err().details["path"], "grants[1]");
    }

    #[test]
    fn a_grant_comes_from_the_person_only() {
        for (person, all) in [("", vec!["record"]), ("devices, guest", vec!["record", "devices", "guest"]), ("none", vec![]),
            ("none, broadcast", vec!["broadcast"]), ("devices,none", vec![])] {
            assert_eq!(grants(&json!({}), person), Ok(all), "{person}");
        }
        assert_eq!(grants(&json!({}), "device").unwrap_err().code, "operation_failed", "a wrong name is not passed over");
        assert_eq!(grants(&json!({"grants": ["devices"]}), "devices"), Ok(vec!["devices"]));
        assert_eq!(grants(&json!({"grants": []}), "devices"), Ok(vec![]));
        for (wanted, person) in [("devices", ""), ("record", "none")] {
            let refusal = grants(&json!({"grants": [wanted]}), person).unwrap_err();
            assert_eq!((refusal.code, &refusal.details), ("grant_required", &json!({"grant": wanted})));
        }
    }

    #[test]
    fn a_start_without_models_takes_the_saved_document() {
        let open = |path: &str, modified| models(&json!({}), Some(DocumentInfo { path: path.into(), modified }));
        assert_eq!(open("/a/hero.INX", false), Ok(vec![PathBuf::from("/a/hero.INX")]));
        assert_eq!(open("/a/hero.inx", true).unwrap_err().code, "unsaved_changes");
        assert_eq!(open("/a/hero.cmo3", false).unwrap_err().code, "wrong_format");
        let named = |path: &Path| models(&json!({"models": [path]}), None).map_err(|refusal| refusal.code);
        assert_eq!(named(Path::new("hero.inx")), Err("invalid_argument"));
        assert_eq!(named(&std::env::temp_dir().join("no-such-hero.inx")), Err("file_refused"));
    }

    #[test]
    fn a_reply_of_the_studio_keeps_its_pictures_code_and_details() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = Endpoint { address: listener.local_addr().unwrap(), token: "secret".into(), pid: 1 };
        let answer = |reply: String| {
            let address = endpoint.address;
            std::thread::scope(|scope| {
                let server = scope.spawn(|| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = Vec::new();
                    while !request.ends_with(b"{\"a\":1}") {
                        let mut byte = [0];
                        stream.read_exact(&mut byte).unwrap();
                        request.push(byte[0]);
                    }
                    stream.write_all(reply.as_bytes()).unwrap();
                    String::from_utf8(request).unwrap()
                });
                let outcome = post(&endpoint, "studio_picture", &json!({"a": 1}), SHORT_WAIT);
                let request = server.join().unwrap();
                assert!(request.starts_with("POST /api/studio_picture HTTP/1.1\r\n"), "{request}");
                assert!(request.contains(&format!("\r\nHost: {address}\r\nAuthorization: Bearer secret\r\n")), "{request}");
                outcome
            })
        };
        let ask = |status: &str, body: &Value| answer(format!("HTTP/1.1 {status}\r\n\r\n{body}"));
        let replies = &fixture()["transport"]["api"];
        let picture = ask("200 OK", &replies[1]["body"]).unwrap();
        assert_eq!((&picture["frame"], &picture["images"]), (&json!(9120), &replies[1]["body"]["images"]));
        let refused = ask("409 Conflict", &replies[2]["body"]).unwrap_err();
        assert_eq!(refused.code, "too_many_clips");
        assert_eq!(refused.details, replies[2]["body"]["error"]["details"]);
        assert_eq!(ask("200 OK", &json!("page")).unwrap_err().code, "internal_error");
        assert_eq!(answer(String::new()).unwrap_err().code, "studio_offline", "it was killed during the call");
        drop(listener);
        assert_eq!(post(&endpoint, "studio_status", &json!({}), SHORT_WAIT).unwrap_err().code, "studio_offline");
    }

    #[test]
    fn a_failed_start_gives_the_code_the_studio_wrote() {
        let failure = |text: &str| {
            let mut log = log_file().unwrap();
            log.write_all(text.as_bytes()).unwrap();
            start_failure(&mut log)
        };
        let missing = failure("a warning\nbrowser_missing: Install Chromium.\n\n");
        assert_eq!((missing.code, missing.message.as_str()), ("browser_missing", "Install Chromium."));
        let other = failure("Traceback\nValueError: The model has no visible area\n");
        assert_eq!((other.code, &other.details), ("operation_failed", &json!({"log": "ValueError: The model has no visible area"})));
    }

    #[test]
    fn a_picture_is_image_content_and_its_facts_are_structured() {
        let reply = tool_result(Ok(json!({"frame": 7, "images": [{"mimeType": "image/jpeg", "data": "AA=="}]})));
        assert_eq!(reply["content"][0], json!({"type": "image", "mimeType": "image/jpeg", "data": "AA=="}));
        assert_eq!(reply["structuredContent"], json!({"frame": 7}));
        assert_eq!(reply["content"][1]["text"], r#"{"frame":7}"#);
    }
}
