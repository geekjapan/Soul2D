//! `soul2d-core --mcp` over its pipes: order, waits, broken lines, snapshots of unsaved work and the options.

use serde_json::{json, Value};
use soul2d_core::Session;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(30);

fn directory() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let directory = std::env::temp_dir()
        .join(format!("soul2d-core-host-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

struct Host {
    child: Child,
    input: Option<ChildStdin>,
    replies: Receiver<Value>,
    config: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.config);
    }
}

impl Host {
    fn start(args: &[&str]) -> Self {
        let config = directory();
        let mut child = Command::new(env!("CARGO_BIN_EXE_soul2d-core")).arg("--mcp").args(args)
            .env("INOCHI_CONFIG_PATH", &config).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, replies) = channel();
        thread::spawn(move || {
            for line in output.lines() {
                let _ = sender.send(serde_json::from_str(&line.unwrap()).unwrap());
            }
        });
        Self { input: child.stdin.take(), child, replies, config }
    }

    fn line(&mut self, bytes: &[u8]) {
        let input = self.input.as_mut().unwrap();
        input.write_all(bytes).unwrap();
        input.write_all(b"\n").unwrap();
    }

    fn send(&mut self, message: Value) {
        self.line(message.to_string().as_bytes());
    }

    fn call(&mut self, id: u64, tool: &str, arguments: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": tool, "arguments": arguments}}));
    }

    fn next(&self) -> Value {
        self.replies.recv_timeout(PATIENCE).expect("a reply")
    }

    /// The structured result of a call that has to work.
    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        self.call(1000, tool, arguments);
        let mut reply = self.next();
        assert_eq!((&reply["id"], &reply["result"]["isError"]), (&json!(1000), &json!(false)), "{tool}: {reply}");
        reply["result"]["structuredContent"].take()
    }

    /// Ends the input and returns the exit code with what was still answered.
    fn finish(&mut self) -> (Option<i32>, Vec<Value>) {
        self.input = None;
        let status = self.child.wait().unwrap();
        (status.code(), self.replies.iter().collect())
    }
}

#[test]
fn piped_lines_are_answered_in_order_and_a_broken_one_ends_nothing() {
    let mut host = Host::start(&[]);
    host.call(1, "parameter_create", json!({"dimensions": 1, "name": "P"}));
    host.line(b"{broken");
    host.line(b"\xff\xfe");
    host.line(b"  ");
    host.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    host.call(2, "tool_call", json!({"name": "history_summary"}));
    host.call(3, "tool_call", json!({"name": "tool_call"}));
    host.send(json!({"jsonrpc": "2.0", "id": 4, "method": "ping"}));
    let (code, replies) = host.finish();
    assert_eq!(code, Some(0));
    let ids: Vec<_> = replies.iter().map(|reply| reply["id"].clone()).collect();
    assert_eq!(ids, [json!(1), Value::Null, Value::Null, json!(2), json!(3), json!(4)]);
    assert!(replies[1..3].iter().all(|reply| reply["error"]["code"] == -32700));
    assert_eq!(replies[3]["result"]["structuredContent"]["revision"], 1);
    assert_eq!(replies[4]["result"]["structuredContent"]["error"]["code"], "invalid_argument");
}

#[test]
fn a_wait_lets_other_calls_through_and_ends_with_the_change_a_cancel_or_the_input() {
    let mut host = Host::start(&[]);
    host.send(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18",
        "capabilities": {}, "clientInfo": {"name": "stdio-agent", "version": "1"}}}));
    host.next();
    let seq = host.ok("wait_for_change", json!({"timeoutMs": 0}))["seq"].clone();
    host.call(1, "wait_for_change", json!({"sinceSeq": seq, "timeoutMs": 30000, "types": ["document"]}));
    host.call(2, "wait_for_change", json!({"timeoutMs": 30000, "types": ["dialog"]}));
    host.send(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
    assert_eq!(host.next()["id"], 3, "the session answers during the waits");
    host.call(4, "parameter_create", json!({"dimensions": 1, "name": "P"}));
    let mut replies = [host.next(), host.next()];
    replies.sort_by_key(|reply| reply["id"].as_u64());
    let event = &replies[0]["result"]["structuredContent"]["events"][0];
    assert_eq!((&replies[0]["id"], &event["revision"], &event["client"]), (&json!(1), &json!(1), &json!("stdio-agent")));
    assert_eq!(replies[1]["id"], 4);

    host.send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 2}}));
    let cancelled = host.next();
    assert_eq!((&cancelled["id"], &cancelled["result"]["structuredContent"]["error"]["code"]), (&json!(2), &json!("cancelled")));

    host.call(5, "wait_for_change", json!({"timeoutMs": 30000}));
    host.call(6, "studio_status", json!({}));
    let started = Instant::now();
    let (code, mut last) = host.finish();
    assert!(started.elapsed() < Duration::from_secs(10), "the end of the input ends a wait");
    last.sort_by_key(|reply| reply["id"].as_u64());
    assert_eq!((code, &last[0]["id"], &last[1]["id"]), (Some(0), &json!(5), &json!(6)));
    assert_eq!(last[1]["result"]["structuredContent"]["error"]["code"], "studio_offline");
}

#[test]
fn a_queued_call_that_was_cancelled_does_not_run() {
    let mut host = Host::start(&[]);
    // The first call keeps the session busy until the cancellation has been read.
    host.call(1, "render", json!({"width": 4096, "height": 4096, "bounds": [0, 0, 1, 1]}));
    host.call(2, "parameter_create", json!({"dimensions": 1, "name": "P"}));
    host.send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 2}}));
    assert_eq!(host.next()["result"]["isError"], false);
    assert_eq!(host.next()["result"]["structuredContent"]["error"]["code"], "cancelled");
    assert_eq!(host.ok("history_summary", json!({}))["revision"], 0);
}

#[test]
fn a_snapshot_of_unsaved_work_is_listed_restored_and_removed_once_saved() {
    let mut host = Host::start(&[]);
    let recovery = host.config.join("RustRecovery");
    std::fs::create_dir_all(&recovery).unwrap();
    let snapshot = recovery.join("rust-recovery-170000000-1.inx");
    let mut lost = Session::new();
    lost.handle_request(&json!({"op": "parameter.create", "dimensions": 1, "name": "Lost"}));
    assert_eq!(lost.handle_request(&json!({"op": "save", "path": snapshot}))["succeeded"], true);
    std::fs::write(recovery.join("notes.inx"), "not a snapshot").unwrap();

    let listed = host.ok("recovery_list", json!({}));
    let entry = &listed["snapshots"][0];
    assert_eq!((listed["snapshots"].as_array().unwrap().len(), &entry["id"], &entry["format"]),
        (1, &json!("rust-recovery-170000000-1.inx"), &json!("inx")));
    assert!(entry["bytes"].as_u64() > Some(0) && entry["savedAt"].as_u64() > Some(1_700_000_000));

    host.call(1, "recovery_restore", json!({"id": "../notes.inx"}));
    let refused = host.next();
    assert_eq!(refused["result"]["isError"], true);
    host.ok("parameter_create", json!({"dimensions": 1, "name": "P"}));
    host.call(2, "recovery_restore", json!({"id": entry["id"]}));
    let refused = host.next();
    assert!(refused["result"]["content"][0]["text"].as_str().unwrap().contains("unsaved changes"), "{refused}");
    host.ok("recovery_restore", json!({"id": entry["id"], "discardUnsaved": true, "expectedRevision": 1}));
    assert!(snapshot.exists(), "it is still the only copy");
    host.call(3, "parameters", json!({}));
    assert!(host.next()["result"].to_string().contains("Lost"));
    host.call(4, "save", json!({}));
    assert_eq!(host.next()["result"]["isError"], true, "it has no path yet");
    let saved = host.config.join("found.inx");
    host.ok("save", json!({"path": saved}));
    assert!(!snapshot.exists() && saved.exists());
    for (tool, arguments) in [("host_shutdown", json!({"expectedRevision": 99})),
        ("recovery_restore", json!({"id": "any", "expectedRevision": 99}))] {
        host.call(5, tool, arguments);
        let refused = host.next();
        assert_eq!(refused["result"]["content"][0]["text"], "model edit revision conflict", "{tool}: {refused}");
    }
    host.ok("host_shutdown", json!({}));
    assert_eq!(host.child.wait().unwrap().code(), Some(0), "with the input still open");
}

/// The names of the parameters in the only snapshot of `config`; empty without one.
fn rescued(config: &std::path::Path) -> Vec<String> {
    let Ok(folder) = std::fs::read_dir(config.join("RustRecovery")) else { return Vec::new() };
    let snapshots: Vec<_> = folder.map(|entry| entry.unwrap().path()).collect();
    let [snapshot] = snapshots.as_slice() else { assert!(snapshots.is_empty(), "{snapshots:?}"); return Vec::new() };
    let mut session = Session::new();
    assert_eq!(session.handle_request(&json!({"op": "open", "path": snapshot}))["succeeded"], true);
    session.snapshot()["model"]["param"].as_array().unwrap().iter()
        .map(|parameter| parameter["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_host_that_loses_its_client_keeps_the_unsaved_work() {
    let parameter = |name: &str| json!({"dimensions": 1, "name": name});
    let mut host = Host::start(&[]);
    host.ok("parameter_create", parameter("Lost"));
    assert!(rescued(&host.config).is_empty());
    assert_eq!(host.finish().0, Some(0));
    assert_eq!(rescued(&host.config), ["Lost"]);

    // Nothing to keep: no change, a saved one, one that the client gave up, and a host that was told to keep nothing.
    let mut host = Host::start(&[]);
    host.ok("history_summary", json!({}));
    host.finish();
    assert!(rescued(&host.config).is_empty());
    let mut host = Host::start(&[]);
    host.ok("parameter_create", parameter("Saved"));
    let saved = host.config.join("saved.inx");
    host.ok("save", json!({"path": saved}));
    host.finish();
    assert!(rescued(&host.config).is_empty());
    let mut host = Host::start(&[]);
    host.ok("parameter_create", parameter("Given up"));
    host.ok("host_shutdown", json!({"discardUnsaved": true, "expectedRevision": 1}));
    host.child.wait().unwrap();
    assert!(rescued(&host.config).is_empty());
    let mut host = Host::start(&["--no-autosave"]);
    host.ok("parameter_create", parameter("Unwanted"));
    host.finish();
    assert!(rescued(&host.config).is_empty());
}

#[test]
fn json_lines_end_without_a_snapshot_when_the_input_ends_or_a_signal_comes() {
    for signal in [false, true] {
        if signal && cfg!(not(unix)) {
            continue;
        }
        let config = directory();
        let mut child = Command::new(env!("CARGO_BIN_EXE_soul2d-core")).env("INOCHI_CONFIG_PATH", &config)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{}", json!({"op": "parameter.create", "dimensions": 1, "name": "Line"})).unwrap();
        let mut reply = String::new();
        BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut reply).unwrap();
        assert!(reply.contains(r#""succeeded":true"#), "{reply}");
        if signal {
            assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());
        } else {
            drop(input);
        }
        assert_eq!(child.wait().unwrap().code(), Some(0));
        assert!(rescued(&config).is_empty(), "{signal}");
        std::fs::remove_dir_all(config).unwrap();
    }
}

/// A pipe that nobody reads, as after `| head`.
fn closed() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

#[test]
fn a_closed_pipe_ends_a_command_quietly_and_a_host_not_at_all() {
    let config = directory();
    let command = |program: &str| {
        let mut command = Command::new(program);
        command.env("INOCHI_CONFIG_PATH", &config).env("SOUL2D_CRASHDUMP_DIR", config.join("crash"))
            .env_remove("SOUL2D_MCP_BEARER").stdin(Stdio::null());
        command
    };
    let core = env!("CARGO_BIN_EXE_soul2d-core");
    let model = config.join("model.inx");
    assert_eq!(Session::new().handle_request(&json!({"op": "save", "path": model}))["succeeded"], true);
    let mut commands = vec![(core, vec!["--help"]), (core, vec!["validate", model.to_str().unwrap()])];
    if let Some(editor) = option_env!("CARGO_BIN_EXE_soul2d-editor") {
        commands.extend([(editor, vec!["--help"]), (editor, vec!["--settings", "list"])]);
    }
    for (program, args) in commands {
        let ended = command(program).args(&args).stdout(closed()).stderr(Stdio::piped()).spawn().unwrap().wait_with_output().unwrap();
        let said = String::from_utf8(ended.stderr).unwrap();
        assert!(ended.status.code() == Some(0) && !said.contains("panicked") && !said.contains("crash"), "{args:?}: {said}");
    }
    let mut host = command(core).args(["--mcp-port", "0"]).stderr(closed()).spawn().unwrap();
    let deadline = Instant::now() + PATIENCE;
    let announced = loop {
        let live = Command::new(env!("CARGO_BIN_EXE_njc")).args(["hosts", "--json"]).env("INOCHI_CONFIG_PATH", &config).output().unwrap();
        let live: Value = serde_json::from_slice(&live.stdout).unwrap();
        if live[0].is_object() || host.try_wait().unwrap().is_some() || Instant::now() > deadline {
            break live;
        }
        thread::sleep(Duration::from_millis(50));
    };
    let _ = host.kill();
    host.wait().unwrap();
    assert_eq!(announced[0]["pid"], host.id(), "it ended with its messages");
    assert!(!config.join("crash").exists(), "a crash report");
    std::fs::remove_dir_all(config).unwrap();
}

fn run(args: &[&str]) -> Output {
    let config = directory();
    let output = Command::new(env!("CARGO_BIN_EXE_soul2d-core")).args(args).env("INOCHI_CONFIG_PATH", &config)
        .env_remove("SOUL2D_MCP_BEARER").stdin(Stdio::null()).output().unwrap();
    std::fs::remove_dir_all(config).unwrap();
    output
}

#[test]
fn the_options_say_what_they_do_and_refuse_what_does_not_fit() {
    let version = run(&["--version"]);
    assert_eq!((version.status.code(), String::from_utf8(version.stdout).unwrap()),
        (Some(0), format!("soul2d-core {}\n", env!("CARGO_PKG_VERSION"))));
    let help = String::from_utf8(run(&["--help"]).stdout).unwrap();
    for word in ["--tools core|all", "--no-autosave", "--studio", "convert", "render", "export", "validate"] {
        assert!(help.contains(word), "{word}");
    }
    for args in [&["--mcp", "--mcp-port", "0"][..], &["--mcp", "--no-auth"], &["--mcp", "--tools", "some"], &["--mcp", "--tools"]] {
        assert_eq!(run(args).status.code(), Some(2), "{args:?}");
    }
    // The provider may stand anywhere, as when njc puts the port first.
    for args in [&["--illustration-provider", "local-v1", "--version"][..], &["--version", "--illustration-provider", "local-v1"],
        &["--no-autosave", "--illustration-provider", "local-v1", "--version"]] {
        assert_eq!(run(args).status.code(), Some(0), "{args:?}");
    }
    for args in [&["--mcp", "--illustration-provider"][..], &["--mcp", "--illustration-provider", "other"]] {
        let refused = run(args);
        assert_eq!(refused.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8(refused.stderr).unwrap().contains("expected provider local-v1"));
    }
    let mut host = Host::start(&["--mcp", "--illustration-provider", "local-v1"]);
    host.send(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    assert_eq!(host.next()["result"], json!({}));
    let mut host = Host::start(&["--tools", "core", "--no-autosave"]);
    host.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let listed = host.next();
    let names: Vec<_> = listed["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].clone()).collect();
    assert!(names.contains(&json!("node_rename")) && !names.contains(&json!("history_clear")));
}
