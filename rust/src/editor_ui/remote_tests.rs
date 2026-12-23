    fn revision(app: &EditorApp) -> u64 {
        app.controller.snapshot()["revision"].as_u64().unwrap()
    }

    fn dialog(app: &mut EditorApp) -> Value {
        call(app, "editor_state", json!({"include": []}))["dialog"].clone()
    }

    /// The arguments that answer the open dialog, plus `more`.
    fn answer(app: &mut EditorApp, answer: &str, more: Value) -> Value {
        let mut arguments = json!({"expectedDialogIdentity": dialog(app)["identity"], "answer": answer});
        arguments.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        arguments
    }

    fn rename(app: &mut EditorApp, name: &str) {
        app.command(json!({"op": "node.rename", "id": 2, "name": name}));
        assert_eq!(app.controller.snapshot()["modified"], true);
    }

    #[test]
    fn the_unsaved_dialog_is_named_in_refusals_and_answered_like_its_buttons() {
        let mut app = app("remote-dialog-unsaved");
        let project = app.controller.project_path().unwrap().to_owned();
        rename(&mut app, "Edited");
        app.command(json!({"op": "new"}));
        let open = dialog(&mut app);
        assert_eq!((&open["kind"], &open["answers"], &open["needsPath"], &open["action"]),
            (&json!("unsaved"), &json!(["save", "discard", "cancel"]), &json!(false), &json!("new")));
        let blocked = error(&mut app, "open", json!({"path": project}));
        assert_eq!((&blocked["code"], &blocked["details"]["dialog"]), (&json!("dialog_open"), &open));

        // Nothing but the right answer to this very dialog does anything.
        let before = document(&app);
        let stale = json!({"expectedDialogIdentity": "unsaved:0", "answer": "cancel"});
        let refusal = error(&mut app, "editor_dialog_answer", stale);
        assert_eq!((&refusal["code"], &refusal["details"]["dialog"]), (&json!("identity_conflict"), &open));
        for (choice, more, code) in [("confirm", json!({}), "invalid_argument"), ("discard", json!({}), "invalid_argument"),
            ("discard", json!({"expectedRevision": revision(&app) - 1}), "revision_conflict")] {
            let arguments = answer(&mut app, choice, more);
            assert_eq!(error(&mut app, "editor_dialog_answer", arguments)["code"], code, "{choice}");
        }
        assert_eq!((document(&app), dialog(&mut app)), (before.clone(), open.clone()));

        let arguments = answer(&mut app, "cancel", json!({}));
        assert_eq!(call(&mut app, "editor_dialog_answer", arguments), json!({"answered": true, "dialog": null}));
        assert_eq!(document(&app), before);

        app.command(json!({"op": "new"}));
        assert_ne!(dialog(&mut app)["identity"], open["identity"], "the same question again is another dialog");
        let current = revision(&app);
        let arguments = answer(&mut app, "discard", json!({"expectedRevision": current}));
        call(&mut app, "editor_dialog_answer", arguments);
        assert!(app.controller.project_path().is_none());
        assert_eq!(app.controller.snapshot()["modified"], false);
    }

    #[test]
    fn saving_from_the_unsaved_dialog_takes_a_path_and_keeps_the_dialog_when_it_fails() {
        let mut app = app("remote-dialog-save");
        let dir = temp_dir("remote-dialog-save-target");
        let project = app.controller.project_path().unwrap().to_owned();
        call(&mut app, "new", json!({}));
        app.command(json!({"op": "node.create", "class": "Node", "parent": 1, "name": "Kept"}));
        assert_eq!(app.controller.snapshot()["modified"], true, "{}", app.controller.status());
        app.request_open(project.to_str().unwrap());
        assert_eq!(dialog(&mut app)["needsPath"], true);
        let arguments = answer(&mut app, "save", json!({}));
        assert_eq!(error(&mut app, "editor_dialog_answer", arguments)["code"], "invalid_argument");
        let arguments = answer(&mut app, "save", json!({"path": dir.join("missing/kept.inx")}));
        let failed = error(&mut app, "editor_dialog_answer", arguments);
        assert_eq!(dialog(&mut app)["message"], failed["message"]);
        let target = dir.join("kept.inx");
        let arguments = answer(&mut app, "save", json!({"path": target}));
        call(&mut app, "editor_dialog_answer", arguments);
        assert!(target.exists());
        assert_eq!(app.controller.project_path(), Some(project.as_path()));
    }

    #[test]
    fn a_closed_editor_ends_its_studio_and_starts_no_other() {
        let mut app = app("remote-exit-studio");
        let join = |app: &EditorApp| app.controller.studio().start(&json!({"attach": 1}), None).unwrap_err().code;
        assert_eq!(join(&app), "not_found");
        eframe::App::on_exit(&mut app, None);
        assert_eq!(join(&app), "studio_closing");
    }

    #[test]
    fn the_restore_prompt_is_answered_remotely() {
        for choice in ["cancel", "restore"] {
            let (mut app, project, id) = app_with_autosave(&format!("remote-dialog-restore-{choice}"));
            call(&mut app, "new", json!({}));
            app.tools.prompt = Some(RestorePrompt { project: project.to_str().unwrap().into(), backups: 1 });
            let open = dialog(&mut app);
            assert_eq!((&open["kind"], &open["answers"]), (&json!("restorePrompt"), &json!(["restore", "cancel"])));
            assert!(!open.to_string().contains(project.parent().unwrap().to_str().unwrap()), "no path in {open}");
            let listed = |app: &mut EditorApp| call(app, "editor_autosave_list", json!({}))["items"].as_array().unwrap()
                .iter().any(|item| item["id"] == id);
            let arguments = answer(&mut app, "discard", json!({}));
            assert_eq!(error(&mut app, "editor_dialog_answer", arguments)["code"], "person_only");
            assert!(listed(&mut app) && dialog(&mut app) == open, "nothing happened");
            let arguments = answer(&mut app, choice, json!({}));
            assert_eq!(call(&mut app, "editor_dialog_answer", arguments)["dialog"], Value::Null, "{choice}");
            let name = app.controller.snapshot()["model"]["nodes"]["children"][0]["name"].clone();
            let kept = listed(&mut app);
            match choice {
                "cancel" => assert!(app.controller.project_path().is_none() && kept),
                _ => assert!(app.controller.project_path() == Some(project.as_path()) && name == "Autosaved" && kept),
            }
        }
    }

    #[test]
    fn a_can3_deletion_is_confirmed_only_at_the_revision_it_was_asked_for() {
        use crate::editor_test_support::Harness;
        let mut app = can3_scene_app("remote-dialog-can3");
        let scenes = |app: &EditorApp| app.controller.snapshot()["model"]["scenes"].as_array().unwrap().len();
        let before = scenes(&app);
        click_scene_delete(&mut app, &mut Harness::new(), "scene-guid");
        let open = dialog(&mut app);
        assert_eq!((&open["kind"], &open["answers"], &open["action"]), (&json!("can3Delete"), &json!(["confirm", "cancel"]), &json!("scene")));
        let arguments = answer(&mut app, "confirm", json!({}));
        assert_eq!(error(&mut app, "editor_dialog_answer", arguments)["code"], "invalid_argument");
        let arguments = answer(&mut app, "cancel", json!({}));
        call(&mut app, "editor_dialog_answer", arguments);
        assert_eq!((scenes(&app), dialog(&mut app)), (before, Value::Null));
        click_scene_delete(&mut app, &mut Harness::new(), "scene-guid");
        let current = revision(&app);
        let arguments = answer(&mut app, "confirm", json!({"expectedRevision": current}));
        call(&mut app, "editor_dialog_answer", arguments);
        assert_eq!(scenes(&app), before - 1);
    }

    #[test]
    fn a_path_prompt_takes_a_path_and_asks_about_unsaved_changes_next() {
        use crate::editor_windows::PromptKind;
        let mut app = app("remote-dialog-path");
        let project = app.controller.project_path().unwrap().to_owned();
        app.windows.prompt_for_test(PromptKind::Open);
        let open = dialog(&mut app);
        assert_eq!((&open["kind"], &open["needsPath"], &open["purpose"]), (&json!("path"), &json!(true), &json!("open")));
        let arguments = answer(&mut app, "accept", json!({}));
        assert_eq!(error(&mut app, "editor_dialog_answer", arguments)["code"], "invalid_argument");
        let arguments = answer(&mut app, "accept", json!({"path": "/nowhere/a.inx"}));
        assert!(error(&mut app, "editor_dialog_answer", arguments)["message"].as_str().unwrap().starts_with("Open failed"));
        rename(&mut app, "Edited");
        app.windows.prompt_for_test(PromptKind::Open);
        let arguments = answer(&mut app, "accept", json!({"path": project}));
        assert_eq!(call(&mut app, "editor_dialog_answer", arguments)["dialog"]["kind"], "unsaved");
    }

    #[test]
    fn a_client_gives_up_unsaved_changes_only_with_the_current_revision() {
        let mut app = app("remote-discard");
        let project = app.controller.project_path().unwrap().to_owned();
        rename(&mut app, "Edited");
        let current = revision(&app);
        let refusal = error(&mut app, "open", json!({"path": project}));
        assert_eq!((&refusal["code"], &refusal["details"]["revision"]), (&json!("unsaved_changes"), &json!(current)));
        for (more, code) in [(json!({"discardUnsaved": true}), "invalid_argument"),
            (json!({"discardUnsaved": true, "expectedRevision": current - 1}), "revision_conflict")] {
            let refusal = editor_reply(&mut app, "editor_quit", more);
            assert_eq!(refusal["structuredContent"]["error"]["code"], code, "{refusal}");
        }
        // A draft is not a saved change: it stays in the way.
        app.select_node_draft(2);
        app.controller.set_draft_name("Typed".into());
        let discard = json!({"discardUnsaved": true, "expectedRevision": current});
        let refusal = editor_reply(&mut app, "editor_quit", discard.clone());
        assert_eq!(refusal["structuredContent"]["error"]["code"], "draft_open", "{refusal}");
        app.controller.discard_draft();
        assert_eq!(error(&mut app, "editor_quit", json!({}))["code"], "unsaved_changes");
        let reply = editor_reply(&mut app, "editor_quit", discard);
        assert_eq!(reply["isError"], false, "{reply}");
        assert_eq!(app.controller.snapshot()["modified"], true);
    }

    #[test]
    fn a_quit_that_gives_up_the_changes_closes_the_window() {
        let mut app = app("remote-quit-discard");
        rename(&mut app, "Edited");
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "editor_quit",
            "arguments": {"discardUnsaved": true, "expectedRevision": revision(&app)}}});
        CTX.with(|ctx| app.answer_client(ctx, &message)).write_line(&mut Vec::new()).unwrap();
        let output = egui::Context::default().run(egui::RawInput::default(), |ctx| { app.finish_remote_quit(ctx); });
        assert!(app.closing);
        assert!(output.viewport_output[&egui::ViewportId::ROOT].commands.contains(&egui::ViewportCommand::Close));
    }

    /// The result of a call whose arguments the schema of `mcp.rs` may not declare yet.
    fn editor_reply(app: &mut EditorApp, name: &str, arguments: Value) -> Value {
        rpc(app, "tools/call", json!({"name": name, "arguments": arguments}))
    }

    /// An editor with an unmodified project and an autosave of it whose node 2 is named "Autosaved".
    fn app_with_autosave(name: &str) -> (EditorApp, PathBuf, String) {
        let mut app = app(name);
        let dir = temp_dir(&format!("{name}-project"));
        let project = dir.join("face.inx");
        call(&mut app, "save", json!({"path": project}));
        let config = app.tools.config_dir.clone().unwrap();
        let mut session = soul2d_core::Session::new();
        for request in [json!({"op": "open", "path": project}), json!({"op": "node.rename", "id": 2, "name": "Autosaved"})] {
            assert_eq!(session.handle_request(&request)["succeeded"], true);
        }
        let now = autosave::Now { mono_secs: 0, unix_secs: 2_000_000 };
        let mut writer = Autosave::new(config, now);
        writer.set_project(Some(project.clone()), now);
        let backup = writer.autosave_now(&autosave::Settings::default(), now, |path| {
            let saved = session.handle_request(&json!({"op": "save", "path": path}));
            saved["succeeded"].as_bool().filter(|saved| *saved).map(|_| ()).ok_or_else(|| saved.to_string())
        }).unwrap();
        // The project was saved long before its autosave.
        std::fs::File::options().write(true).open(&project).unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000)).unwrap();
        let folder = backup.parent().unwrap().file_name().unwrap().to_str().unwrap();
        let id = format!("{folder}/{}", backup.file_name().unwrap().to_str().unwrap());
        (app, project, id)
    }

    #[test]
    fn an_open_names_the_newer_autosaves_and_one_is_restored_by_its_id() {
        let (mut app, project, id) = app_with_autosave("remote-autosave");
        let opened = call(&mut app, "open", json!({"path": project}));
        assert_eq!(opened["backups"][0]["id"], id, "{}", opened["backups"]);
        let listed = call(&mut app, "editor_autosave_list", json!({}))["items"][0].clone();
        assert_eq!((&listed["id"], &listed["project"]), (&json!(id), &json!(project)));
        assert!(listed["bytes"].as_u64().unwrap() > 0 && listed["savedAt"].as_str().unwrap().ends_with('Z'), "{listed}");
        assert_eq!(state(&mut app)["recentProjects"][0], json!({"path": project, "exists": true}));

        assert_eq!(refused(&mut app, "editor_autosave_restore", json!({"id": "../face.inx"})), "the autosave was not found");
        rename(&mut app, "Edited");
        assert_eq!(error(&mut app, "editor_autosave_restore", json!({"id": id}))["code"], "unsaved_changes");
        let current = revision(&app);
        call(&mut app, "editor_autosave_restore", json!({"id": id, "discardUnsaved": true, "expectedRevision": current}));
        assert_eq!(app.controller.snapshot()["model"]["nodes"]["children"][0]["name"], "Autosaved");
        assert_eq!(app.controller.project_path(), Some(project.as_path()), "a save goes to the project");
        assert_eq!(app.controller.snapshot()["modified"], true, "the project file does not have it yet");
    }

    /// The preview refresh keeps the model of the snapshot, so no operation on its list may change the document.
    #[test]
    fn pose_calls_leave_the_window_with_the_whole_state() {
        let mut app = app("remote-pose");
        for (tool, arguments) in [("value_set", json!({"id": 10, "value": [0.5, 0]})),
            ("physics_step", json!({"dt": 0.1})), ("history_summary", json!({}))] {
            let reply = editor_reply(&mut app, tool, arguments);
            assert_eq!(reply["isError"], false, "{tool}: {reply}");
            let fresh = app.controller.with_session(|session| session.snapshot());
            assert_eq!(app.controller.snapshot(), &fresh, "{tool}");
        }
    }

    #[test]
    fn the_studio_starts_for_the_coding_agent_only_after_a_person_allows_it() {
        use crate::editor_test_support::{has, Harness};
        use egui::accesskit::Role;
        for answer in ["Allow once", "Deny changes this turn"] {
            let mut app = app(&format!("remote-acp-studio-{}", answer.len()));
            app.tools.store.set("Outline.visible", false).unwrap();
            let endpoint = crate::editor_agent::McpEndpoint::bind().unwrap();
            // No Studio runs here, so an allowed call ends in the refusal of the Studio, not of the editor.
            let quit = lifecycle_http(&endpoint, &json!({"jsonrpc":"2.0", "id":"studio", "method":"tools/call",
                "params":{"name":"studio_quit", "arguments":{}}}));
            let mut peer = LifecyclePeer::attach(&mut app, Some(endpoint));
            lifecycle_prompt(&mut app, &peer);
            let mut harness = Harness::new();
            let mut frame = eframe::Frame::_new_kittest();
            harness.frame(Vec::new(), |ctx| app.update(ctx, &mut frame));
            let path = app.tools.store_path.clone();
            let output = harness.frame(Vec::new(), |ctx| app.agent.host_approval_window(ctx, path.as_deref()));
            assert!(has(&output, Role::Button, answer));
            harness.click(Role::Button, answer, |ctx| app.agent.host_approval_window(ctx, path.as_deref()));
            harness.frame(Vec::new(), |ctx| app.update(ctx, &mut frame));
            let result = lifecycle_http_result(quit, "studio");
            assert_eq!(result["isError"], true);
            let code = if answer != "Allow once" { "approval_denied" } else { "studio_offline" };
            assert_eq!(result["structuredContent"]["error"]["code"], code, "{result}");
            peer.finish(&mut app);
        }
    }

    #[test]
    fn the_coding_agent_does_not_answer_dialogs() {
        let mut app = app("remote-acp-dialog");
        rename(&mut app, "Edited");
        app.command(json!({"op": "new"}));
        let arguments = answer(&mut app, "cancel", json!({}));
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "editor_dialog_answer", "arguments": arguments}});
        let mut approval = crate::editor_agent::HostApproval::default();
        let reply = agent_rpc(&mut app, &mut approval, &message).unwrap();
        assert_eq!(reply["result"]["structuredContent"]["error"]["code"], "person_only", "{reply}");
        assert!(app.unsaved.is_some());
    }

    #[test]
    fn the_state_says_where_the_editor_listens_and_never_the_token() {
        let mut app = app("remote-state-mcp");
        assert_eq!(state(&mut app)["mcp"], json!({"running": false, "url": null, "auth": null, "hostFile": null, "error": null}));
        let settings = McpSettings { enabled: true, host: "127.0.0.1".into(), port: 0, auth: true };
        app.mcp_server = Some(test_host(&settings, Some("a-secret-token".into())).unwrap());
        let seen = state(&mut app);
        assert_eq!((&seen["mcp"]["running"], &seen["mcp"]["auth"]), (&json!(true), &json!("env")));
        assert!(seen["mcp"]["url"].as_str().unwrap().starts_with("http://127.0.0.1:"));
        assert!(!seen.to_string().contains("a-secret-token"));
        assert_eq!(seen["studio"]["running"], false);
        // It changes with every frame, so clients that compare states get it only on request.
        assert!(seen.get("performance").is_none());
        assert!(call(&mut app, "editor_state", json!({"include": ["performance"]}))["performance"]["frameMs"].is_number());
    }

    #[test]
    fn a_wait_of_the_coding_agent_does_not_hold_the_window() {
        use crate::editor_test_support::Harness;
        let mut app = app("remote-acp-wait");
        app.tools.store.set("Outline.visible", false).unwrap();
        let endpoint = crate::editor_agent::McpEndpoint::bind().unwrap();
        let wait = lifecycle_http(&endpoint, &json!({"jsonrpc":"2.0", "id":"wait", "method":"tools/call",
            "params":{"name":"wait_for_change", "arguments":{"timeoutMs":5000}}}));
        let mut peer = LifecyclePeer::attach(&mut app, Some(endpoint));
        lifecycle_prompt(&mut app, &peer);
        let mut frame = eframe::Frame::_new_kittest();
        let started = Instant::now();
        Harness::new().frame(Vec::new(), |ctx| app.update(ctx, &mut frame));
        assert!(started.elapsed() < Duration::from_secs(4), "the frame waited for a change");
        rename(&mut app, "Edited");
        CTX.with(|ctx| app.observe(ctx, "node_rename", "test"));
        let result = lifecycle_http_result(wait, "wait");
        assert_eq!(result["isError"], false, "{result}");
        assert!(result["structuredContent"]["events"].to_string().contains("document"), "{result}");
        peer.finish(&mut app);
    }

    /// An editor in which `panel` holds a draft, made as a person makes it where a test can.
    fn app_with_draft(panel: &str) -> EditorApp {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        use super::super::shell_flow_tests::object_number_text;
        // Tests that use the same panel run at the same time, each in its own folder.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let name = format!("remote-draft-{panel}-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let mut harness = Harness::new();
        harness.screen = egui::vec2(1500.0, 4000.0);
        let central = |ctx: &egui::Context, show: &mut dyn FnMut(&mut egui::Ui)| { egui::CentralPanel::default().show(ctx, |ui| show(ui)); };
        let ran = |app: &mut EditorApp, request: Value| {
            let reply = app.controller.core_request(&request);
            assert_eq!(reply["succeeded"], true, "{request}: {reply}");
        };
        let mut app = match panel {
            "can3Scene" | "can3Track" | "can3Curve" | "can3Key" | "can3Value" => can3_scene_app(&name),
            "motion3" | "liveForms" => return panel_discard_app(&name, panel == "liveForms", true).0,
            "objects" => return object_discard_app(&name, true).0,
            "windows" => return flip_cancel_app(&name, true).0,
            "physicsGroups" => runtime_export_app(&name, true),
            _ => app(&name),
        };
        let dir = temp_dir(&format!("{name}-files"));
        match panel {
            "nodeName" => {
                app.controller.select_node(2).unwrap();
                app.controller.set_draft_name("Typed".into());
            }
            "can3Value" => {
                begin_can3_key(&mut app, &mut harness, "scene-guid", "track-guid", "live2dParam_ParamTest", None);
                set_can3_key_fields(&mut app, &mut harness, -5, 0.4, "STEP");
                let request = app.can3_key_draft.as_ref().unwrap().request();
                ran(&mut app, request);
                app.can3_key_draft = None;
                harness.click(Role::Button, "Edit anchor -5 in \"live2dParam_ParamTest\"", |ctx| draw_can3_scalar_gui(&mut app, ctx));
                app.controller.set_draft_value(0.5);
            }
            "can3Scene" => app.can3_scene_draft.name = "Typed".into(),
            "can3Track" => {
                harness.text("New track name", "Typed", |ctx| draw_can3_scene_gui(&mut app, ctx));
            }
            "can3Curve" => {
                can3_curve_attach(&mut app, &name);
                harness.click(Role::Button, "Add CAN3 scene", |ctx| draw_can3_scene_gui(&mut app, ctx));
                harness.click(Role::Button, "Add CAN3 track", |ctx| draw_can3_scene_gui(&mut app, ctx));
                can3_curve_choose(&mut app, &mut harness, "New curve target", "ParamTest (ParamTest)");
            }
            "can3Key" => {
                begin_can3_key(&mut app, &mut harness, "scene-guid", "track-guid", "live2dParam_ParamTest", None);
                set_can3_key_fields(&mut app, &mut harness, -5, 0.4, "STEP");
            }
            "mediaTracks" | "sequence" => {
                ran(&mut app, json!({"op": "animation.create", "name": "Idle"}));
                let image = dir.join("frame1.png");
                image::RgbaImage::from_pixel(2, 2, image::Rgba([9, 0, 0, 255])).save(&image).unwrap();
                ran(&mut app, json!({"op": "animation.image.add", "name": "Idle", "path": image}));
                let snapshot = app.controller.snapshot().clone();
                let mut requests = Vec::new();
                if panel == "sequence" {
                    harness.click(Role::Button, "2 frames", |ctx| central(ctx, &mut |ui| app.sequence_panel.show(ui, &snapshot, "Idle", 0, &mut requests)));
                } else {
                    harness.text("Image key value", "7", |ctx| central(ctx, &mut |ui| app.media_tracks.show(ui, &snapshot, "Idle", 0, &mut requests)));
                }
                assert!(requests.is_empty());
            }
            "strokes" => {
                harness.click(Role::Button, "New stroke", |ctx| central(ctx, &mut |ui| { app.strokes.show(ui, &mut app.controller); }));
            }
            "recognition" => {
                app.controller.with_session(|session| session.set_local_illustration_provider(true));
                harness.click(Role::Button, "Propose part roles", |ctx| central(ctx, &mut |ui| { app.recognition.show(ui, &mut app.controller); }));
            }
            "physicsGroups" => {
                let show = |app: &mut EditorApp, ctx: &egui::Context| central(ctx, &mut |ui| { app.physics_groups.show(ui, &mut app.controller); });
                harness.click(Role::Button, "Sway (group 0)", |ctx| show(&mut app, ctx));
                harness.text("Name", "Typed", |ctx| show(&mut app, ctx));
            }
            "bindingValues" => {
                ran(&mut app, json!({"op": "binding.set_trs", "parameter": 10, "nodes": [2], "key": [1, 0], "translation": [4.0, -2.0]}));
                let snapshot = app.controller.snapshot().clone();
                object_number_text(&mut harness, "Vertex 0 offset", "3", |ctx| central(ctx, &mut |ui| {
                    app.parameters.values.show(ui, &snapshot["model"], snapshot["revision"].as_u64().unwrap(), 10, 2, [1, 0]);
                }));
            }
            "meshEdit" => {
                call(&mut app, "editor_window_set", json!({"mode": "mesh", "target": 2}));
                app.mesh_tools.flip(false);
            }
            "depthEdit" => {
                open_grid(&mut app, &dir);
                call(&mut app, "editor_window_set", json!({"mode": "depth", "target": 5, "tool": "attached_point"}));
                draw_depth(&mut app);
            }
            "animation" => {
                ran(&mut app, json!({"op": "animation.create", "name": "Idle"}));
                let snapshot = app.controller.snapshot().clone();
                app.animation_draft = AnimationDraft::read(("Idle".into(), snapshot["revision"].as_u64().unwrap()), &snapshot["model"]["animations"]["Idle"]);
                app.animation_draft.length += 5;
            }
            "timeline" => {
                ran(&mut app, json!({"op": "animation.create", "name": "Idle"}));
                app.timeline_marker_at = Some(("Idle".into(), 0));
                app.timeline_marker_text = "Typed".into();
            }
            "parameters" => app.parameters.split = Some((10, vec![2])),
            "merge" => app.tools.merge.planned = Some(("typed.psd".into(), 0)),
            other => panic!("no draft of {other}"),
        }
        app
    }

    fn open_grid(app: &mut EditorApp, dir: &Path) {
        let (mut model, texture) = model_and_texture();
        let transform = model["nodes"]["transform"].clone();
        model["nodes"]["children"].as_array_mut().unwrap().push(json!({"uuid": 5, "name": "Grid", "type": "GridDeformer", "dynamic": false,
            "enabled": true, "zsort": 0.0, "transform": transform, "children": [], "lockToRoot": false, "pinToMesh": false,
            "grid_axis_x": [0.0, 50.0, 100.0], "grid_axis_y": [0.0, 50.0, 100.0], "depths": vec![0.0; 9]}));
        let path = dir.join("grid.inx");
        std::fs::write(&path, soul2d_core::model_import::inx_bytes(&model, &[texture]).unwrap()).unwrap();
        app.command(json!({"op": "open", "path": path}));
        assert_eq!(app.controller.snapshot()["model"]["nodes"]["children"][1]["uuid"], 5, "{}", app.controller.status());
    }

    /// Drags the middle vertex of the grid up.
    fn draw_depth(app: &mut EditorApp) {
        use crate::editor_depth::Ev;
        use crate::editor_mesh_tools::Mods;
        let (at, mods) = ([50.0, 50.0], Mods::default());
        app.depth_tools.event(Ev::Press { at, sy: 100.0, mods });
        app.depth_tools.event(Ev::Move { at, sy: 60.0, mods });
        app.depth_tools.event(Ev::Release { at, sy: 60.0, mods });
    }

    fn draft_of(app: &mut EditorApp, panel: &str) -> Value {
        let drafts = state(app)["drafts"].clone();
        drafts.as_array().unwrap().iter().find(|draft| draft["panel"] == panel).unwrap_or_else(|| panic!("no {panel} in {drafts}")).clone()
    }

    fn resolve(draft: &Value, action: &str) -> Value {
        json!({"panel": draft["panel"], "action": action, "expectedIdentity": draft["identity"]})
    }

    #[test]
    fn each_panel_draft_holds_up_a_save_or_a_new_document_until_it_is_resolved() {
        let mut applied = Vec::new();
        for panel in ["mediaTracks", "strokes", "recognition", "can3Key", "can3Curve", "can3Track", "can3Scene", "motion3", "liveForms",
            "objects", "nodeName", "can3Value", "bindingValues", "sequence", "physicsGroups", "windows", "meshEdit", "depthEdit",
            "animation", "timeline", "parameters", "merge"] {
            for action in ["discard", "apply"] {
                let mut app = app_with_draft(panel);
                assert_eq!(dirty_panels(&mut app), [panel]);
                let draft = draft_of(&mut app, panel);
                if action == "apply" && !draft["actions"].as_array().unwrap().contains(&json!("apply")) { continue; }
                let target = app.controller.project_path().unwrap().with_file_name(format!("saved-{panel}-{action}"))
                    .with_extension(app.controller.project_path().unwrap().extension().unwrap());
                let saves = matches!(panel, "animation" | "timeline" | "parameters" | "merge");
                let blocked = |app: &mut EditorApp| if saves {
                    let revision = revision(app);
                    ("new", json!({"discardUnsaved": true, "expectedRevision": revision}))
                } else { ("save", json!({"path": target})) };
                let (tool, arguments) = blocked(&mut app);
                let refusal = error(&mut app, tool, arguments);
                assert_eq!(refusal["code"], "draft_open", "{panel}: {refusal}");
                assert_eq!(refusal["details"]["drafts"][0]["panel"], panel);
                assert!(!target.exists());
                let model = app.controller.snapshot()["model"].clone();
                // Raw text that is no number cannot be written; the panel keeps it.
                if action == "apply" && matches!(panel, "motion3" | "liveForms") {
                    error(&mut app, "editor_draft_resolve", resolve(&draft, action));
                    assert_eq!((dirty_panels(&mut app), &app.controller.snapshot()["model"]), (vec![panel.to_owned()], &model));
                    continue;
                }
                let left = call(&mut app, "editor_draft_resolve", resolve(&draft, action))["drafts"].clone();
                assert!(left.as_array().unwrap().iter().all(|draft| draft["dirty"] == false), "{panel} {action}: {left}");
                assert_eq!(app.controller.snapshot()["model"] != model, action == "apply" && panel != "windows", "{panel} {action}");
                if action == "apply" { applied.push(panel); }
                let (tool, arguments) = blocked(&mut app);
                call(&mut app, tool, arguments);
                assert_eq!(target.exists(), !saves, "{panel} {action}");
            }
        }
        assert_eq!(applied, ["mediaTracks", "strokes", "recognition", "can3Key", "can3Curve", "can3Track", "can3Scene", "objects", "nodeName",
            "can3Value", "bindingValues", "sequence", "physicsGroups", "windows", "meshEdit", "depthEdit", "animation"]);
    }

    #[test]
    fn a_draft_is_resolved_only_as_it_was_read() {
        let mut app = app_with_draft("nodeName");
        let draft = draft_of(&mut app, "nodeName");
        app.controller.set_draft_name("Typed later".into());
        let refusal = error(&mut app, "editor_draft_resolve", resolve(&draft, "apply"));
        assert_eq!((&refusal["code"], &refusal["details"]["drafts"][0]["summary"]), (&json!("identity_conflict"), &json!("Face -> Typed later")));
        let draft = draft_of(&mut app, "nodeName");
        for (change, code) in [(json!({"action": "undo"}), "invalid_argument"), (json!({"panel": "strokes"}), "not_found"),
            (json!({"expectedRevision": revision(&app) + 1}), "revision_conflict")] {
            let mut arguments = resolve(&draft, "apply");
            arguments.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
            assert_eq!(error(&mut app, "editor_draft_resolve", arguments)["code"], code, "{change}");
        }
        assert_eq!(app.controller.snapshot()["model"]["nodes"]["children"][0]["name"], "Face");
        call(&mut app, "editor_draft_resolve", resolve(&draft, "apply"));
        assert_eq!(app.controller.snapshot()["model"]["nodes"]["children"][0]["name"], "Typed later");
    }

    #[test]
    fn mesh_and_depth_edits_step_back_and_forth() {
        for panel in ["meshEdit", "depthEdit"] {
            let mut app = app_with_draft(panel);
            let made = draft_of(&mut app, panel);
            assert_eq!(made["actions"], json!(["apply", "discard", "undo"]));
            call(&mut app, "editor_draft_resolve", resolve(&made, "undo"));
            let undone = draft_of(&mut app, panel);
            assert_eq!((&undone["dirty"], &undone["actions"]), (&json!(false), &json!(["discard", "redo"])), "{panel}");
            call(&mut app, "editor_draft_resolve", resolve(&undone, "redo"));
            assert_eq!(draft_of(&mut app, panel)["dirty"], true, "{panel}");
        }
    }

    #[test]
    fn the_coding_agent_needs_a_person_for_drafts_and_may_not_apply_recognition() {
        let mut app = app_with_draft("recognition");
        let mut approval = crate::editor_agent::HostApproval::default();
        approval.set_active(true);
        let mut asked = |app: &mut EditorApp, arguments: Value| {
            let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "editor_draft_resolve", "arguments": arguments}});
            agent_rpc(app, &mut approval, &message).unwrap()["result"].clone()
        };
        let draft = draft_of(&mut app, "recognition");
        assert_eq!(asked(&mut app, resolve(&draft, "apply"))["structuredContent"]["error"]["code"], "person_only");
        let waiting = asked(&mut app, resolve(&draft, "discard"));
        assert!(waiting["content"][0]["text"].as_str().unwrap().starts_with("Waiting for host approval"), "{waiting}");
        assert_eq!(dirty_panels(&mut app), ["recognition"]);
        crate::editor_test_support::Harness::new().click(egui::accesskit::Role::Button, "Allow once", |ctx| approval.show(ctx, None));
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "editor_draft_resolve", "arguments": resolve(&draft, "discard")}});
        assert_eq!(agent_rpc(&mut app, &mut approval, &message).unwrap()["result"]["isError"], false);
        assert!(dirty_panels(&mut app).is_empty());
    }

    #[test]
    fn window_set_enters_a_mode_with_its_tool_and_options_and_leaves_it_without_edits_only() {
        let mut app = app("remote-window-mode");
        let entered = call(&mut app, "editor_window_set", json!({"mode": "mesh", "target": 2, "tool": "grid", "toolOptions": {"gridCuts": 5}}));
        assert_eq!((&entered["tool"]["mode"], &entered["tool"]["tool"]), (&json!("vertex"), &json!("grid")));
        assert_eq!(entered["tool"]["options"]["gridCuts"], json!({"value": 5, "min": 2, "max": 64}));
        assert_eq!((app.mesh_tools.settings.grid_cuts, app.controller.selected_node()), (5, Some(2)));
        for (options, start) in [(json!({"gridCuts": 65}), "gridCuts must be an integer from 2 to 64"), (json!({"radius": 5}), "this tool has the options"),
            (json!({"gridCuts": 7, "mirrorHorizontal": 1}), "mirrorHorizontal must be true or false")] {
            assert!(refused(&mut app, "editor_window_set", json!({"toolOptions": options})).starts_with(start), "{start}");
        }
        assert_eq!(app.mesh_tools.settings.grid_cuts, 5, "a refused call sets nothing");
        app.mesh_tools.flip(false);
        for arguments in [json!({"mode": "model"}), json!({"mode": "depth"}), json!({"toolOptions": {"mirrorVertical": true}})] {
            assert_eq!(error(&mut app, "editor_window_set", arguments.clone())["code"], "draft_open", "{arguments}");
        }
        assert!(app.mesh_tools.can_undo_edit());
        app.mesh_tools.undo_edit();
        assert_eq!(call(&mut app, "editor_window_set", json!({"mode": "model"}))["tool"]["mode"], "model");
        assert!(refused(&mut app, "editor_window_set", json!({"mode": "depth"})).ends_with("has no depth grid to edit"));
        call(&mut app, "editor_selection_set", json!({"nodes": [2]}));
        assert!(refused(&mut app, "editor_window_set", json!({"mode": "mesh", "target": 1})).ends_with("has no mesh to edit"));
        assert_eq!(app.controller.selected_nodes(), [2], "the selection comes back");

        open_grid(&mut app, &temp_dir("remote-window-mode-grid"));
        let entered = call(&mut app, "editor_window_set", json!({"mode": "depth", "target": 5, "tool": "ring",
            "toolOptions": {"ringMode": "edit", "amount": 0.5, "radiusY": 400}}));
        assert_eq!((&entered["tool"]["mode"], &entered["tool"]["options"]["amount"]["value"]), (&json!("depth"), &json!(0.5)));
        assert_eq!((app.depth_tools.ring_mode, app.depth_tools.brush.radius_y), (crate::editor_depth::RingMode::Edit, 400.0));
        assert!(refused(&mut app, "editor_window_set", json!({"toolOptions": {"radiusY": 401}})).starts_with("radiusY must be"));
    }

    #[test]
    fn window_set_moves_the_rest_of_the_window_and_keeps_typed_settings() {
        let mut app = app("remote-window-rest");
        app.tools.store.set("hasDoneQuickSetup", false).unwrap();
        let before = document(&app);
        let set = call(&mut app, "editor_window_set", json!({"settingsPage": "integration", "welcome": "open",
            "nodeTree": {"filter": "eye", "reverse": true}, "formEdit": true}));
        assert_eq!(set, json!({"settings": {"open": true, "page": "integration"}, "welcome": {"open": true},
            "nodeTree": {"filter": "eye", "reverse": true, "follow": false}, "formEdit": true}));
        let seen = state(&mut app);
        assert_eq!((&seen["windows"]["settings"], &seen["nodeTree"], &seen["formEdit"], &seen["windows"]["welcome"]),
            (&set["settings"], &set["nodeTree"], &json!(true), &json!(true)));
        app.windows.type_mcp_port_for_test(&app.tools.store, 9);
        assert_eq!(error(&mut app, "editor_window_set", json!({"settings": "closed", "formEdit": false}))["code"], "draft_open");
        assert!(app.form_edit, "a refused call sets nothing");
        app.windows.type_mcp_port_for_test(&app.tools.store, McpSettings::load(&app.tools.store).port);
        call(&mut app, "editor_window_set", json!({"settings": "closed", "welcome": "done"}));
        assert_eq!(state(&mut app)["windows"]["settings"], json!({"open": false, "page": null}));
        let stored = app_settings::Settings::load(app.tools.store_path.as_ref().unwrap()).unwrap().settings;
        assert_eq!(stored.get::<bool>("hasDoneQuickSetup"), Ok(true));
        assert_eq!(document(&app), before);

        let mut approval = crate::editor_agent::HostApproval::default();
        approval.set_active(true);
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "editor_window_set", "arguments": {"welcome": "done"}}});
        let reply = agent_rpc(&mut app, &mut approval, &message).unwrap();
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().starts_with("Waiting for host approval"), "it writes the settings: {reply}");
    }

    #[test]
    fn a_client_changes_the_autosave_settings_and_the_coding_agent_asks_first() {
        let mut app = app("remote-autosave-settings");
        let ask = |app: &mut EditorApp, key: &str, value: &Value| {
            let mut approval = crate::editor_agent::HostApproval::default();
            approval.set_active(true);
            let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "editor_settings_set", "arguments": {"key": key, "value": value}}});
            agent_rpc(app, &mut approval, &message).unwrap()
        };
        let stored = |app: &EditorApp| app_settings::Settings::load(app.tools.store_path.as_ref().unwrap()).unwrap().settings;
        let before = app.tools.autosave_settings;
        for (key, value) in [("AutosaveEnabled", json!(false)), ("AutosaveInterval", json!(6)), ("AutosaveFileLimit", json!(2)), ("SaveProjectOnClose", json!("dontSave"))] {
            let refusal = error(&mut app, "editor_settings_set", json!({"key": key, "value": value}));
            assert_eq!(refusal["code"], "person_only", "{key}: {refusal}");
            let reply = ask(&mut app, key, &value);
            assert_eq!(reply["result"]["structuredContent"]["error"]["code"], "person_only", "no approval is staged: {reply}");
            assert!(app.tools.store.raw(key).is_none(), "{key}");
        }
        assert_eq!(app.tools.autosave_settings, before);
        // The person weakened it. A client may bring it back.
        app.tools.store.set("AutosaveEnabled", false).unwrap();
        app.tools.store.set("SaveProjectOnClose", "dontSave".to_owned()).unwrap();
        for (key, value) in [("AutosaveEnabled", json!(true)), ("AutosaveInterval", json!(4)), ("AutosaveFileLimit", json!(9)), ("SaveProjectOnClose", json!("Ask"))] {
            let before = app.tools.store.raw(key).cloned();
            let reply = ask(&mut app, key, &value);
            assert!(reply["result"]["content"][0]["text"].as_str().unwrap().starts_with("Waiting for host approval"), "{key}: {reply}");
            assert_eq!(app.tools.store.raw(key).cloned(), before);
            assert_eq!(call(&mut app, "editor_settings_set", json!({"key": key, "value": value}))["setting"]["value"], value);
        }
        assert_eq!(app.tools.autosave_settings, autosave::Settings::new(true, 4, 9), "the timer follows");
        assert_eq!((stored(&app).get::<i64>("AutosaveInterval"), stored(&app).get::<String>("SaveProjectOnClose")), (Ok(4), Ok("Ask".into())));
    }

    #[test]
    fn the_conversation_of_the_coding_agent_is_read_in_pages() {
        let mut app = app("remote-agent-read");
        let idle = call(&mut app, "editor_coding_agent_read", json!({}));
        assert_eq!((&idle["items"], &idle["next"], &idle["pendingPermission"]), (&json!([]), &json!(0), &Value::Null));
        let mut peer = LifecyclePeer::attach(&mut app, None);
        lifecycle_prompt(&mut app, &peer);
        for _ in 0..3 {
            peer.enqueue(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "lifecycle-session",
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "a".repeat(1_500)}}}}));
        }
        app.agent.pump();
        let read = call(&mut app, "editor_coding_agent_read", json!({"since": 1, "limit": 1}));
        assert_eq!(read["items"][0]["index"], 1, "{read}");
        assert_eq!(read["items"][0]["text"].as_str().unwrap().chars().count(), 4_000);
        assert!(read["items"][0]["time"].as_str().unwrap().ends_with('Z'));
        assert_eq!(read["next"], 1, "the entry still grows");
        assert_eq!(call(&mut app, "editor_coding_agent_read", json!({"limit": 1}))["next"], 1);
        peer.finish(&mut app);
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "editor_coding_agent_read", "arguments": {}}});
        let reply = agent_rpc(&mut app, &mut crate::editor_agent::HostApproval::default(), &message).unwrap();
        assert_eq!(reply["result"]["isError"], true);
    }

    #[test]
    fn closing_can_give_up_the_changes_while_a_panel_that_holds_up_no_save_has_a_draft() {
        for panel in ["animation", "timeline", "parameters", "merge"] {
            let mut app = app_with_draft(panel);
            rename(&mut app, "Edited");
            let current = revision(&app);
            let ask = |action| Some(UnsavedState { action, dialog: crate::editor_shell::UnsavedDialog::new(None) });
            app.unsaved = ask(PendingAction::Request(json!({"op": "new"})));
            let arguments = answer(&mut app, "discard", json!({"expectedRevision": current}));
            assert_eq!(error(&mut app, "editor_dialog_answer", arguments)["code"], "draft_open", "{panel}");
            app.unsaved = ask(PendingAction::Close);
            let arguments = answer(&mut app, "discard", json!({"expectedRevision": current}));
            call(&mut app, "editor_dialog_answer", arguments);
            assert!(app.closing, "{panel}: {}", app.notice);
        }
    }

    #[test]
    fn a_refused_quit_gives_up_nothing_when_the_input_ends_later() {
        let mut app = app("remote-quit-consent");
        rename(&mut app, "Edited");
        app.select_node_draft(2);
        app.controller.set_draft_name("Typed".into());
        let discard = json!({"discardUnsaved": true, "expectedRevision": revision(&app)});
        assert_eq!(error(&mut app, "editor_quit", discard)["code"], "draft_open");
        app.controller.discard_draft();
        rename(&mut app, "Later work");
        let (sender, receiver) = std::sync::mpsc::channel();
        app.host_rx = Some(receiver);
        sender.send(HostMessage::StdinClosed).unwrap();
        let mut harness = crate::editor_test_support::Harness::new();
        harness.frame(Vec::new(), |ctx| {
            let effect = app.drain_host(ctx);
            assert!(!app.finish_close_requests(ctx, effect, false).issued);
        });
        assert!(app.close_blocked);
    }

    /// macOS shows its chooser on the thread of the window, which answers nobody until it has closed.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_file_chooser_of_the_system_is_named_and_the_window_goes_on_answering() {
        use crate::editor_windows::{open_chooser, PromptKind};
        let mut app = app("remote-dialog-system");
        app.windows.prompt_for_test(PromptKind::Open);
        let (close, closed) = std::sync::mpsc::channel::<()>();
        CTX.with(|ctx| open_chooser(ctx, (egui::Id::new("test"), PromptKind::Open), move || { let _ = closed.recv(); None }));
        let open = dialog(&mut app);
        assert_eq!((&open["kind"], &open["answers"]), (&json!("system"), &json!([])));
        let arguments = answer(&mut app, "cancel", json!({}));
        assert_eq!(error(&mut app, "editor_dialog_answer", arguments)["code"], "person_only");
        drop(close);
        let deadline = Instant::now() + Duration::from_secs(5);
        while dialog(&mut app)["kind"] == "system" {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(dialog(&mut app)["kind"], "path");
    }

    #[test]
    fn wrong_arguments_have_a_code_and_a_refusal_repeats_no_long_name() {
        let mut app = app("remote-codes");
        let long = "q".repeat(60);
        for (tool, arguments, code) in [
            ("editor_state", json!({"include": ["camera"]}), "invalid_argument"),
            ("editor_camera_set", json!({"zoom": "x"}), "invalid_argument"),
            ("editor_draft_resolve", json!({"panel": "all", "action": "apply", "expectedIdentity": "a"}), "invalid_argument"),
            ("editor_settings_set", json!({"key": long, "value": 1}), "invalid_argument"),
            ("editor_settings_set", json!({"key": "UIScale", "value": 1}), "invalid_argument"),
            ("editor_settings_set", json!({"key": "MCP.Port", "value": 1}), "person_only"),
            ("editor_shortcut_set", json!({"command": long, "shortcut": null}), "invalid_argument"),
            ("editor_tool_set", json!({"tool": long}), "invalid_argument"),
            ("editor_window_set", json!({"tool": long}), "invalid_argument"),
            ("editor_window_set", json!({"mode": "mesh"}), "invalid_argument"),
            ("editor_parameters_set", json!({"animation": long}), "not_found"),
            ("editor_workspace_apply", json!({"name": long}), "not_found"),
            ("editor_workspace_delete", json!({"name": long}), "not_found"),
            ("editor_recovery_restore", json!({"id": long}), "not_found"),
            ("editor_recovery_delete", json!({"id": long, "expectedIdentity": "a"}), "not_found"),
        ] {
            let refusal = error(&mut app, tool, arguments);
            assert_eq!(refusal["code"], code, "{tool}: {refusal}");
            assert!(!refusal.to_string().contains(&long[..49]), "{tool}: {refusal}");
        }
    }

    #[test]
    fn mesh_edits_outlive_an_apply_that_comes_while_the_deform_refresh_is_pending() {
        let mut app = app("remote-draft-busy");
        let made = |app: &mut EditorApp, request: Value| {
            let reply = app.controller.core_request(&request);
            assert_eq!(reply["succeeded"], true, "{request}: {reply}");
            reply["result"].clone()
        };
        let rig = made(&mut app, json!({"op": "node.create", "className": "DepthRigRoot", "name": "Rig"}))["created"][0]["uuid"].clone();
        let bone = made(&mut app, json!({"op": "node.create", "className": "DepthBone", "name": "Bone", "parents": [rig],
            "restHead": [0.0, 0.0, 0.0], "restTail": [0.0, 100.0, 0.0]}))["created"][0]["uuid"].clone();
        // More vertices than one step of the refresh takes.
        let axis: Vec<f64> = (0..256).map(f64::from).collect();
        for index in 0..5 {
            let grid = made(&mut app, json!({"op": "node.create", "className": "GridDeformer",
                "name": format!("Grid {index}")}))["created"][0]["uuid"].clone();
            made(&mut app, json!({"op": "deformer.define_grid", "nodes": [grid], "axisX": axis, "axisY": axis}));
            made(&mut app, json!({"op": "rig.add_source", "root": rig, "target": grid, "bone": bone}));
        }
        call(&mut app, "editor_window_set", json!({"mode": "mesh", "target": 2}));
        app.mesh_tools.flip(false);
        made(&mut app, json!({"op": "binding.set_trs", "parameter": 10, "nodes": [bone], "key": [1, 0], "translation": [4.0, 0.0]}));
        assert_eq!(app.controller.snapshot()["deformPending"], true);
        let draft = draft_of(&mut app, "meshEdit");
        assert_eq!(error(&mut app, "editor_draft_resolve", resolve(&draft, "apply"))["code"], "busy");
        assert_eq!(draft_of(&mut app, "meshEdit"), draft);
        while drive_deform(&mut app.controller) {}
        call(&mut app, "editor_draft_resolve", resolve(&draft, "apply"));
        assert_eq!(dirty_panels(&mut app), [""; 0]);
    }

    #[test]
    fn a_call_whose_client_left_before_its_turn_changes_nothing() {
        use std::io::Write;
        let mut app = app("remote-gone");
        let settings = McpSettings { enabled: true, port: 0, auth: false, ..Default::default() };
        let host = test_host(&settings, None).unwrap();
        let address = host.url().trim_start_matches("http://").trim_end_matches("/mcp").to_owned();
        app.mcp_server = Some(host);
        let before = document(&app);
        let call = |name: &str| {
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "node_rename", "arguments": {"id": 2, "name": name}}}).to_string();
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()).unwrap();
            woken();
            stream
        };
        drop(call("Gone"));
        // The listener looks for clients that left a few times each second.
        std::thread::sleep(Duration::from_secs(1));
        CTX.with(|ctx| app.serve_mcp(ctx));
        assert_eq!(document(&app), before);
        let _stays = call("Stays");
        CTX.with(|ctx| app.serve_mcp(ctx));
        assert_ne!(document(&app), before);
    }

    #[test]
    fn a_project_that_a_client_opens_or_saves_comes_first_in_the_recent_ones() {
        let mut app = app("remote-recents");
        let dir = temp_dir("remote-recents-files");
        let [first, second] = ["first.inx", "second.inx"].map(|name| dir.join(name).to_str().unwrap().to_owned());
        let recent = |app: &mut EditorApp| state(app)["recentProjects"][0]["path"].clone();
        for path in [&first, &second] {
            call(&mut app, "save", json!({"path": path}));
            assert_eq!(recent(&mut app), json!(path));
        }
        call(&mut app, "open", json!({"path": first}));
        assert_eq!(recent(&mut app), json!(first));
    }
