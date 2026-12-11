use super::*;
fn app() -> App {
    let mut a = crate::ui::app();
    a.world_mut().insert_resource(Viewport::new(1200., 800.));
    a.update();
    a
}
fn row(s: &str, id: &str, label: &str) -> ArtifactSummary {
    ArtifactSummary {
        artifact_id: id.into(),
        session_id: s.into(),
        label: label.into(),
        presentation: None,
        byte_size: 4200,
        stored_at_utc: chrono::DateTime::parse_from_rfc3339("2026-11-26T20:00:00Z")
            .unwrap()
            .into(),
        root_artifact_id: None,
        supersedes_artifact_id: None,
    }
}
fn load(w: &mut World, rows: Vec<ArtifactSummary>) {
    activate(w);
    let command = take_commands(w).pop().unwrap();
    apply(
        w,
        Update {
            command,
            result: Ok(Response::Listed(rows)),
        },
    );
    sync(w);
}
fn trigger(w: &mut World, predicate: impl Fn(&Action) -> bool) {
    let id = w
        .resource::<State>()
        .unwrap()
        .actions
        .iter()
        .find(|(_, a)| predicate(a))
        .map(|(id, _)| *id)
        .unwrap();
    assert!(action(w, &HostIntent::Command(id)));
}
#[test]
fn artifacts_are_lazy_retained_and_registered_in_navigation() {
    let mut a = app();
    assert!(take_commands(a.world_mut()).is_empty());
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    assert_eq!(take_commands(a.world_mut()).len(), 1);
    crate::surfaces::select(a.world_mut(), SurfaceId::Chat);
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    assert!(take_commands(a.world_mut()).is_empty());
}
#[test]
fn stale_list_cannot_replace_latest_query_or_remounted_library() {
    let mut a = app();
    activate(a.world_mut());
    let old = take_commands(a.world_mut()).pop().unwrap();
    request(a.world_mut().resource_mut::<State>().unwrap(), "");
    let new = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command: old.clone(),
            result: Ok(Response::Listed(vec![row("s", "old", "Old")])),
        },
    );
    assert!(
        a.world().resource::<State>().unwrap().libraries[""]
            .recent
            .is_empty()
    );
    apply(
        a.world_mut(),
        Update {
            command: new,
            result: Ok(Response::Listed(vec![row("s", "new", "New")])),
        },
    );
    assert_eq!(
        a.world().resource::<State>().unwrap().libraries[""].recent[0].artifact_id,
        "new"
    );
    let root = crate::surfaces::root(a.world(), SurfaceId::Artifacts).unwrap();
    for c in children_of(a.world(), root) {
        despawn(a.world_mut(), c);
    }
    mount(a.world_mut(), root);
    activate(a.world_mut());
    apply(
        a.world_mut(),
        Update {
            command: old,
            result: Err("stale failure".into()),
        },
    );
    assert!(
        a.world().resource::<State>().unwrap().libraries[""]
            .error
            .is_none()
    );
}
#[test]
fn search_retains_input_focus_and_filters_across_chats() {
    let mut a = app();
    trigger(a.world_mut(), |v| matches!(v, Action::Search));
    load(
        a.world_mut(),
        vec![
            row("one", "a", "Design notes"),
            row("two", "b", "Demo dashboard"),
        ],
    );
    let input = a.world().resource::<State>().unwrap().search;
    a.world_mut().resource_mut::<Focus>().unwrap().entity = Some(input);
    replace_field_text(a.world_mut(), input, "dashboard");
    sync(a.world_mut());
    assert_eq!(a.world().resource::<Focus>().unwrap().entity, Some(input));
    let s = a.world().resource::<State>().unwrap();
    assert_eq!(
        s.actions
            .values()
            .filter(|v| matches!(v, Action::Select(..)))
            .count(),
        1
    );
    trigger(a.world_mut(), |v| matches!(v, Action::Search));
    sync(a.world_mut());
    assert_eq!(a.world().get::<Label>(input).unwrap().text, "");
}
#[test]
fn selection_uses_session_and_artifact_identity_and_refresh_preserves_it() {
    let mut a = app();
    load(
        a.world_mut(),
        vec![row("one", "same", "One"), row("two", "same", "Two")],
    );
    trigger(
        a.world_mut(),
        |v| matches!(v,Action::Select(s,_) if s=="two"),
    );
    sync(a.world_mut());
    assert_eq!(
        a.world()
            .resource::<State>()
            .unwrap()
            .selected
            .as_ref()
            .unwrap()
            .summary
            .label,
        "Two"
    );
    refresh_all(a.world_mut());
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Ok(Response::Listed(vec![row("two", "same", "Updated")])),
        },
    );
    assert_eq!(
        a.world()
            .resource::<State>()
            .unwrap()
            .selected
            .as_ref()
            .unwrap()
            .summary
            .label,
        "Updated"
    );
}
#[test]
fn errors_preserve_loaded_rows_and_retry_is_explicit() {
    let mut a = app();
    load(a.world_mut(), vec![row("s", "a", "Saved")]);
    trigger(a.world_mut(), |v| matches!(v, Action::Refresh));
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Err("Offline".into()),
        },
    );
    sync(a.world_mut());
    let s = a.world().resource::<State>().unwrap();
    assert_eq!(s.libraries[""].recent.len(), 1);
    assert!(s.libraries[""].error.is_some());
    assert!(take_commands(a.world_mut()).is_empty());
}
#[test]
fn export_is_single_flight_and_reports_cancel_or_failure() {
    let mut a = app();
    load(a.world_mut(), vec![row("s", "a", "Saved")]);
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    sync(a.world_mut());
    trigger(a.world_mut(), |v| matches!(v, Action::Export));
    trigger(a.world_mut(), |v| matches!(v, Action::Export));
    let mut commands = take_commands(a.world_mut());
    assert_eq!(commands.len(), 1);
    assert!(a.world().resource::<State>().unwrap().exporting.is_some());
    apply(
        a.world_mut(),
        Update {
            command: commands.pop().unwrap(),
            result: Ok(Response::Exported(false)),
        },
    );
    assert!(a.world().resource::<State>().unwrap().exporting.is_none());
    assert!(
        a.world()
            .resource::<State>()
            .unwrap()
            .notice
            .contains("cancelled")
    );
    trigger(a.world_mut(), |v| matches!(v, Action::Export));
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Err("Disk full".into()),
        },
    );
    assert!(
        a.world()
            .resource::<State>()
            .unwrap()
            .notice
            .contains("Disk full")
    );
}
#[test]
fn preview_remains_open_in_library_and_retires_on_surface_exit() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Ok(Response::Listed(vec![row("s", "a", "Saved")])),
        },
    );
    sync(a.world_mut());
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    sync(a.world_mut());
    crate::artifact_preview::tick(a.world_mut());
    assert!(crate::artifact_preview::inline_snapshot(a.world()).is_some());
    assert!(a.world().entities_with::<Modal>().is_empty());
    crate::surfaces::select(a.world_mut(), SurfaceId::Chat);
    crate::artifact_preview::tick(a.world_mut());
    assert!(a.world().entities_with::<Modal>().is_empty());
    assert!(crate::artifact_preview::inline_snapshot(a.world()).is_none());
}
#[test]
fn safe_export_filename_never_contains_path_components() {
    assert_eq!(filename(""), "artifact.html");
    let name = filename("../../a\\b:<script>\n");
    assert!(!name.contains('/'));
    assert!(!name.contains('\\'));
    assert!(!name.contains('\n'));
    assert!(name.ends_with(".html"));
}
#[test]
fn source_chat_opens_selected_conversation_not_current_chat() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Ok(Response::Listed(vec![row("source-chat", "a", "Saved")])),
        },
    );
    sync(a.world_mut());
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    sync(a.world_mut());
    trigger(a.world_mut(), |v| matches!(v, Action::Source));
    assert_eq!(crate::surfaces::active(a.world()), SurfaceId::Chat);
}
#[test]
fn each_artifact_has_its_own_menu_without_being_selected() {
    use crate::menus::tests::{labels, middle, pick, right_click};
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    let command = take_commands(a.world_mut()).pop().unwrap();
    let rows = vec![row("one", "a", "First"), row("two", "b", "Second")];
    apply(
        a.world_mut(),
        Update {
            command,
            result: Ok(Response::Listed(rows)),
        },
    );
    for _ in 0..4 {
        a.update();
    }
    let list = a.world().resource::<State>().unwrap().list;
    let second = children_of(a.world(), list)[1];
    let at = middle(a.world(), second);
    right_click(&mut a, at);
    assert_eq!(
        labels(a.world()),
        ["Open", "Open source chat", "Save a copy…"]
    );
    // A refresh that lands meanwhile leaves the menu up.
    a.world_mut().resource_mut::<State>().unwrap().dirty = true;
    a.update();
    pick(&mut a, "Open");
    let key = Some(("two".into(), "b".into()));
    assert_eq!(
        a.world()
            .resource::<State>()
            .unwrap()
            .selected
            .as_ref()
            .map(OwnedArtifact::key),
        key
    );
    for _ in 0..4 {
        a.update();
    }
    let first = children_of(a.world(), list)[0];
    let at = middle(a.world(), first);
    right_click(&mut a, at);
    pick(&mut a, "Open source chat");
    assert_eq!(crate::surfaces::active(a.world()), SurfaceId::Chat);
    // Only the row it was opened on is exported, whatever is selected.
    save_copy(
        a.world_mut(),
        OwnedArtifact {
            owner: String::new(),
            summary: row("one", "a", "First"),
        },
    );
    let sent = take_commands(a.world_mut()).pop().unwrap();
    assert!(matches!(sent.kind, Kind::Export(r) if r.artifact_id == "a"));
}
#[test]
#[ignore = "manual GPU visual evidence"]
fn export_library_visuals() {
    let TwoWorkshops {
        app: mut a,
        _dir,
        chat: _chat,
        studio: _studio,
        laptop: _laptop,
    } = two_workshops();
    for command in take_commands(a.world_mut()) {
        let result = if command.owner() == "a" {
            Ok(Response::Listed(vec![
                row("same-chat", "dashboard", "Workshop pulse"),
                row("ses_two", "diagram", "Native renderer architecture"),
                row(
                    "ses_three",
                    "long",
                    "A longer artifact title with lots of useful context and more words",
                ),
            ]))
        } else {
            Err("Fixture offline".into())
        };
        apply(a.world_mut(), Update { command, result });
    }
    sync(a.world_mut());
    trigger(
        a.world_mut(),
        |v| matches!(v,Action::Select(_,id) if id=="dashboard"),
    );
    let engine: std::sync::Arc<dyn TextEngine> =
        std::sync::Arc::new(rndr_render::ParleyText::new());
    a.world_mut().insert_resource(engine);
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (name, width, dark, collapsed) in [
        ("wide-dark", 1200, true, false),
        ("narrow-dark", 760, true, false),
        ("wide-light", 1200, false, false),
        ("focused-dark", 1200, true, true),
        ("focused-narrow", 640, true, true),
    ] {
        if crate::sidebars::open(a.world(), SurfaceId::Artifacts) == collapsed {
            crate::sidebars::toggle(a.world_mut());
        }
        a.world_mut()
            .insert_resource(Viewport::new(width as f32, 800.));
        publish_system_appearance(
            a.world_mut(),
            SystemAppearance {
                dark: Some(dark),
                ..Default::default()
            },
        );
        for _ in 0..12 {
            a.update();
        }
        let (_, frame) = rndr_paint::frame_with_snapshot_frame(&mut a, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, 800, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/artifacts-{name}.png"),
            &frame.rgba,
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
    a.world_mut().insert_resource(Viewport::new(1200., 800.));
    if !crate::sidebars::open(a.world(), SurfaceId::Artifacts) {
        crate::sidebars::toggle(a.world_mut());
    }
    for _ in 0..12 {
        a.update();
    }
    let list = a.world().resource::<State>().unwrap().list;
    let row = children_of(a.world(), list)[1];
    let row_point = crate::menus::tests::middle(a.world(), row);
    crate::menus::tests::right_click(&mut a, row_point);

    a.update();
    std::thread::sleep(std::time::Duration::from_millis(400));
    crate::ui::visual_tests::render_dark(&mut a, "artifact-menu");
    crate::menus::tests::pick(&mut a, "Open");
    let warning = at(a.world(), &Action::Warning).unwrap();
    request_focus(a.world_mut(), warning);
    enter_focused(&mut a);
    crate::ui::visual_tests::render_dark(&mut a, "artifacts-workshop-availability");
    for (name, error) in [
        ("empty", None),
        (
            "error",
            Some("Could not reach the workshop. Check its connection and try again.".to_owned()),
        ),
    ] {
        let state = a.world_mut().resource_mut::<State>().unwrap();
        let library = state.libraries.get_mut("a").unwrap();
        library.recent.clear();
        state.scope = Some("a".into());
        state.selected = None;
        library.error = error;
        library.loading = None;
        state.dirty = true;
        a.world_mut().insert_resource(Viewport::new(1000., 800.));
        for _ in 0..8 {
            a.update();
        }
        let (_, frame) = rndr_paint::frame_with_snapshot_frame(&mut a, |world, frame| {
            exporter
                .render_frame(Some(world), frame, 1000, 800, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/artifacts-{name}.png"),
            &frame.rgba,
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
#[test]
fn keyboard_selection_keeps_focus_on_equivalent_artifact_row() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    load(a.world_mut(), vec![row("s", "a", "Saved")]);
    let root = a
        .world()
        .query::<ActionTarget>()
        .iter()
        .find(|(_, a)| matches!(&a.0, Action::Select(..)))
        .map(|(e, _)| *e)
        .unwrap();
    assert!(request_focus(a.world_mut(), root));
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    sync(a.world_mut());
    let focused = a.world().resource::<Focus>().unwrap().entity.unwrap();
    assert!(a.world().is_alive(focused));
    assert!(
        matches!(&a.world().get::<ActionTarget>(focused).unwrap().0,Action::Select(s,id) if s=="s"&&id=="a")
    );
}
#[test]
fn ime_preedit_prevents_closing_search() {
    let mut a = app();
    trigger(a.world_mut(), |v| matches!(v, Action::Search));
    let input = a.world().resource::<State>().unwrap().search;
    a.world_mut().insert(
        input,
        ImePreview {
            text: "あ".into(),
            cursor: None,
        },
    );
    trigger(a.world_mut(), |v| matches!(v, Action::Search));
    assert!(a.world().has::<ImePreview>(input));
    assert!(!a.world().has::<Hidden>(input));
}
#[test]
fn preview_survives_resize_and_does_not_lose_its_anchor() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Ok(Response::Listed(vec![row("s", "a", "Saved")])),
        },
    );
    sync(a.world_mut());
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    sync(a.world_mut());
    a.world_mut().insert_resource(Viewport::new(760., 800.));
    for _ in 0..6 {
        a.update();
    }
    assert!(crate::artifact_preview::inline_snapshot(a.world()).is_some());
    assert!(a.world().entities_with::<Modal>().is_empty());
}
fn http_fixture(response: String) -> (MedousaClient, std::thread::JoinHandle<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        loop {
            let mut buf = [0; 1024];
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buf[..n]);
            if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                let size = String::from_utf8_lossy(&bytes[..end])
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + size {
                    break;
                }
            }
        }
        let _ = stream.write_all(response.as_bytes());
        String::from_utf8(bytes).unwrap()
    });
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        "Bearer fixture-artifacts".parse().unwrap(),
    );
    let http = reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .unwrap();
    (
        MedousaClient::with_transport(
            std::sync::Arc::new(medousa_sdk::HttpTransport::with_client(http)),
            origin,
        ),
        task,
    )
}
fn json_response(v: serde_json::Value) -> String {
    let body = v.to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
#[tokio::test]
async fn library_requests_authenticated_bounded_workshop_wide_metadata() {
    let (client, server) = http_fixture(json_response(
        serde_json::json!({"artifacts":[row("other-chat","id","Diagram")]}),
    ));
    let update = execute(
        &client,
        Command {
            serial: 1,
            owner: String::new(),
            route: 0,
            kind: Kind::List("Diagram".into()),
        },
    )
    .await;
    assert!(
        matches!(update.result,Ok(Response::Listed(rows)) if rows.len()==1 && rows[0].session_id=="other-chat")
    );
    let request = server.join().unwrap();
    assert!(request.starts_with("POST /v1/runtime/artifact/list-ui HTTP/1.1"));
    assert!(
        request
            .to_lowercase()
            .contains("authorization: bearer fixture-artifacts")
    );
    let body: serde_json::Value =
        serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body["limit"], 500);
    assert_eq!(body["query"], "Diagram");
    assert!(body.get("session_id").is_none());
}
#[tokio::test]
async fn library_rejects_oversized_and_invalid_transport_responses() {
    for response in [
        "HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n".into(),
        json_response(serde_json::json!({"artifacts":"wrong type"})),
    ] {
        let (client, server) = http_fixture(response);
        assert!(
            execute(
                &client,
                Command {
                    serial: 1,
                    owner: String::new(),
                    route: 0,
                    kind: Kind::List("".into())
                }
            )
            .await
            .result
            .is_err()
        );
        server.join().unwrap();
    }
}
#[tokio::test]
async fn export_fetch_uses_original_chat_and_validates_exact_html_identity() {
    for id in ["correct", "different"] {
        let html = "<!doctype html><p>Saved café 🌱</p>";
        let (client, server) = http_fixture(json_response(
            serde_json::json!({"artifact_id":id,"label":"Demo","body":html,"byte_size":html.len(),"mime":"text/html"}),
        ));
        let sid = crate::routing::qualify("authority-b", "original-chat");
        let result = crate::artifact_preview::fetch_html(&client, &sid, "correct").await;
        if id == "correct" {
            assert_eq!(result.unwrap(), html);
        } else {
            assert!(result.is_err());
        }
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/runtime/artifact/fetch "));
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["session_id"], "original-chat");
        assert_eq!(body["artifact_id"], "correct");
    }
}
#[tokio::test]
async fn device_html_save_preserves_exact_bytes_and_reports_unwritable_destination() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("artifact.html");
    let html = "<!doctype html><p>café 🌱</p>\n";
    write_device_html(path.clone(), html.into()).await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), html.as_bytes());
    assert!(
        write_device_html(dir.path().join("missing/artifact.html"), html.into())
            .await
            .is_err()
    );
}
#[test]
fn hidden_chat_history_update_does_not_close_library_preview() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Ok(Response::Listed(vec![row("artifact-chat", "a", "Saved")])),
        },
    );
    sync(a.world_mut());
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    sync(a.world_mut());
    a.world_mut()
        .resource_mut::<crate::ui::Model>()
        .unwrap()
        .chat
        .hydrate("background-chat".into(), "owner".into(), vec![], None)
        .unwrap();
    crate::artifact_preview::tick(a.world_mut());
    assert!(crate::artifact_preview::inline_snapshot(a.world()).is_some());
    assert!(a.world().entities_with::<Modal>().is_empty());
    let dir = tempfile::tempdir().unwrap();
    let _channels =
        crate::workshops::install_fixture(a.world_mut(), dir.path().join("sources.json"), &[]);
    crate::surfaces::select(a.world_mut(), SurfaceId::Chat);
    crate::auxiliary::dispatch(a.world_mut());
    assert!(a.world().entities_with::<Modal>().is_empty());
}

#[test]
fn automatic_inline_preview_retains_document_across_search_resize_refresh_and_export_notice() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    load(
        a.world_mut(),
        vec![row("s", "a", "Saved"), row("s", "b", "Other")],
    );
    trigger(
        a.world_mut(),
        |v| matches!(v, Action::Select(_, id) if id == "a"),
    );
    sync(a.world_mut());
    let first = crate::artifact_preview::inline_snapshot(a.world()).unwrap();
    assert!(a.world().entities_with::<Modal>().is_empty());
    crate::artifact_preview::drain_commands(a.world_mut());
    let search = a.world().resource::<State>().unwrap().search;
    replace_field_text(a.world_mut(), search, "Other");
    sync(a.world_mut());
    a.world_mut().insert_resource(Viewport::new(760., 800.));
    for _ in 0..8 {
        a.update();
    }
    request(a.world_mut().resource_mut::<State>().unwrap(), "");
    let command = take_commands(a.world_mut()).pop().unwrap();
    apply(
        a.world_mut(),
        Update {
            command,
            result: Ok(Response::Listed(vec![
                row("s", "a", "Saved"),
                row("s", "b", "Other"),
            ])),
        },
    );
    sync(a.world_mut());
    let state = a.world_mut().resource_mut::<State>().unwrap();
    state.notice = "HTML saved to this device.".into();
    state.dirty = true;
    sync(a.world_mut());
    assert_eq!(
        crate::artifact_preview::inline_snapshot(a.world()),
        Some(first)
    );
    assert!(crate::artifact_preview::drain_commands(a.world_mut()).is_empty());
    for _ in 0..4 {
        a.update();
    }
    let viewport = a.world().resource::<State>().unwrap().viewport.unwrap();
    let rect = a.world().get::<Rect>(viewport).unwrap();
    assert!(rect.x > 300. && rect.y < 160. && rect.h > 600., "{rect:?}");
    assert!(
        rect.x + rect.w <= 760. && rect.y + rect.h <= 800.,
        "{rect:?}"
    );
    assert!(
        !a.world()
            .has::<Scroll>(a.world().resource::<State>().unwrap().detail)
    );
    trigger(a.world_mut(), |v| matches!(v, Action::Preview));
    sync(a.world_mut());
    let reloaded = crate::artifact_preview::inline_snapshot(a.world()).unwrap();
    assert_ne!(reloaded, first);
    crate::surfaces::select(a.world_mut(), SurfaceId::Chat);
    crate::artifact_preview::tick(a.world_mut());
    assert!(crate::artifact_preview::inline_snapshot(a.world()).is_none());
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    sync(a.world_mut());
    assert!(crate::artifact_preview::inline_snapshot(a.world()).is_some());
}

#[test]
fn compact_toolbar_reserves_document_space_and_keeps_actions_reachable() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    load(
        a.world_mut(),
        vec![row(
            "s",
            "a",
            "A deliberately long artifact title that must truncate instead of crowding the toolbar actions",
        )],
    );
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    for width in [1200., 760., 640.] {
        a.world_mut().insert_resource(Viewport::new(width, 800.));
        for _ in 0..12 {
            a.update();
        }
        let w = a.world();
        let s = w.resource::<State>().unwrap();
        let rect = w.get::<Rect>(s.viewport.unwrap()).unwrap();
        assert!(
            rect.y <= 56. && rect.y + rect.h >= 800. - 2. * crate::ui::chrome::FRAME_MARGIN,
            "{width}: {rect:?}"
        );
        let host = crate::ui::chrome::artifact_toolbar_host(w).unwrap();
        assert_eq!(children_of(w, host).len(), 1);
        let toolbar = children_of(w, host)[0];
        assert!(w.has::<WindowDrag>(toolbar));
        let mut last_right = 0.;
        for action in [Action::Preview, Action::Source, Action::Export] {
            let (entity, _) = w
                .query::<ActionTarget>()
                .iter()
                .find(|(_, target)| same_action(&target.0, &action))
                .map(|(e, t)| (*e, t))
                .unwrap();
            let r = w.get::<Rect>(entity).unwrap();
            assert!(r.w >= 32. && r.h >= 32., "{r:?}");
            assert!(
                r.x >= last_right && r.x + r.w <= width && r.y + r.h <= 48.,
                "{width}: {r:?}"
            );
            last_right = r.x + r.w;
        }
    }
}

#[test]
fn document_toolbar_is_retained_without_duplicate_rows_and_follows_surface_visibility() {
    let mut a = app();
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    load(a.world_mut(), vec![row("s", "a", "Document")]);
    trigger(a.world_mut(), |v| matches!(v, Action::Select(..)));
    for _ in 0..3 {
        a.world_mut().resource_mut::<State>().unwrap().dirty = true;
        a.update();
        let w = a.world();
        let host = crate::ui::chrome::artifact_toolbar_host(w).unwrap();
        assert_eq!(children_of(w, host).len(), 1);
        assert!(!w.has::<Hidden>(host));
    }
    crate::surfaces::select(a.world_mut(), SurfaceId::Chat);
    a.update();
    let host = crate::ui::chrome::artifact_toolbar_host(a.world()).unwrap();
    assert!(a.world().has::<Hidden>(host));
    crate::surfaces::select(a.world_mut(), SurfaceId::Artifacts);
    crate::sidebars::toggle(a.world_mut());
    a.world_mut().insert_resource(Viewport::new(640., 800.));
    for _ in 0..12 {
        a.update();
    }
    let w = a.world();
    assert!(!w.has::<Hidden>(host));
    assert_eq!(children_of(w, host).len(), 1);
    let s = w.resource::<State>().unwrap();
    let viewport = w.get::<Rect>(s.viewport.unwrap()).unwrap();
    assert!(
        viewport.y <= 56. && viewport.y + viewport.h >= 800. - 2. * crate::ui::chrome::FRAME_MARGIN,
        "{viewport:?}"
    );
}

struct TwoWorkshops {
    app: App,
    _dir: tempfile::TempDir,
    chat: Vec<tokio::sync::mpsc::UnboundedReceiver<crate::backend::Request>>,
    studio: tokio::sync::mpsc::UnboundedReceiver<crate::auxiliary::Command>,
    laptop: tokio::sync::mpsc::UnboundedReceiver<crate::auxiliary::Command>,
}
fn two_workshops() -> TwoWorkshops {
    let mut app = app();
    let dir = tempfile::tempdir().unwrap();
    let w = app.world_mut();
    let chat = workshops::install_fixture(
        w,
        dir.path().join("sources.json"),
        &[("a", "Studio"), ("b", "Laptop")],
    );
    let studio = workshops::attach_browse_fixture(w, "a", 100);
    let laptop = workshops::attach_browse_fixture(w, "b", 200);
    for (index, (owner, title)) in [("a", "Budget"), ("b", "Field work")]
        .into_iter()
        .enumerate()
    {
        workshops::receive(
            w,
            &crate::backend::Reply {
                generation: u64::MAX - index as u64,
                update: crate::backend::Update::SessionsPage {
                    query: String::new(),
                    rows: vec![(crate::routing::qualify(owner, "same-chat"), title.into())],
                    summaries: vec![],
                    cursor: None,
                    append: false,
                },
            },
        );
    }
    crate::surfaces::select(w, SurfaceId::Artifacts);
    TwoWorkshops {
        app,
        _dir: dir,
        chat,
        studio,
        laptop,
    }
}
fn receive_library(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::auxiliary::Command>,
) -> Command {
    match rx.blocking_recv().unwrap() {
        crate::auxiliary::Command::Library(c) => c,
        _ => panic!("expected artifact library command"),
    }
}
fn listed(w: &mut World, command: Command, rows: Vec<ArtifactSummary>) {
    apply(
        w,
        Update {
            command,
            result: Ok(Response::Listed(rows)),
        },
    );
    sync(w);
}
fn enter_focused(a: &mut App) {
    a.world_mut().resource_mut::<Input>().unwrap().keys =
        vec![KeyEvent::named(NamedKey::Enter, Modifiers::default())];
    a.update();
}

#[test]
fn all_workshops_fans_out_and_duplicate_local_ids_keep_exact_actions_when_filtered() {
    let TwoWorkshops {
        mut app,
        _dir,
        mut chat,
        mut studio,
        mut laptop,
    } = two_workshops();
    crate::auxiliary::dispatch(app.world_mut());
    let a = receive_library(&mut studio);
    let b = receive_library(&mut laptop);
    assert_eq!((a.owner(), b.owner()), ("a", "b"));
    let mut latest = row("same-chat", "same-id", "Report");
    latest.stored_at_utc += chrono::Duration::seconds(1);
    listed(app.world_mut(), b, vec![latest]);
    listed(
        app.world_mut(),
        a,
        vec![row("same-chat", "same-id", "Report")],
    );
    let s = app.world().resource::<State>().unwrap();
    let rows = visible_rows(s);
    assert_eq!(
        rows.iter().map(|r| r.owner.as_str()).collect::<Vec<_>>(),
        ["b", "a"]
    );
    assert_eq!(context(s, &rows[0]), "Field work · Laptop");
    assert_eq!(context(s, &rows[1]), "Budget · Studio");
    let b_key = crate::routing::qualify("b", "same-chat");
    trigger(
        app.world_mut(),
        |v| matches!(v, Action::Select(handle, _) if *handle == b_key),
    );
    sync(app.world_mut());
    crate::auxiliary::dispatch(app.world_mut());
    if crate::artifact_preview::supported() {
        match laptop.blocking_recv().unwrap() {
            crate::auxiliary::Command::Artifact(c) => {
                assert_eq!((c.session, c.id), (b_key.clone(), "same-id".into()))
            }
            _ => panic!("expected preview on Laptop"),
        }
    }
    let preview = crate::artifact_preview::inline_snapshot(app.world()).unwrap();
    app.update();
    let scope = at(app.world(), &Action::Scope).unwrap();
    request_focus(app.world_mut(), scope);
    enter_focused(&mut app);
    crate::menus::tests::pick(&mut app, "Studio");
    assert_eq!(
        app.world().resource::<State>().unwrap().scope.as_deref(),
        Some("a")
    );
    assert_eq!(
        crate::artifact_preview::inline_snapshot(app.world()),
        Some(preview)
    );
    workshops::rename_browse_fixture(app.world_mut(), "b", "Road kit");
    trigger(app.world_mut(), |v| matches!(v, Action::Search));
    let search = app.world().resource::<State>().unwrap().search;
    replace_field_text(app.world_mut(), search, "BUDGET");
    sync(app.world_mut());
    assert_eq!(
        visible_rows(app.world().resource::<State>().unwrap())[0].owner,
        "a"
    );
    replace_field_text(app.world_mut(), search, "road kit");
    sync(app.world_mut());
    assert!(visible_rows(app.world().resource::<State>().unwrap()).is_empty());
    enter_focused(&mut app);
    let list_a = receive_library(&mut studio);
    assert!(matches!(list_a.kind, Kind::List(ref q) if q == "road kit"));
    assert!(laptop.try_recv().is_err());
    trigger(app.world_mut(), |v| matches!(v, Action::Export));
    crate::auxiliary::dispatch(app.world_mut());
    let save = receive_library(&mut laptop);
    assert_eq!(save.owner(), "b");
    assert!(
        matches!(save.kind, Kind::Export(ref r) if r.session_id == "same-chat" && r.artifact_id == "same-id")
    );
    trigger(app.world_mut(), |v| matches!(v, Action::Source));
    assert_eq!(crate::surfaces::active(app.world()), SurfaceId::Chat);
    let mut read = false;
    while let Ok(command) = chat[1].try_recv() {
        read |= matches!(command.command, crate::backend::Command::Open(ref session) if session == "same-chat" || session == &b_key);
    }
    assert!(read);
}

#[test]
fn partial_results_retry_and_ignore_superseded_or_reconnected_replies() {
    let TwoWorkshops {
        mut app,
        _dir,
        chat: _chat,
        studio: _studio,
        laptop: _laptop,
    } = two_workshops();
    let mut requests = take_commands(app.world_mut());
    requests.sort_by_key(|c| c.owner.clone());
    let b = requests.pop().unwrap();
    listed(
        app.world_mut(),
        requests.pop().unwrap(),
        vec![row("a-chat", "a-id", "Healthy")],
    );
    apply(
        app.world_mut(),
        Update {
            command: b.clone(),
            result: Err("Fixture offline".into()),
        },
    );
    app.update();
    let warning = at(app.world(), &Action::Warning).unwrap();
    request_focus(app.world_mut(), warning);
    enter_focused(&mut app);
    assert!(
        crate::menus::tests::labels(app.world())
            .iter()
            .any(|l| l.contains("Laptop") && l.contains("Fixture offline"))
    );
    assert_eq!(
        visible_rows(app.world().resource::<State>().unwrap()).len(),
        1
    );
    // Select retry while routing through the normal dispatcher.
    // Keep each fixture channel alive so dispatch cannot mistake it for offline.
    crate::menus::tests::pick(&mut app, "Retry unavailable workshops");
    let s = app.world().resource::<State>().unwrap();
    assert!(s.libraries["a"].loading.is_none());
    let serial = s.libraries["b"].loading.unwrap();
    listed(app.world_mut(), b.clone(), vec![row("old", "old", "Stale")]);
    assert_eq!(
        app.world().resource::<State>().unwrap().libraries["b"].loading,
        Some(serial)
    );
    let _replacement = workshops::attach_browse_fixture(app.world_mut(), "b", 201);
    sync(app.world_mut());
    listed(
        app.world_mut(),
        Command { serial, ..b },
        vec![row("old", "old", "Old route")],
    );
    let recovered = take_commands(app.world_mut()).pop().unwrap();
    assert_eq!((recovered.owner(), recovered.route()), ("b", 201));
    listed(app.world_mut(), recovered, vec![]);
    let s = app.world().resource::<State>().unwrap();
    assert!(s.libraries["b"].recent.is_empty());
    assert!(missing(s).is_empty());
    assert_eq!(visible_rows(s)[0].summary.label, "Healthy");
}

#[test]
fn removed_browse_authority_recovers_all_and_reissues_search_without_redirecting_open_artifact() {
    let TwoWorkshops {
        mut app,
        _dir,
        mut chat,
        mut studio,
        laptop: _laptop,
    } = two_workshops();
    let w = app.world_mut();
    for command in take_commands(w) {
        let label = match command.owner() {
            "a" => "Studio report",
            "b" => "Laptop report",
            _ => unreachable!(),
        };
        listed(w, command, vec![row("same-chat", "same-id", label)]);
    }
    let original = crate::routing::qualify("b", "same-chat");
    trigger(
        w,
        |action| matches!(action, Action::Select(key, _) if *key == original),
    );
    sync(w);
    assert!(crate::artifact_preview::inline_snapshot(w).is_some());
    crate::artifact_preview::drain_commands(w);

    let search = w.resource::<State>().unwrap().search;
    replace_field_text(w, search, "report");
    set_scope(w, Some("b".into()));
    let [pending]: [Command; 1] = take_commands(w).try_into().unwrap();
    assert!(matches!(&pending.kind, Kind::List(q) if q == "report"));
    assert_eq!(pending.owner(), "b");

    workshops::rename_browse_fixture(w, "b", "Road kit");
    sync(w);
    assert_eq!(w.resource::<State>().unwrap().scope.as_deref(), Some("b"));
    assert!(workshops::browse_sources(w).iter().any(|source| {
        source.owner.as_deref() == Some("b") && source.label == "Road kit" && source.route.is_some()
    }));
    drop(chat.pop().unwrap());
    sync(w);
    let s = w.resource::<State>().unwrap();
    assert_eq!(s.scope.as_deref(), Some("b"));
    assert_eq!(missing(s), ["Road kit · Offline"]);
    assert_eq!(visible_rows(s)[0].summary.label, "Laptop report");
    assert!(take_commands(w).is_empty());

    // Remove the saved row while a freshly reconnected transport is still live.
    chat.push(workshops::recover_fixture(w, "b"));
    let mut laptop = workshops::attach_browse_fixture(w, "b", 201);
    sync(w);
    workshops::remove_browse_fixture(w, "b");
    sync(w);
    set_scope(w, Some("b".into())); // Callback from a scope menu opened before removal.
    let s = w.resource::<State>().unwrap();
    assert!(s.scope.is_none());
    assert_eq!(s.query, "report");
    let selected = s.selected.as_ref().unwrap();
    assert_eq!(selected.key(), (original.clone(), "same-id".into()));
    assert_eq!(selected.summary.label, "Laptop report");
    assert!(route(s, selected).is_none());
    assert!(crate::artifact_preview::inline_snapshot(w).is_none());
    assert!(crate::artifact_preview::drain_commands(w).is_empty());
    assert_eq!(artifact_labels(w), ["Studio report"]);
    for text in [
        "Road kit",
        "Connect this workshop to load the artifact preview.",
    ] {
        assert!(
            w.query::<Label>()
                .iter()
                .any(|(_, label)| label.text.contains(text))
        );
    }

    let inventory = w.resource::<workshops::Workshops>().unwrap();
    assert!(workshops::chat_available(w, "b")); // The old Chat transport remains intact.
    assert!(workshops::browse_auxiliary(inventory, "b").is_none());
    assert!(
        w.resource::<State>().unwrap().libraries["a"]
            .searching
            .is_some()
    );
    crate::auxiliary::dispatch(w);
    let recovered = receive_library(&mut studio);
    assert!(laptop.try_recv().is_err());
    assert_eq!((recovered.owner(), recovered.route()), ("a", 100));
    assert!(matches!(&recovered.kind, Kind::List(q) if q == "report"));
    listed(
        w,
        recovered,
        vec![row("older-chat", "older", "Older report")],
    );
    listed(
        w,
        pending,
        vec![row("same-chat", "ghost", "Retired report")],
    );
    assert_eq!(artifact_labels(w), ["Older report", "Studio report"]);

    trigger(w, |action| matches!(action, Action::Export));
    assert!(take_commands(w).is_empty());
    drop(chat.pop().unwrap());
    trigger(w, |action| matches!(action, Action::Source));
    assert_eq!(crate::ui::active_chat_session(w), Some(original));
    while let Ok(request) = chat[0].try_recv() {
        assert!(!matches!(request.command, crate::backend::Command::Open(_)));
    }
}

fn artifact_labels(w: &World) -> Vec<String> {
    visible_rows(w.resource::<State>().unwrap())
        .into_iter()
        .map(|row| row.summary.label)
        .collect()
}

#[test]
fn scoped_refresh_replaces_search_only_rows_and_merges_fresh_duplicate_metadata() {
    let TwoWorkshops {
        mut app,
        _dir,
        chat: _chat,
        studio: _studio,
        laptop: _laptop,
    } = two_workshops();
    let w = app.world_mut();
    for command in take_commands(w) {
        let rows = if command.owner() == "a" {
            vec![row("same-chat", "dup", "Recent report")]
        } else {
            vec![row("same-chat", "dup", "Laptop report")]
        };
        listed(w, command, rows);
    }
    let search = w.resource::<State>().unwrap().search;
    replace_field_text(w, search, "report");
    set_scope(w, Some("a".into()));
    let [initial]: [Command; 1] = take_commands(w).try_into().unwrap();
    listed(
        w,
        initial,
        vec![
            row("same-chat", "dup", "Cached duplicate report"),
            row("old-chat", "gone", "Deleted report"),
        ],
    );
    let cached = ["Deleted report", "Cached duplicate report"];
    assert_eq!(artifact_labels(w), cached);

    let refresh_pair = |w: &mut World| {
        refresh_all(w);
        let [recent, search]: [Command; 2] = take_commands(w).try_into().unwrap();
        assert_eq!((recent.owner(), search.owner()), ("a", "a"));
        assert!(matches!(&recent.kind, Kind::List(q) if q.is_empty()));
        assert!(matches!(&search.kind, Kind::List(q) if q == "report"));
        (recent, search)
    };
    let (recent, failed_search) = refresh_pair(w);
    assert_eq!(artifact_labels(w), cached);
    listed(
        w,
        recent,
        vec![row("same-chat", "dup", "Updated recent report")],
    );
    assert_eq!(
        artifact_labels(w),
        ["Deleted report", "Updated recent report"]
    );
    undelivered(w, failed_search);
    assert_eq!(
        artifact_labels(w),
        ["Deleted report", "Updated recent report"]
    );
    assert_eq!(missing(w.resource::<State>().unwrap()).len(), 1);

    let (stale_recent, stale_search) = refresh_pair(w);
    let (recent, search) = refresh_pair(w);
    assert_eq!(
        artifact_labels(w),
        ["Deleted report", "Updated recent report"]
    );
    // Search can arrive before recents. Its replacement is authoritative for
    // search-only entries, while recents still supply local matches.
    listed(
        w,
        search,
        vec![
            row("archive", "found", "Archive report"),
            row("same-chat", "dup", "Fresh search report"),
        ],
    );
    assert_eq!(
        artifact_labels(w),
        ["Archive report", "Fresh search report"]
    );
    listed(
        w,
        recent,
        vec![
            row("same-chat", "dup", "Fresh recent duplicate report"),
            row("recent", "new", "New recent report"),
        ],
    );
    listed(
        w,
        stale_recent,
        vec![row("same-chat", "dup", "Stale recent report")],
    );
    listed(
        w,
        stale_search,
        vec![row("old-chat", "gone", "Stale search report")],
    );
    assert_eq!(
        artifact_labels(w),
        ["Archive report", "New recent report", "Fresh search report"]
    );
    assert!(missing(w.resource::<State>().unwrap()).is_empty());

    set_scope(w, None);
    assert_eq!(
        artifact_labels(w),
        [
            "Archive report",
            "New recent report",
            "Fresh search report",
            "Laptop report",
        ]
    );
}
