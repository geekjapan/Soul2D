use serde_json::{json, Value};
use soul2d_core::api_error::ApiError;
use soul2d_core::autosave::{self, Now, Recovery};
use soul2d_core::caller::{Caller, CancelToken, ToolProfile};
use soul2d_core::events::{EventHub, HostState};
use soul2d_core::host_registry::{self, HostAuth, HostKind, HostRecord};
use soul2d_core::http_front::{answer_aside, is_aside, refusal, Calls, Front, FrontOptions, OpenCall};
use soul2d_core::mcp_http::{self, RpcReply};
use soul2d_core::mcp_listener::{Auth, DEFAULT_HOST, DEFAULT_PORT, ENV_BEARER};
use soul2d_core::{mcp_discovery, one_shot, Session};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Stdout, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod studio_publish;

const USAGE: &str = "usage: soul2d-core [--illustration-provider local-v1] --mcp [host options]
       soul2d-core [--illustration-provider local-v1] --mcp-port <port> [--mcp-host <host>] [--no-auth] [host options]
       soul2d-core convert IN OUT [--overwrite] [--model FILE] [--units-per-metre N] [--acknowledge-rights]
       soul2d-core render IN OUT.png [--width N] [--height N] [--value NAME=N[,N]]... [--animation NAME [--frame N]] [--overwrite] [--model FILE]
       soul2d-core export IN OUT.(mp4|webm|mov|gif)|FOLDER/ [--animation NAME] [--fps N] [--width N] [--height N] [--audio FILE] [--overwrite] [--model FILE]
       soul2d-core validate IN [--model FILE]
       soul2d-core [--illustration-provider local-v1]
       soul2d-core --export-command-manifest <path> [--check]
       soul2d-core --studio [--help | studio options]
       soul2d-core --version | --help

Without a command it reads JSON requests from stdin, one a line, and writes one reply a line. Unsaved
changes are gone at the end.

  --illustration-provider local-v1
                      allow the built-in offline illustration provider for this process only
  --mcp               serve MCP on stdin and stdout
  --mcp-port <port>   serve MCP (POST /mcp) and the HTTP API (/api, /openapi.json) on this port; 0 picks a free port
  --mcp-host <host>   bind address, default 127.0.0.1; a non-loopback host requires SOUL2D_MCP_BEARER
  --no-auth           serve a loopback host without a bearer token
  --studio            run a VTuber Studio in the foreground; --studio --help lists its options
  --export-command-manifest <path>
                      write the MCP tool manifest as JSON; with --check, exit 1 if the file differs
Host options:
  --project <path>    open an existing project instead of starting blank; a bare <path> does the same
  --tools core|all    list only the everyday tools, or all of them (default); every tool stays callable
  --no-autosave       do not keep a recovery snapshot of unsaved changes, which is written once a minute and at the end
SOUL2D_MCP_BEARER, when set, is the bearer token every HTTP request must present. Without it (and without
--no-auth) a random token is generated and written with the listening address, readable by the owner only, to
mcp-<port>.token in the config directory, where njc finds it.
";
/// How often a host looks at its background jobs and its autosave timer.
const TICK: Duration = Duration::from_secs(1);
const AUTOSAVE_SECS: u64 = 60;
/// How often a host that has nothing to do looks whether it was told to end.
const POLL: Duration = Duration::from_millis(200);
/// Lines from stdin that wait for the session, and calls that wait beside it.
const QUEUE: usize = 256;
const MAX_ASIDE: usize = 64;

/// Set by Ctrl+C and by the signals that end a process. A host then ends as if its client had gone.
static ENDING: AtomicBool = AtomicBool::new(false);

fn ending() -> bool {
    ENDING.load(Ordering::SeqCst)
}

/// The second signal ends the process at once.
#[cfg(unix)]
fn catch_signals() {
    extern "C" fn end(_: libc::c_int) {
        ENDING.store(true, Ordering::SeqCst);
    }
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic. A signal that is ignored, as under nohup, stays so.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut action) == 0 && action.sa_sigaction != libc::SIG_IGN {
                action.sa_sigaction = end as extern "C" fn(libc::c_int) as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART | libc::SA_RESETHAND;
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }
}

/// The second Ctrl+C ends the process at once.
#[cfg(windows)]
fn catch_signals() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    extern "system" fn end(event: u32) -> i32 {
        const CTRL_BREAK_EVENT: u32 = 1;
        if ENDING.swap(true, Ordering::SeqCst) {
            return 0;
        }
        // Windows ends the process when this returns for a closed window, and by itself after some seconds.
        while event > CTRL_BREAK_EVENT {
            thread::sleep(POLL);
        }
        1
    }
    // SAFETY: the handler runs on a thread of its own and only stores to an atomic.
    unsafe { SetConsoleCtrlHandler(end, 1) };
}

#[cfg(not(any(unix, windows)))]
fn catch_signals() {}

fn main() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--studio") {
        std::process::exit(soul2d_core::studio_host::run_cli(std::env::args_os().skip(2).collect()));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A private publisher reads a stream key. Do not include its errors in crash reports.
    if args == ["--studio-publish"] {
        if let Err(error) = studio_publish::run(io::stdin().lock(), io::stdout().lock()) {
            std::process::exit(studio_publish::exit_code(error.as_ref()));
        }
        return;
    }
    soul2d_core::crashdump::install("soul2d-crashdump");
    let mut args = args;
    let local = args.iter().position(|arg| arg == "--illustration-provider").is_some_and(|at| {
        if args.get(at + 1).is_none_or(|provider| provider != "local-v1") {
            fail("expected provider local-v1", 2);
        }
        args.drain(at..at + 2);
        true
    });
    let args = args.as_slice();
    match args {
        [flag, path] if flag == "--export-command-manifest" => run_manifest(path, false),
        [flag, path, check] if flag == "--export-command-manifest" && check == "--check" => run_manifest(path, true),
        [check, flag, path] if check == "--check" && flag == "--export-command-manifest" => run_manifest(path, true),
        [] => run_jsonl(local),
        [flag] if flag == "--studio-pipe" => {
            if let Err(error) = soul2d_core::studio::serve(io::stdin().lock(), io::stdout().lock()) {
                if error.kind() != io::ErrorKind::BrokenPipe {
                    fail(&error.to_string(), 1);
                }
            }
        }
        [command, ..] if one_shot::COMMANDS.contains(&command.as_str()) => run_one_shot(args, local),
        _ => run_host(args, local),
    }
}

fn run_manifest(path: &str, check: bool) {
    let path = std::path::Path::new(path);
    let outcome = if check { soul2d_core::manifest::check(path) } else { soul2d_core::manifest::write(path) };
    if let Err(message) = outcome {
        fail(&message, 1);
    }
}

fn fail(message: &str, code: i32) -> ! {
    eprintln!("soul2d-core: {message}");
    if code == 2 {
        eprint!("{USAGE}");
    }
    std::process::exit(code);
}

/// `eprintln!` for a host: it goes on when nobody reads its messages any more.
fn note(message: &str) {
    let _ = writeln!(io::stderr(), "{message}");
}

/// A session that reads the user automesh presets where the editor keeps its settings. The directory is
/// created by the first preset that is saved, not here.
fn new_session(local: bool) -> Session {
    let mut session = Session::new();
    session.set_local_illustration_provider(local);
    if let Ok(dir) = soul2d_core::settings::config_dir() {
        session.set_config_dir(dir);
    }
    session
}

/// Headless MCP host: one shared session over HTTP until `host_shutdown`, or over stdio until the input ends.
fn run_host(args: &[String], local: bool) {
    let mut host = None;
    let mut port = None;
    let mut project: Option<String> = None;
    let (mut stdio, mut open, mut autosave, mut tools) = (false, false, true, ToolProfile::All);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = |name: &str| iter.next().cloned().unwrap_or_else(|| fail(&format!("missing value for {name}"), 2));
        match arg.as_str() {
            "--help" | "-h" => return print!("{USAGE}"),
            "--version" => return println!("soul2d-core {}", env!("CARGO_PKG_VERSION")),
            "--mcp" => stdio = true,
            "--mcp-port" => {
                port = Some(value(arg).parse::<u16>().unwrap_or_else(|_| fail("--mcp-port must be 0..65535", 2)));
            }
            "--mcp-host" => host = Some(value(arg)),
            "--no-auth" => open = true,
            "--no-autosave" => autosave = false,
            "--tools" => tools = match value(arg).as_str() {
                "core" => ToolProfile::Core,
                "all" => ToolProfile::All,
                _ => fail("--tools must be core or all", 2),
            },
            "--project" => project = Some(value(arg)),
            flag if flag.starts_with('-') => fail(&format!("unknown option: {flag}"), 2),
            path => {
                project.get_or_insert_with(|| path.to_string());
            }
        }
    }
    if stdio && (host.is_some() || port.is_some() || open) {
        fail("--mcp serves stdin and stdout; it takes no --mcp-port, --mcp-host or --no-auth", 2);
    }
    let host = host.unwrap_or_else(|| DEFAULT_HOST.into());
    let bearer = std::env::var(ENV_BEARER).ok().filter(|token| !token.is_empty());
    if bearer.is_none() && !mcp_http::is_loopback_host(&host) {
        fail("refusing to serve a non-loopback address without SOUL2D_MCP_BEARER", 2);
    }
    let mut session = new_session(local);
    if let Some(path) = project.as_deref().map(str::trim).filter(|path| !path.is_empty()) {
        let opened = session.handle_request(&json!({ "op": "open", "path": path }));
        if opened["succeeded"] != true {
            fail(&format!("failed to open project: {path}"), 1);
        }
    }
    let config = soul2d_core::settings::config_dir().ok().filter(|_| autosave);
    let host_state = Host::new(session, tools, config);
    catch_signals();
    if stdio {
        serve_stdio(host_state);
    } else {
        let (auth, kind) = match bearer {
            Some(token) => (Auth::Configured(token), HostAuth::Env),
            None if open => (Auth::Open, HostAuth::None),
            None => (Auth::Generated(mcp_http::random_token().unwrap_or_else(|error| fail(&error, 1))), HostAuth::TokenFile),
        };
        // D defaults to 8088 when no port is given.
        serve_http(host_state, host, port.unwrap_or(DEFAULT_PORT), auth, kind);
    }
}

/// The session of a headless host, with what lives beside it. Only the main thread has it.
struct Host {
    session: Session,
    events: Arc<EventHub>,
    tools: ToolProfile,
    autosave: Option<Autosave>,
    started: Instant,
    ticked: Instant,
    /// A client closed the host, and with it gave up what was not saved.
    given_up: bool,
}

impl Host {
    fn new(session: Session, tools: ToolProfile, config_dir: Option<PathBuf>) -> Self {
        let events = Arc::new(EventHub::default());
        events.observe(HostState::of(&session));
        Self { session, events, tools, autosave: config_dir.map(Autosave::new), started: Instant::now(),
            ticked: Instant::now(), given_up: false }
    }

    fn now(&self) -> Now {
        let unix = std::time::UNIX_EPOCH.elapsed().map_or(0, |elapsed| elapsed.as_secs());
        Now { mono_secs: self.started.elapsed().as_secs(), unix_secs: unix }
    }

    fn answer(&mut self, message: &Value, mut caller: Caller) -> Option<Value> {
        if self.tools == ToolProfile::Core {
            caller.tools = ToolProfile::Core;
        }
        // What ended by itself before this call is not its doing.
        self.poll();
        let events = self.events.clone();
        let answered = catch_unwind(AssertUnwindSafe(|| self.session.with_caller(caller, |session| {
            let reply = session.handle_host_mcp(message);
            let mut now = HostState::of(session);
            now.jobs = events.latest().map(|before| before.jobs).unwrap_or_default();
            now.poll(session);
            events.observe(now);
            reply
        })));
        let Ok(reply) = answered else {
            return Some(refusal(message, &ApiError::new("internal_error", "internal panic while handling request")));
        };
        let now = self.now();
        self.given_up = succeeded(message, &reply, "host_shutdown");
        if let Some(autosave) = &mut self.autosave {
            let modified = self.events.latest().is_some_and(|state| state.modified) && !self.given_up;
            let restored = succeeded(message, &reply, "recovery_restore").then(|| &message["params"]["arguments"]["id"]);
            autosave.follow(modified, restored.and_then(Value::as_str), now);
        }
        reply
    }

    /// Announces what changes without a request, and returns the present state.
    fn poll(&mut self) -> HostState {
        let mut now = self.events.latest().unwrap_or_default();
        now.op.clear();
        now.client.clear();
        now.poll(&mut self.session);
        self.events.observe(now.clone());
        now
    }

    /// Work that no request asks for.
    fn tick(&mut self) {
        if self.ticked.elapsed() >= TICK {
            self.ticked = Instant::now();
            self.tick_at(self.now());
        }
    }

    /// The end of the host: unsaved work that nobody gave up gets a last snapshot, and the headless Studio it started
    /// ends with it.
    fn finish(mut self) {
        if !self.given_up {
            let now = self.now();
            self.tick_at(Now { mono_secs: now.mono_secs + AUTOSAVE_SECS, ..now });
        }
        self.session.studio().end();
    }

    fn tick_at(&mut self, now: Now) {
        let state = self.poll();
        if let Some(autosave) = &mut self.autosave {
            if let Err(error) = autosave.tick(&mut self.session, &state, now) {
                note(&format!("soul2d-core: autosave failed: {error}"));
            }
        }
    }
}

/// Whether `message` called `tool` and `reply` says that it worked.
fn succeeded(message: &Value, reply: &Option<Value>, tool: &str) -> bool {
    message["method"] == "tools/call" && message["params"]["name"] == tool
        && reply.as_ref().is_some_and(|reply| reply["result"]["isError"] == false)
}

/// One recovery snapshot of unsaved changes, where the editor and `recovery_list` find it after a crash.
struct Autosave {
    recovery: Recovery,
    dir: PathBuf,
    /// The time of the last attempt, and the revisions the snapshot has.
    attempted: u64,
    stored: Option<(u64, u64)>,
}

impl Autosave {
    fn new(config_dir: PathBuf) -> Self {
        let recovery = Recovery::new(&config_dir, Now { mono_secs: 0, unix_secs: 0 });
        Self { recovery, dir: autosave::recovery_dir(&config_dir), attempted: 0, stored: None }
    }

    /// After each request: a saved or discarded document needs no snapshot, and a restored snapshot is this host's own
    /// unless the process that wrote it still runs.
    fn follow(&mut self, modified: bool, restored: Option<&str>, now: Now) {
        let restored = restored.map(|id| self.dir.join(id));
        if !modified || restored.as_deref().is_some_and(|path| self.recovery.current() != Some(path)) {
            self.recovery.release(now);
            self.stored = None;
        }
        if let Some(path) = restored.filter(|path| !autosave::recovery_in_use(path)) {
            self.recovery.adopt(path);
        }
    }

    fn tick(&mut self, session: &mut Session, state: &HostState, now: Now) -> Result<(), String> {
        let revisions = Some((state.revision, state.pose_revision));
        // Another process that restored the snapshot may have removed it.
        let kept = self.stored == revisions && self.recovery.current().is_some_and(Path::exists);
        if !state.modified || kept || now.mono_secs.saturating_sub(self.attempted) < AUTOSAVE_SECS {
            return Ok(());
        }
        self.attempted = now.mono_secs;
        let extension = match state.format.as_str() {
            "live2d.can3" => "can3",
            "live2d.cmo3" => "cmo3",
            _ => "inx",
        };
        let save = |path: &Path| autosave::save_via_session(session, path);
        if self.recovery.tick(true, extension, std::process::id(), now, save)?.is_some() {
            self.stored = revisions;
        }
        Ok(())
    }
}

fn serve_http(mut host: Host, address: String, port: u16, auth: Auth, kind: HostAuth) {
    let token = match &auth {
        Auth::Generated(token) => Some(token.clone()),
        _ => None,
    };
    let open = auth == Auth::Open;
    let tools = host.tools;
    host_registry::remove_stale();
    let front = Front::start(FrontOptions {
        host: address,
        port,
        auth,
        kind: HostKind::Core,
        events: host.events.clone(),
        tools: Arc::new(move |caller| {
            let tools = if tools == ToolProfile::Core { tools } else { caller.tools };
            mcp_discovery::list(&Caller { tools, ..caller.clone() })
        }),
        studio: Some(host.session.studio().clone()),
    }, Arc::new(|| {})).unwrap_or_else(|error| fail(&error, 1));
    let token_path = token.map(|token|
        mcp_http::write_token_file(front.address(), &token).unwrap_or_else(|error| fail(&error, 1)));
    let project = host.events.latest().and_then(|state| state.project_path);
    let title = project.as_deref().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    // A container may have no config directory to write to. Then a client needs the port.
    let registration = host_registry::write(&HostRecord::new(HostKind::Core, front.address(), kind, &title))
        .map_err(|error| note(&format!("warning: {error}")));
    note(&format!("headless MCP host listening on {}", front.url()));
    if open {
        note("warning: --no-auth: any local process can drive this session");
    }
    if let Some(path) = &token_path {
        note(&format!("bearer token written to {}", path.display()));
    }
    while !ending() {
        match front.requests().recv_timeout(POLL) {
            // Dropping the reply of a cancelled call answers it.
            Ok(call) if !call.reply.cancelled() => {
                let answer = host.answer(&call.message, call.caller);
                if succeeded(&call.message, &answer, "host_shutdown") {
                    let (delivered, receipt) = sync_channel(1);
                    call.reply.send(RpcReply::tracked(&call.message, answer, delivered));
                    let _ = receipt.recv();
                    break;
                }
                call.reply.send(RpcReply::plain(answer));
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        host.tick();
    }
    // The front still says that this host runs, so `njc stop` waits for its Studio too.
    host.finish();
    // Before the port is free for another host, which writes files of the same names.
    drop(registration);
    if let Some(path) = token_path {
        let _ = std::fs::remove_file(path);
    }
    drop(front);
}

fn run_one_shot(args: &[String], local: bool) {
    match one_shot::run(&mut new_session(local), args, &mut io::stderr()) {
        Ok(result) => println!("{result}"),
        Err(one_shot::Failure::Refused(message)) => fail(&message, 1),
        Err(one_shot::Failure::Usage(message)) => {
            eprintln!("soul2d-core: {message}");
            std::process::exit(2)
        }
    }
}

fn run_jsonl(local: bool) {
    catch_signals();
    let mut session = new_session(local);
    let (sender, chunks) = sync_channel(1);
    thread::spawn(move || {
        let mut chunk = [0; 64 * 1024];
        while let Ok(count @ 1..) = io::stdin().read(&mut chunk) {
            if sender.send(chunk[..count].to_vec()).is_err() { return }
        }
    });
    let input = BufReader::new(Input { chunks, chunk: io::Cursor::default() });
    soul2d_core::jsonl::serve(&mut session, input, BufWriter::new(io::stdout().lock()));
    // A script ends when it is done. What it did not save is not lost work, so no snapshot is kept.
    Host::new(session, ToolProfile::All, None).finish();
}

/// Stdin that also ends when the host is told to: a blocked read of the real one does not.
struct Input {
    chunks: Receiver<Vec<u8>>,
    chunk: io::Cursor<Vec<u8>>,
}

impl Read for Input {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.chunk.position() == self.chunk.get_ref().len() as u64 {
            match self.chunks.recv_timeout(POLL) {
                Ok(chunk) => self.chunk = io::Cursor::new(chunk),
                Err(RecvTimeoutError::Timeout) if !ending() => {}
                Err(_) => return Ok(0),
            }
        }
        self.chunk.read(buffer)
    }
}

/// What the thread that reads stdin hands to the session, in the order of the lines.
enum Line {
    Call { message: Value, cancel: CancelToken, open: OpenCall },
    /// A line that is refused without the session.
    Refused(Value),
}

/// The side of the stdio host that every thread shares.
#[derive(Clone)]
struct Stdio {
    output: Arc<Mutex<BufWriter<Stdout>>>,
    calls: Arc<Calls>,
    events: Arc<EventHub>,
    studio: Arc<soul2d_core::studio_host::StudioLink>,
    aside: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Stdio {
    fn write(&self, reply: Option<Value>) -> io::Result<()> {
        RpcReply::plain(reply).write_line(&mut *self.output.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Reads until the input ends.
    fn read(&self, lines: &SyncSender<Line>) {
        let mut input = io::stdin().lock();
        let mut line = Vec::new();
        while input.read_until(b'\n', &mut line).is_ok_and(|count| count > 0) {
            let read = std::mem::take(&mut line);
            if read.trim_ascii().is_empty() {
                continue;
            }
            let mut message = match serde_json::from_slice::<Value>(&read) {
                Ok(message) => message,
                Err(error) => {
                    let refused = Line::Refused(mcp_http::parse_error(&format!("parse error: {error}")));
                    if lines.send(refused).is_err() { return }
                    continue;
                }
            };
            if message["method"] == "notifications/cancelled" {
                self.calls.cancel(&message);
                continue;
            }
            if let Err(error) = mcp_discovery::canonical_call(&mut message) {
                if !message["id"].is_null() && lines.send(Line::Refused(refusal(&message, &error))).is_err() { return }
                continue;
            }
            let cancel = CancelToken::default();
            let open = self.calls.open(&message["id"], &cancel);
            // `studio_start` takes the document that the calls before it leave open.
            if is_aside(&message) && message["params"]["name"] != "studio_start" {
                self.answer_aside(message, cancel, open);
            } else if lines.send(Line::Call { message, cancel, open }).is_err() {
                return;
            }
        }
    }

    /// Answers a call that waits on a thread of its own.
    fn answer_aside(&self, message: Value, cancel: CancelToken, open: OpenCall) {
        let mut aside = self.aside.lock().unwrap_or_else(PoisonError::into_inner);
        aside.retain(|worker| !worker.is_finished());
        if aside.len() >= MAX_ASIDE {
            let _ = self.write(Some(refusal(&message, &ApiError::new("busy", "Too many calls are waiting"))));
            return;
        }
        let shared = self.clone();
        aside.push(thread::spawn(move || {
            let reply = answer_aside(&message, &shared.events, Some(&shared.studio), &|| cancel.is_cancelled());
            drop(open);
            let _ = shared.write(reply.filter(|_| !message["id"].is_null()));
        }));
    }
}

fn serve_stdio(mut host: Host) {
    let shared = Stdio {
        output: Arc::new(Mutex::new(BufWriter::new(io::stdout()))),
        calls: Arc::default(),
        events: host.events.clone(),
        studio: host.session.studio().clone(),
        aside: Arc::default(),
    };
    let (sender, lines) = sync_channel(QUEUE);
    let reader = shared.clone();
    thread::spawn(move || reader.read(&sender));
    if serve_lines(&mut host, &shared, &lines) {
        // Nothing changes any more, so a wait has nothing to wait for. Studio calls finish.
        shared.calls.cancel_all();
        let aside = std::mem::take(&mut *shared.aside.lock().unwrap_or_else(PoisonError::into_inner));
        for worker in aside {
            let _ = worker.join();
        }
    }
    host.finish();
}

/// Answers the lines in order. True when the input ended, false when the host has to close at once.
fn serve_lines(host: &mut Host, shared: &Stdio, lines: &Receiver<Line>) -> bool {
    let mut client = Caller::mcp(None, "");
    while !ending() {
        match lines.recv_timeout(POLL) {
            Ok(Line::Refused(reply)) => {
                if shared.write(Some(reply)).is_err() { return false }
            }
            Ok(Line::Call { message, cancel, open }) => {
                if is_aside(&message) {
                    shared.answer_aside(message, cancel, open);
                    continue;
                }
                let reply = if cancel.is_cancelled() {
                    Some(refusal(&message, &ApiError::new("cancelled", "The call was cancelled")))
                } else {
                    host.answer(&message, Caller { cancel, ..client.clone() })
                };
                if let Some(version) = reply.as_ref().and_then(|reply| reply["result"]["protocolVersion"].as_str()) {
                    client = Caller::mcp(Some(version), message["params"]["clientInfo"]["name"].as_str().unwrap_or_default());
                }
                let closes = succeeded(&message, &reply, "host_shutdown");
                if shared.write(reply).is_err() || closes { return false }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return true,
        }
        host.tick();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(host: &mut Host, tool: &str, arguments: Value) -> Value {
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
        let reply = host.answer(&message, Caller::mcp(None, "test")).unwrap();
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        reply
    }

    #[test]
    fn unsaved_work_has_one_snapshot_a_minute_until_it_is_saved() {
        let config = std::env::temp_dir().join(format!("soul2d-core-autosave-{}", std::process::id()));
        let mut host = Host::new(Session::new(), ToolProfile::All, Some(config.clone()));
        let snapshots = || autosave::list_recovery(&config).unwrap();
        let tick = |host: &mut Host, second: u64| host.tick_at(Now { mono_secs: second, unix_secs: 1_700_000_000 + second });
        tick(&mut host, 70);
        assert!(snapshots().is_empty(), "nothing to lose");
        call(&mut host, "parameter_create", json!({"dimensions": 1, "name": "A"}));
        tick(&mut host, 59);
        assert!(snapshots().is_empty());
        tick(&mut host, 80);
        let first = snapshots();
        assert_eq!(first.len(), 1);
        tick(&mut host, 200);
        assert_eq!(snapshots(), first, "the same state is not written again");
        call(&mut host, "parameter_create", json!({"dimensions": 1, "name": "B"}));
        tick(&mut host, 300);
        let second = snapshots();
        assert!(second.len() == 1 && second != first, "a newer one replaces it");
        std::fs::remove_file(&second[0]).unwrap();
        tick(&mut host, 400);
        assert_eq!(snapshots().len(), 1, "a snapshot that another process removed is written again");
        call(&mut host, "save", json!({"path": config.join("kept.inx")}));
        assert!(snapshots().is_empty(), "saved work needs none");
        call(&mut host, "parameter_create", json!({"dimensions": 1, "name": "C"}));
        tick(&mut host, 500);
        assert_eq!(snapshots().len(), 1);
        let revision = host.events.latest().unwrap().revision;
        call(&mut host, "host_shutdown", json!({"discardUnsaved": true, "expectedRevision": revision}));
        assert!(snapshots().is_empty(), "work that the client gave up needs none");
        std::fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn what_ended_before_a_call_is_not_the_work_of_its_client() {
        let mut host = Host::new(Session::new(), ToolProfile::All, None);
        // A job that the session does not know has ended.
        let running = HostState { jobs: vec![("video:1".into(), "running".into())], ..host.events.latest().unwrap() };
        host.events.observe(running);
        let since = host.events.seq();
        call(&mut host, "history_summary", json!({}));
        let found = host.events.wait(since, &["job".into()], Duration::ZERO).events;
        assert_eq!((&found[0]["state"], &found[0]["client"]), (&json!("cancelled"), &json!("")));
    }

    #[cfg(unix)]
    #[test]
    fn a_restored_snapshot_of_a_process_that_still_runs_stays_its_own() {
        let config = std::env::temp_dir().join(format!("soul2d-core-restore-{}", std::process::id()));
        let mut host = Host::new(Session::new(), ToolProfile::All, Some(config.clone()));
        host.session.set_config_dir(config.clone());
        std::fs::create_dir_all(autosave::recovery_dir(&config)).unwrap();
        for (pid, kept) in [(std::os::unix::process::parent_id(), true), (i32::MAX as u32, false)] {
            let id = format!("rust-recovery-1-{pid}.inx");
            let snapshot = autosave::recovery_dir(&config).join(&id);
            autosave::save_via_session(&mut Session::new(), &snapshot).unwrap();
            call(&mut host, "recovery_restore", json!({"id": id}));
            call(&mut host, "save", json!({"path": config.join(format!("{pid}.inx"))}));
            assert_eq!(snapshot.exists(), kept, "{id}");
        }
        std::fs::remove_dir_all(&config).unwrap();
    }
}
