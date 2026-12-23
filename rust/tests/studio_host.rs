//! `soul2d-core` and the Studio it starts, with a page of the test in place of a browser.
#![cfg(unix)]

mod common;

use serde_json::{json, Value};
use soul2d_core::studio_host::{DocumentInfo, StudioLink};
use soul2d_core::Session;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CORE: &str = env!("CARGO_BIN_EXE_soul2d-core");

/// A folder with a model, a config directory and a "browser" that writes the address it is given to `desk`.
fn folder() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = common::scratch(std::env::temp_dir()
        .join(format!("soul2d-studio-host-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))));
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    let face = image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 128, 32, 255]));
    face.save(dir.join("parts/face.png")).unwrap();
    let mut session = Session::new();
    for request in [json!({"op": "import.folder", "path": dir.join("parts")}),
        json!({"op": "save", "path": dir.join("hero.inx")})] {
        let reply = session.handle_request(&request);
        assert_eq!(reply["succeeded"], true, "{reply}");
    }
    let browser = dir.join("browser");
    let script = format!("#!/bin/sh\nprintf %s \"$1\" >'{0}/new' && mv '{0}/new' '{0}/desk'\n", dir.display());
    std::fs::write(&browser, script).unwrap();
    std::fs::set_permissions(&browser, PermissionsExt::from_mode(0o755)).unwrap();
    // The headless one gets a page that goes to the desk. It ends when descriptor 3 does.
    let headless = dir.join("headless");
    let script = format!("#!/bin/sh\nfor page; do :; done\nsed 's/.*replace(\"\\(.*\\)\").*/\\1/' \"${{page#file://}}\" \\\n\
        | tr -d '\\n' >'{0}/new' && mv '{0}/new' '{0}/desk'\nexec cat <&3\n", dir.display());
    std::fs::write(&headless, script).unwrap();
    std::fs::set_permissions(&headless, PermissionsExt::from_mode(0o755)).unwrap();
    dir
}

fn command(dir: &Path) -> Command {
    let mut command = Command::new(CORE);
    command.env("INOCHI_CONFIG_PATH", dir.join("config")).env("BROWSER", dir.join("browser"))
        .env("SOUL2D_STUDIO_BROWSER", dir.join("headless"))
        .env_remove("SOUL2D_STUDIO_ALLOW");
    command
}

fn until<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(found) = probe() {
            return found;
        }
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: &Value) -> bool {
    // A process that ended stays in the table until its parent asks, and a Studio may outlive its parent.
    let state = Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap().stdout;
    !state.is_empty() && state[0] != b'Z'
}

/// Ends a Studio that a failing test leaves behind.
struct End(Value);

impl Drop for End {
    fn drop(&mut self) {
        if alive(&self.0) {
            Command::new("kill").arg(self.0.to_string()).status().unwrap();
        }
    }
}

/// `soul2d-core --mcp`.
struct Core {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Core {
    fn start(command: &mut Command) -> Self {
        let mut child = command.arg("--mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        Self { stdin: child.stdin.take(), stdout: BufReader::new(child.stdout.take().unwrap()), child }
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments}});
        writeln!(self.stdin.as_mut().unwrap(), "{request}").unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"]["structuredContent"].take()
    }

    fn code(&mut self, tool: &str, arguments: Value) -> Value {
        self.call(tool, arguments)["error"]["code"].take()
    }

    fn end(mut self) {
        drop(self.stdin.take());
        self.child.wait().unwrap();
    }
}

/// The page: it reports a desk every 100 ms and completes each command.
struct Desk {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Desk {
    fn open(dir: &Path) -> Self {
        Self::of_kind(dir, "headless")
    }

    fn of_kind(dir: &Path, kind: &'static str) -> Self {
        let (stop, dir) = (Arc::new(AtomicBool::new(false)), dir.to_owned());
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let (address, token) = opened(&dir);
            let fixture: Value = serde_json::from_str(include_str!("../../tools/studio/fixtures/control.json")).unwrap();
            let mut body = fixture["control"]["request"].clone();
            body["after"] = json!(0);
            body["status"]["desk"]["kind"] = json!(kind);
            while !stopped.load(Ordering::Relaxed) {
                // The Studio may end between two reports.
                let Some(reply) = post(&address, "control", &token, &body) else { break };
                let commands = reply["commands"].as_array().unwrap_or_else(|| panic!("{reply}"));
                body["results"] = commands.iter().map(|command| json!({"seq": command["seq"], "state": "ended"})).collect();
                match commands.last() {
                    Some(last) => body["after"] = last["seq"].clone(),
                    None => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

/// The address and the desk token that the browser was given.
fn opened(dir: &Path) -> (String, String) {
    let url = until("the desk is opened", || std::fs::read_to_string(dir.join("desk")).ok());
    let (address, token) = url.strip_prefix("http://").unwrap().split_once("/#desk=").unwrap();
    (address.into(), token.split('&').next().unwrap().into())
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let ended = self.thread.take().unwrap().join();
        assert!(ended.is_ok() || std::thread::panicking());
    }
}

fn post(address: &str, route: &str, token: &str, body: &Value) -> Option<Value> {
    let body = body.to_string();
    let mut stream = TcpStream::connect(address).ok()?;
    write!(stream, "POST /{route} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\
        Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).ok()?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).ok()?;
    serde_json::from_str(reply.split_once("\r\n\r\n")?.1).ok()
}

#[test]
fn the_core_starts_a_studio_performs_on_it_and_ends_it() {
    let dir = folder();
    let start = json!({"models": [dir.join("hero.inx")], "headless": false, "recordings": dir.join("takes"),
        "exitWithClient": true});
    let mut core = Core::start(&mut command(&dir));
    assert_eq!(core.code("studio_status", json!({})), "studio_offline");
    let desk = Desk::open(&dir);
    let ready = core.call("studio_start", start.clone());
    assert_eq!((&ready["state"], &ready["grants"]), (&json!("ready"), &json!(["record"])), "{ready}");
    assert!(alive(&ready["pid"]));
    assert_eq!(ready.get("openDesk"), None, "the person has the desk");
    assert_eq!(core.code("studio_start", start.clone()), "already_active");

    let status = core.call("studio_status", json!({}));
    assert_eq!((&status["connected"], &status["agent"]["grants"]), (&json!(true), &json!(["record"])), "{status}");
    let look = core.call("studio_pose", json!({"actor": 1, "look": {"x": 0.5, "y": 0}, "id": "look"}));
    assert_eq!((&look["id"], &look["state"]), (&json!("look"), &json!("ended")), "{look}");
    assert_eq!(core.code("studio_devices", json!({"operation": "list"})), "grant_required");

    // Another host joins it by its port, and the port of nothing is not found.
    let mut other = Core::start(&mut command(&dir));
    let joined = other.call("studio_start", json!({"attach": ready["port"]}));
    assert_eq!((&joined["state"], &joined["pid"]), (&json!("ready"), &ready["pid"]), "{joined}");
    assert_eq!(other.call("studio_status", json!({}))["connected"], true);
    assert_eq!(core.code("studio_start", json!({"attach": 1})), "already_active");
    assert_eq!(other.code("studio_say", json!({"actor": 1, "id": "x".repeat(4 << 20)})), "too_large");
    assert_eq!(other.call("studio_status", json!({}))["connected"], true);

    assert_eq!(core.call("studio_quit", json!({}))["state"], "ended");
    assert_eq!(core.code("studio_status", json!({})), "studio_offline");
    until("the Studio ends", || (!alive(&ready["pid"])).then_some(()));
    // Its token file is gone, so the other host is free without a call that fails first.
    assert_eq!(other.code("studio_start", json!({"attach": ready["port"]})), "not_found");
    assert_eq!(other.code("studio_status", json!({})), "studio_offline");
    // A core would send the calls on, perhaps back to this one.
    std::fs::write(dir.join("config/mcp-1.token"), "127.0.0.1:1\nsecret\n").unwrap();
    std::fs::write(dir.join("config/mcp-1.json"), json!({"schema": 1, "kind": "core", "pid": 1, "address": "127.0.0.1:1",
        "url": "http://127.0.0.1:1/mcp", "auth": "token-file", "version": "1", "title": "", "startedAt": ""}).to_string()).unwrap();
    assert_eq!(other.code("studio_start", json!({"attach": 1})), "not_found");
    drop(desk);
    core.end();
    other.end();
}

#[test]
fn a_studio_outlives_its_host_unless_it_exits_with_the_client() {
    for exits in [false, true] {
        let dir = folder();
        let desk = Desk::open(&dir);
        // The host has a lock of its shell, as with flock.
        let mut shell = Command::new("sh");
        shell.args(["-c", "exec 7>\"$0\"; exec \"$@\""]).arg(dir.join("lock")).arg(CORE);
        for (name, value) in command(&dir).get_envs() {
            match value { Some(value) => shell.env(name, value), None => shell.env_remove(name) };
        }
        let mut core = Core::start(shell.env("SOUL2D_STUDIO_ALLOW", "none,guest").env("SOUL2D_MCP_BEARER", "secret"));
        let ready = core.call("studio_start", json!({"models": [dir.join("hero.inx")], "headless": false,
            "recordings": dir.join("takes"), "exitWithClient": exits}));
        assert_eq!((&ready["state"], &ready["grants"]), (&json!("ready"), &json!(["guest"])), "{ready}");
        let _end = End(ready["pid"].clone());
        assert_eq!(core.call("studio_status", json!({}))["agent"]["grants"], json!(["guest"]), "what the Studio was told");
        // Ctrl+C in the terminal of the host reaches its group only.
        let group = Command::new("ps").args(["-o", "pgid=", "-p", &ready["pid"].to_string()]).output().unwrap().stdout;
        assert_eq!(String::from_utf8(group).unwrap().trim(), ready["pid"].to_string());
        let descriptor = |pid: &str| std::fs::read_link(format!("/proc/{pid}/fd/7")).ok();
        if cfg!(target_os = "linux") {
            let lock = Some(dir.join("lock"));
            assert_eq!(descriptor(&core.child.id().to_string()), lock);
            assert_ne!(descriptor(&ready["pid"].to_string()), lock, "the Studio holds the lock of its host");
            let environment = std::fs::read(format!("/proc/{}/environ", ready["pid"])).unwrap();
            assert!(!String::from_utf8_lossy(&environment).contains("SOUL2D_MCP_BEARER"), "the Studio knows the bearer of its host");
        }
        core.end();
        if !exits {
            std::thread::sleep(Duration::from_secs(1));
            assert!(alive(&ready["pid"]), "the Studio ended with its host");
            let mut next = Core::start(&mut command(&dir));
            assert_eq!(next.call("studio_start", json!({"attach": ready["port"]}))["state"], "ready");
            // A killed Studio leaves its files. They bring nobody to it, and its host is free for another.
            Command::new("kill").args(["-9", &ready["pid"].to_string()]).status().unwrap();
            until("the Studio ends", || (!alive(&ready["pid"])).then_some(()));
            assert!(dir.join(format!("config/mcp-{}.json", ready["port"])).exists());
            assert_eq!(next.code("studio_start", json!({"attach": ready["port"]})), "not_found");
            assert_eq!(next.code("studio_status", json!({})), "studio_offline");
            next.end();
        }
        until("the Studio ends", || (!alive(&ready["pid"])).then_some(()));
        drop(desk);
    }
}

/// The next Studio waits for the former one, whoever ended it.
#[test]
fn a_studio_starts_right_after_another_was_told_to_quit() {
    let dir = folder();
    let mut core = Core::start(&mut command(&dir));
    let mut other = Core::start(&mut command(&dir));
    let start = |core: &mut Core| {
        let _ = std::fs::remove_file(dir.join("desk"));
        let desk = Desk::open(&dir);
        let ready = core.call("studio_start", json!({"models": [dir.join("hero.inx")], "headless": false,
            "recordings": dir.join("takes"), "exitWithClient": true}));
        assert_eq!(ready["state"], "ready", "{ready}");
        (desk, ready)
    };
    let (_first, former) = start(&mut core);
    assert_eq!(core.call("studio_quit", json!({}))["state"], "ended");
    let (_second, latter) = start(&mut core);
    assert_ne!(former["pid"], latter["pid"]);
    assert!(!alive(&former["pid"]), "two Studios want the camera");
    assert_eq!(other.call("studio_start", json!({"attach": latter["port"]}))["state"], "ready");
    assert_eq!(other.call("studio_quit", json!({}))["state"], "ended");
    let (_third, last) = start(&mut core);
    assert!(!alive(&latter["pid"]));
    core.end();
    until("the Studio ends", || (!alive(&last["pid"])).then_some(()));
    other.end();
}

/// Nobody would end a headless Studio that its host leaves behind. One with a person at its desk goes on.
#[test]
fn a_host_that_ends_takes_its_headless_studio_with_it() {
    for (ending, kind) in [("stdin", "headless"), ("SIGTERM", "headless"), ("stdin", "window"), ("paused", "headless")] {
        let dir = folder();
        let desk = Desk::of_kind(&dir, kind);
        let mut core = Core::start(&mut command(&dir));
        let ready = core.call("studio_start", json!({"models": [dir.join("hero.inx")], "recordings": dir.join("takes")}));
        assert_eq!(ready["state"], "ready", "{ready}");
        assert_eq!(ready["openDesk"], format!("njc open studio --port {}", ready["port"]));
        let _end = End(ready["pid"].clone());
        if ending == "paused" {
            let (address, token) = opened(&dir);
            assert_eq!(post(&address, "agent", &token, &json!({"paused": true})).unwrap()["paused"], true);
        }
        if ending != "SIGTERM" {
            drop(core.stdin.take());
        } else {
            Command::new("kill").arg(core.child.id().to_string()).status().unwrap();
        }
        assert_eq!(core.child.wait().unwrap().code(), Some(0), "{ending}");
        assert_eq!(alive(&ready["pid"]), kind == "window", "{ending} {kind}");
        assert_eq!(dir.join(format!("config/mcp-{}.json", ready["port"])).exists(), kind == "window", "it ended in order");
        drop(desk);
    }
}

#[test]
fn a_studio_that_cannot_start_says_why_at_once() {
    let dir = folder();
    std::fs::write(dir.join("broken.inx"), "no model").unwrap();
    let mut core = Core::start(&mut command(&dir));
    let begun = Instant::now();
    let error = core.call("studio_start", json!({"models": [dir.join("broken.inx")], "headless": false,
        "recordings": dir.join("takes"), "exitWithClient": true}))["error"].take();
    assert_eq!(error["code"], "operation_failed", "{error}");
    assert!(error["details"]["log"].as_str().unwrap().contains("Error"), "{error}");
    assert!(begun.elapsed() < Duration::from_secs(15), "it waited for a Studio that had ended");
    assert_eq!(core.code("studio_status", json!({})), "studio_offline");
    core.end();
}

/// What the editor does: one button opens the desk, and ends whatever Studio the editor has.
#[test]
fn the_button_ends_the_studio_it_opened_and_one_an_agent_started() {
    let dir = folder();
    // The Studio is started from the folder of this program.
    let core = std::env::current_exe().unwrap().with_file_name("soul2d-core");
    let _ = std::fs::remove_file(&core);
    std::os::unix::fs::symlink(CORE, common::scratch(core)).unwrap();
    std::env::set_var("INOCHI_CONFIG_PATH", dir.join("config"));
    std::env::set_var("BROWSER", dir.join("browser"));
    let link = StudioLink::default();
    let ended = || until("the Studio ends", || (!link.running()).then_some(()));
    let model = dir.join("hero.inx").canonicalize().unwrap();
    {
        let _desk = Desk::open(&dir);
        link.open_desk(&model).unwrap();
        assert!(link.running());
        assert_eq!(link.open_desk(&model).unwrap_err().code, "already_active");
        until("the desk connects", || {
            link.call("", "studio_status", &json!({})).ok().filter(|status| status["connected"] == true)
        });
        link.stop().unwrap();
        ended();
    }
    let start = || {
        let document = DocumentInfo { path: model.clone(), modified: false };
        link.start(&json!({"headless": false, "recordings": dir.join("takes")}), Some(document))
    };
    for paused in [false, true] {
        std::fs::remove_file(dir.join("desk")).unwrap();
        let _desk = Desk::open(&dir);
        let ready = start().unwrap();
        let _end = End(ready["pid"].clone());
        assert_eq!(ready["state"], "ready");
        // The person who paused the agent can still press the button.
        let (address, token) = opened(&dir);
        assert_eq!(post(&address, "agent", &token, &json!({"paused": paused})).unwrap()["paused"], paused);
        link.stop().unwrap();
        ended();
        until("its process ends", || (!alive(&ready["pid"])).then_some(()));
    }
    assert_eq!(link.stop(), Ok(()));

    // While one client waits for the desk, another ends that Studio, and a person opens the next one.
    std::fs::remove_file(dir.join("desk")).unwrap();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(start);
        opened(&dir);
        until("the Studio is ended", || link.call("", "studio_quit", &json!({})).ok());
        link.open_desk(&model).unwrap();
        let outcome = waiting.join().unwrap();
        link.stop().unwrap();
        assert_eq!(outcome.unwrap_err().code, "operation_failed", "it took the next Studio for its own");
    });
    ended();
}

/// An MCP client may give the Studio a socket as stdin. Its first request must not wait for the next one.
#[test]
fn a_studio_in_the_foreground_answers_a_client_on_a_socket() {
    let dir = folder();
    let (mut client, stdin) = UnixStream::pair().unwrap();
    let mut studio = command(&dir)
        .args(["--studio", "--mcp", "--exit-with-client", "--no-browser", "--desk-file"]).arg(dir.join("handoff"))
        .arg("--recordings").arg(dir.join("takes")).arg(dir.join("hero.inx"))
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(stdin))).stdout(Stdio::piped()).spawn().unwrap();
    // It has read its files and listens, so what follows measures the way of one request.
    until("the desk file", || std::fs::read_to_string(dir.join("handoff")).ok().filter(|text| text.ends_with('\n')));
    writeln!(client, r#"{{"jsonrpc":"2.0","id":7,"method":"initialize","params":{{}}}}"#).unwrap();
    let (sender, reply) = std::sync::mpsc::channel();
    let mut stdout = BufReader::new(studio.stdout.take().unwrap());
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = stdout.read_line(&mut line);
        let _ = sender.send(line);
    });
    let reply = reply.recv_timeout(Duration::from_secs(2));
    drop(client);
    assert_eq!(studio.wait().unwrap().code(), Some(0));
    let reply: Value = serde_json::from_str(&reply.expect("no answer while stdin stays open")).unwrap();
    assert_eq!((&reply["id"], &reply["result"]["serverInfo"]["name"]), (&json!(7), &json!("soul2d-studio")));
}
