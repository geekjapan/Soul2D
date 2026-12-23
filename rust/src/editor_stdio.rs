use eframe::egui;
use serde_json::Value;
use soul2d_core::api_error::ApiError;
use soul2d_core::caller::{Caller, CancelToken, PROTOCOLS};
use soul2d_core::events::EventHub;
use soul2d_core::http_front::{answer_aside, is_aside, refusal, Calls, OpenCall};
use soul2d_core::mcp_discovery::canonical_call;
use soul2d_core::mcp_http::{parse_error, PendingReply, RpcReply};
use soul2d_core::studio_host::StudioLink;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;

pub enum HostMessage {
    Rpc {
        request: Value,
        caller: Caller,
        reply: SyncSender<RpcReply>,
    },
    StdinClosed,
    Failed,
}

/// What the stdin thread answers without the UI thread: `studio_*` and `wait_for_change`.
#[derive(Clone, Default)]
pub struct Aside {
    pub events: Arc<EventHub>,
    pub studio: Arc<StudioLink>,
}

impl Aside {
    /// Answers a deferred HTTP call from a thread of its own.
    pub fn answer(&self, pending: PendingReply) {
        let aside = self.clone();
        thread::spawn(move || {
            let answer = |message: &Value| {
                let mut message = message.clone();
                let answer = match canonical_call(&mut message) {
                    Ok(()) => answer_aside(&message, "editor agent", &aside.events, Some(&aside.studio), &|| false),
                    Err(error) => Some(refusal(&message, &error)),
                };
                RpcReply::plain(answer)
            };
            if let Err(error) = pending.finish(&mut |message| answer(message)) {
                let _ = writeln!(std::io::stderr(), "acp-mcp: response failed: {error}");
            }
        });
    }
}

pub fn spawn_stdin(ctx: &egui::Context, aside: Aside) -> Receiver<HostMessage> {
    let (tx, rx) = sync_channel::<HostMessage>(64);
    let ctx = ctx.clone();
    thread::spawn(move || serve_lines(io::stdin().lock(), io::BufWriter::new(io::stdout()), &tx, &ctx, &aside));
    rx
}

/// Calls of stdin that may wait beside the UI thread at the same time.
const MAX_ASIDE: usize = 64;

/// What comes next in the order of the lines.
enum Turn {
    Reply(OpenCall, CancelToken, Receiver<RpcReply>),
    /// `studio_start` takes the document that the calls before it leave open.
    Start(OpenCall, Caller, Value),
}

/// One JSON-RPC message per line. The UI thread answers in the order of the lines. Reading goes on meanwhile, so
/// that a cancellation reaches the call it names and a call that waits holds up no other. When the input ends, a
/// `wait_for_change` is cancelled and everything else is answered.
pub(crate) fn serve_lines(
    input: impl BufRead,
    stdout: impl Write + Send,
    tx: &SyncSender<HostMessage>,
    ctx: &egui::Context,
    aside: &Aside,
) {
    let stdout = Mutex::new(stdout);
    let failed = AtomicBool::new(false);
    let write = |reply: RpcReply| {
        let mut stdout = stdout.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if reply.write_line(&mut *stdout).is_err() && !failed.swap(true, Ordering::SeqCst) {
            let _ = tx.send(HostMessage::Failed);
        }
        ctx.request_repaint();
    };
    let refuse = |request: &Value, error: ApiError| if !request["id"].is_null() {
        write(RpcReply::plain(Some(refusal(request, &error))));
    };
    let calls = Arc::new(Calls::default());
    let ended = AtomicBool::new(false);
    let waiting = AtomicUsize::new(0);
    let (queue, turns) = channel::<Turn>();
    thread::scope(|scope| {
        let (write, refuse, calls, failed, ended, waiting) = (&write, &refuse, &calls, &failed, &ended, &waiting);
        let answer_beside = move |open: OpenCall, caller: Caller, request: Value| {
            if waiting.fetch_add(1, Ordering::SeqCst) >= MAX_ASIDE {
                waiting.fetch_sub(1, Ordering::SeqCst);
                return refuse(&request, ApiError::new("busy", "Too many calls are waiting"));
            }
            scope.spawn(move || {
                let _open = open;
                let dropped = || caller.cancel.is_cancelled() || failed.load(Ordering::SeqCst);
                let gone = || dropped() || ended.load(Ordering::SeqCst);
                let answer = answer_aside(&request, &caller.client, &aside.events, Some(&aside.studio), &gone);
                waiting.fetch_sub(1, Ordering::SeqCst);
                if !request["id"].is_null() && !dropped() {
                    write(RpcReply::plain(answer));
                }
            });
        };
        let answering = scope.spawn(move || {
            for turn in turns {
                match turn {
                    Turn::Start(open, caller, request) => answer_beside(open, caller, request),
                    Turn::Reply(_open, cancel, reply) => match reply.recv() {
                        Ok(reply) => write(reply),
                        // The editor drops a call that was cancelled before its turn, and every call once it exits.
                        Err(_) if cancel.is_cancelled() => {}
                        Err(_) => return,
                    },
                }
            }
        });
        let mut client = Caller::mcp(None, "");
        for line in input.lines() {
            let Ok(line) = line else {
                if !failed.swap(true, Ordering::SeqCst) {
                    let _ = tx.send(HostMessage::Failed);
                }
                break;
            };
            if failed.load(Ordering::SeqCst) {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            let mut request = match serde_json::from_str::<Value>(&line) {
                Ok(request) => request,
                Err(error) => {
                    write(RpcReply::plain(Some(parse_error(&format!("parse error: {error}")))));
                    continue;
                }
            };
            if request["method"] == "notifications/cancelled" {
                calls.cancel(&request);
                continue;
            }
            if request["method"] == "initialize" {
                let params = &request["params"];
                let protocol = params["protocolVersion"].as_str().filter(|version| PROTOCOLS.contains(version));
                client = Caller::mcp(protocol, params["clientInfo"]["name"].as_str().unwrap_or_default());
            }
            if let Err(error) = canonical_call(&mut request) {
                refuse(&request, error);
                continue;
            }
            let caller = Caller { cancel: CancelToken::default(), ..client.clone() };
            let open = calls.open(&request["id"], &caller.cancel);
            if is_aside(&request) {
                if request["params"]["name"] != "studio_start" {
                    answer_beside(open, caller, request);
                } else if queue.send(Turn::Start(open, caller, request)).is_err() {
                    break;
                }
                continue;
            }
            let cancel = caller.cancel.clone();
            let (reply, receiver) = sync_channel(1);
            if queue.send(Turn::Reply(open, cancel, receiver)).is_err()
                || tx.send(HostMessage::Rpc { request, caller, reply }).is_err() {
                break;
            }
            ctx.request_repaint();
        }
        drop(queue);
        let _ = answering.join();
        ended.store(true, Ordering::SeqCst);
    });
    if !failed.load(Ordering::SeqCst) {
        let _ = tx.send(HostMessage::StdinClosed);
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn remote_quit_stdio_read_failure_is_not_clean_eof() {
        struct Broken;
        impl std::io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { Err(io::ErrorKind::Other.into()) }
        }
        let (host, receive) = sync_channel(1);
        serve_lines(io::BufReader::new(Broken), Vec::new(), &host, &egui::Context::default(), &Aside::default());
        assert!(matches!(receive.recv().unwrap(), HostMessage::Failed));
    }

    struct Output {
        bytes: Arc<Mutex<Vec<u8>>>,
        fail_flush: bool,
    }
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush {
                Err(io::ErrorKind::BrokenPipe.into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn remote_quit_stdio_worker_distinguishes_flushed_reply_eof_and_output_failure() {
        for fail_flush in [false, true] {
            let request = json!({"jsonrpc":"2.0","id":"stdio-quit","method":"tools/call"});
            let response = json!({"jsonrpc":"2.0","id":"stdio-quit","result":{"isError":false}});
            let input = io::Cursor::new(format!("{request}\n"));
            let bytes = Arc::new(Mutex::new(Vec::new()));
            let output = Output {
                bytes: bytes.clone(),
                fail_flush,
            };
            let (host, receive) = sync_channel(1);
            let worker = std::thread::spawn(move || {
                serve_lines(input, output, &host, &egui::Context::default(), &Aside::default())
            });
            let HostMessage::Rpc {
                request: actual,
                reply,
                ..
            } = receive.recv_timeout(Duration::from_secs(5)).unwrap()
            else {
                panic!("RPC expected")
            };
            assert_eq!(actual, request);
            let (sent, delivery) = sync_channel(1);
            reply
                .send(RpcReply::tracked(&actual, Some(response.clone()), sent))
                .ok()
                .unwrap();
            assert_eq!(
                delivery
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .is_ok(),
                !fail_flush
            );
            let terminal = receive.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(matches!(terminal, HostMessage::Failed), fail_flush);
            assert_eq!(matches!(terminal, HostMessage::StdinClosed), !fail_flush);
            worker.join().unwrap();
            assert_eq!(*bytes.lock().unwrap(), format!("{response}\n").as_bytes());
        }
    }

    #[test]
    fn a_cancellation_reaches_its_call_and_a_wait_holds_up_no_other() {
        let lines = [json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"wait_for_change","arguments":{"timeoutMs":60000}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"undo","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"undo","arguments":{}}}),
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}),
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}})];
        let input = io::Cursor::new(lines.map(|line| format!("{line}\n")).concat());
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let output = Output { bytes: bytes.clone(), fail_flush: false };
        let (host, receive) = sync_channel(8);
        let worker = std::thread::spawn(move || serve_lines(input, output, &host, &egui::Context::default(), &Aside::default()));
        for id in [2, 3] {
            let HostMessage::Rpc { request, caller, reply } = receive.recv_timeout(Duration::from_secs(5)).unwrap() else {
                panic!("RPC expected")
            };
            assert_eq!(request["id"], id, "the wait did not reach the window");
            if id == 2 {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while !caller.cancel.is_cancelled() {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::yield_now();
                }
            } else {
                reply.send(RpcReply::plain(Some(json!({"id": id})))).ok().unwrap();
            }
        }
        assert!(matches!(receive.recv_timeout(Duration::from_secs(5)).unwrap(), HostMessage::StdinClosed));
        worker.join().unwrap();
        assert_eq!(*bytes.lock().unwrap(), b"{\"id\":3}\n", "cancelled calls get no answer");
    }

    #[test]
    fn a_studio_starts_after_the_calls_before_it_and_the_end_of_the_input_ends_a_wait() {
        let lines = [json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"undo","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"studio_start","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"wait_for_change","arguments":{"timeoutMs":30000}}})];
        let input = io::Cursor::new(lines.map(|line| format!("{line}\n")).concat());
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let output = Output { bytes: bytes.clone(), fail_flush: false };
        let (host, receive) = sync_channel(8);
        let started = std::time::Instant::now();
        let ctx = egui::Context::default();
        let (wake, woken) = channel();
        ctx.set_request_repaint_callback(move |_| { let _ = wake.send(()); });
        let worker = std::thread::spawn(move || serve_lines(input, output, &host, &ctx, &Aside::default()));
        let HostMessage::Rpc { reply, .. } = receive.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("RPC expected") };
        woken.recv_timeout(Duration::from_secs(5)).expect("the window sleeps while a call waits for it");
        std::thread::sleep(Duration::from_millis(300));
        assert!(bytes.lock().unwrap().is_empty(), "the start did not wait for the call before it");
        reply.send(RpcReply::plain(Some(json!({"id": 1})))).ok().unwrap();
        worker.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10), "the wait outlived the input");
        let written = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
        let mut answers: Vec<Value> = written.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(answers.remove(0)["id"], 1);
        answers.sort_by_key(|answer| answer["id"].as_u64());
        let codes: Vec<_> = answers.iter().map(|answer| &answer["result"]["structuredContent"]["error"]["code"]).collect();
        assert_eq!(codes, ["no_document", "cancelled"]);
    }
}
