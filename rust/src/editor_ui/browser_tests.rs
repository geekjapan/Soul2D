use crate::editor_test_support::Harness;
use egui::accesskit::Role;

const EDIT: &str = "editor_command_browser_edit";
const READ: &str = "editor_command_browser_read";

fn message(app: &EditorApp, name: &str, mut args: Value) -> Value {
    args["expectedViewIdentity"] = json!(app.windows.browser_identity().unwrap());
    args["expectedRevision"] = app.controller.snapshot()["revision"].clone();
    json!({"jsonrpc":"2.0","id":"browser","method":"tools/call","params":{"name":name,"arguments":args}})
}

fn apply(app: &mut EditorApp, msg: &Value, expected: &str) {
    let before = app.controller.snapshot().clone();
    let identity = app.windows.browser_identity();
    let reply = request_panel_discard(app, msg);
    finish_panel_discards(app);
    assert_eq!(app.controller.snapshot(), &before);
    assert_eq!(app.windows.browser_identity(), identity);
    let mut bytes = Vec::new();
    reply.write_line(&mut bytes).unwrap();
    let r: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(r["result"]["structuredContent"]["commandBrowserOperation"]["state"], "admitted", "{msg}: {r}");
    assert_eq!(app.panel_discards[6].state()["state"], "waiting_for_reply");
    finish_panel_discards(app);
    assert_eq!(app.panel_discards[6].state()["state"], expected, "{msg}");
}

fn edit(app: &mut EditorApp, args: Value) {
    let msg = message(app, EDIT, args);
    apply(app, &msg, "applied");
}

fn read(app: &mut EditorApp, section: &str, size: usize) -> Value {
    let mut bytes = Vec::new();
    let view = app.windows.browser_identity();
    loop {
        let msg = message(app, READ, json!({"section":section,"maxBytes":size,"offset":bytes.len()}));
        let reply = call(app, READ, msg["params"]["arguments"].clone());
        assert_eq!(reply["commandBrowserOperation"]["state"], "snapshot_ready");
        let part = &reply["commandBrowserContent"];
        assert_eq!(part["asOf"]["viewIdentity"], json!(view));
        assert_eq!(part["section"], section);
        assert_eq!(part["offset"], bytes.len());
        let data = base64::engine::general_purpose::STANDARD.decode(part["base64"].as_str().unwrap()).unwrap();
        assert!(data.len() <= size && (!data.is_empty() || part["done"] == true));
        bytes.extend(data);
        assert_eq!(part["nextOffset"], bytes.len());
        if part["done"] == true {
            break;
        }
    }
    serde_json::from_slice(&bytes).unwrap()
}

pub(super) fn open_select(app: &mut EditorApp, id: &str) {
    app.tools.store.set("firstrun_complete", true).unwrap();
    app.tools.store.set("hasDoneQuickSetup", true).unwrap();
    call(app, "editor_command_browser_set", json!({"open":true}));
    assert_eq!(state(app)["commandBrowserView"]["identity"], json!(app.windows.browser_identity()));
    edit(app, json!({"action":"refresh"}));
    assert_eq!(state(app)["commandBrowserView"]["catalogue"], "ready");
    edit(app, json!({"action":"select","id":id}));
    assert_eq!(read(app, "selection", 16384)["selected"]["id"], id);
}

pub(super) fn run_selected(app: &mut EditorApp, id: &str, expected: &str) {
    let prepared = read(app, "prepared", 16384);
    assert_eq!(prepared["arguments"]["id"], id);
    let msg = json!({"jsonrpc":"2.0","id":"browser","method":"tools/call",
        "params":{"name":prepared["name"],"arguments":prepared["arguments"]}});
    apply(app, &msg, expected);
}

#[test]
fn command_browser_pages_retain_literal_drafts_and_prepare_one_independent_tool_call() {
    let mut app = app("browser-remote-read");
    open_select(&mut app, "node_rename");
    let before = app.controller.snapshot().clone();
    edit(&mut app, json!({"action":"search","text":"node_rename"}));
    assert_eq!(read(&mut app, "search", 6)["text"], "node_rename");
    assert!(read(&mut app, "catalogue", 67)["items"].as_array().unwrap().iter().any(|v| v["id"] == "node_rename"));
    let literal = "  \n { 未完成 ✨ \n ";
    edit(&mut app, json!({"action":"arguments","text":literal}));
    assert!(!state(&mut app).to_string().contains("未完成"));
    assert_eq!(read(&mut app, "arguments", 7)["text"], literal);
    let stale = message(&app, READ, json!({"section":"prepared"}));
    refused(&mut app, READ, stale["params"]["arguments"].clone());
    let valid = json!({"id":2,"name":"部位 🌺"});
    edit(&mut app, json!({"action":"arguments","text":valid.to_string()}));
    refused(&mut app, READ, stale["params"]["arguments"].clone());
    let p = read(&mut app, "prepared", 11);
    assert_eq!(p, json!({"name":"node_rename","arguments":valid,"effect":"document-edit"}));
    assert_eq!(app.controller.snapshot(), &before);
    assert_eq!(read(&mut app, "result", 16384)["result"], Value::Null);
    call(&mut app, p["name"].as_str().unwrap(), p["arguments"].clone());
    assert_eq!(app.controller.snapshot()["model"]["nodes"]["children"][0]["name"], valid["name"]);
    app.command(json!({"op":"undo"}));
    assert_eq!(app.controller.snapshot()["model"], before["model"]);
    edit(&mut app, json!({"action":"close"}));
    assert!(!app.windows.command_browser_open());
}

#[test]
fn command_browser_lost_writer_and_changed_target_cancel_without_retargeting() {
    for case in ["writer", "stale_document", "stale_input", "selection"] {
        let mut app = app(&format!("browser-remote-stale-{case}"));
        app.controller.select_nodes(&[2]).unwrap();
        open_select(&mut app, "NodeCommand.CopyNode");
        let msg = message(&app, "editor_command_browser_run_copy", json!({"id":"NodeCommand.CopyNode"}));
        let reply = request_panel_discard(&mut app, &msg);
        if case == "writer" {
            drop(reply);
        } else {
            reply.write_line(&mut Vec::new()).unwrap();
        }
        match case {
            "stale_document" => {
                app.command(json!({"op":"node.rename","id":2,"name":"New name"}));
            }
            "stale_input" => {
                app.windows.set_command_browser_open(false);
                app.windows.set_command_browser_open(true);
            }
            "selection" => {
                app.controller.select_nodes(&[1]).unwrap();
            }
            _ => {}
        }
        let before = app.controller.snapshot().clone();
        finish_panel_discards(&mut app);
        assert_eq!(app.controller.snapshot(), &before);
        assert_eq!(
            app.panel_discards[6].state()["state"],
            match case {
                "writer" => "reply_lost",
                "selection" => "stale_target",
                other => other,
            }
        );
    }
}

#[test]
fn command_browser_each_acp_read_or_replacement_requires_review_of_the_original_call() {
    for case in ["read", "read_denied", "edit", "edit_denied", "close", "invalid"] {
        let mut app = app(&format!("browser-acp-{case}"));
        open_select(&mut app, "node_rename");
        edit(&mut app, json!({"action":"arguments","text":"private draft"}));
        let before = app.windows.browser_identity();
        let (mut peer, token) = draft_peer(&mut app);
        let msg = match case {
            "read" | "read_denied" => message(&app, READ, json!({"section":"arguments"})),
            "close" => message(&app, EDIT, json!({"action":"close"})),
            "invalid" => message(&app, EDIT, json!({"action":"select","id":"not.a.tool"})),
            _ => message(&app, EDIT, json!({"action":"arguments","text":""})),
        };
        let original = draft_http(&app, &token, &msg);
        let duplicate = draft_http(&app, &token, &msg);
        serve_panel_review(&mut app, 6);
        assert_eq!(app.panel_discards[6].state()["state"], "awaiting_human");
        assert_eq!(app.windows.browser_identity(), before);
        assert_eq!(lifecycle_http_result(duplicate, "browser")["isError"], true);
        let path = app.tools.store_path.clone();
        let denied = case.ends_with("_denied");
        Harness::new().click(Role::Button, if denied { "Deny changes this turn" } else { "Allow once" }, |ctx| {
            app.agent.host_approval_window(ctx, path.as_deref())
        });
        serve_agent_requests(&mut app);
        let r = lifecycle_http_result(original, "browser");
        assert_eq!(r["isError"], denied, "{case}: {r}");
        finish_panel_discards(&mut app);
        if denied {
            assert_eq!(app.windows.browser_identity(), before);
            assert_eq!(app.panel_discards[6].state()["state"], "consent_invalid");
        } else {
            match case {
                "read" => assert!(r["structuredContent"]["commandBrowserContent"]["base64"].is_string()),
                "close" => assert!(!app.windows.command_browser_open()),
                "edit" => assert_ne!(app.windows.browser_identity(), before),
                "invalid" => assert_eq!(app.windows.browser_identity(), before),
                _ => unreachable!(),
            }
        }
        peer.finish(&mut app);
    }
}
