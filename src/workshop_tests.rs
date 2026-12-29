//! In-process native UI tests. No saved credentials, daemon processes or live
//! pairing are read: the two authorities use independent command channels.
use super::*;
use crate::{routing::qualify, surfaces::SurfaceId, workshops};
fn boot() -> (
    App,
    tempfile::TempDir,
    Vec<tokio::sync::mpsc::UnboundedReceiver<Request>>,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app();
    let channels = workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("authority-a", "Studio"), ("authority-b", "Laptop")],
    );
    app.world_mut().insert_resource(Viewport::new(1280., 900.));
    app.update();
    for (i, owner) in ["authority-a", "authority-b"].into_iter().enumerate() {
        apply_reply(
            app.world_mut(),
            Reply {
                generation: u64::MAX - i as u64,
                update: Update::SessionsPage {
                    query: String::new(),
                    rows: vec![(qualify(owner, "s"), "Same title".into())],
                    summaries: vec![],
                    cursor: None,
                    append: false,
                },
            },
        );
    }
    chat_sidebar::expand_fixture_groups(app.world_mut());
    app.update();
    (app, dir, channels)
}
fn catalog(app: &mut App, index: u64, provider: &str) {
    apply_reply(
        app.world_mut(),
        Reply {
            generation: u64::MAX - index,
            update: Update::Defaults(Box::new(medousa_types::TuiDefaults {
                provider: Some(provider.into()),
                model: Some("fixture-model".into()),
                ..Default::default()
            })),
        },
    );
}

fn type_in_composer(app: &mut App, text: &str) {
    let editor = app.world().resource::<Ui>().unwrap().composer.editor;
    request_focus(app.world_mut(), editor);
    app.update();
    app.world_mut().resource_mut::<Input>().unwrap().keys = text
        .chars()
        .map(|ch| KeyEvent::character(ch, Modifiers::default()))
        .collect();
    app.update();
    assert_eq!(composer_draft(app.world()).0, text);
    app.update();
}

fn enter(app: &mut App) {
    let editor = app.world().resource::<Ui>().unwrap().composer.editor;
    request_focus(app.world_mut(), editor);
    app.world_mut().resource_mut::<Input>().unwrap().keys =
        vec![KeyEvent::named(NamedKey::Enter, Modifiers::default())];
    app.update();
}

fn mounted_button(world: &World, parent: Entity, id: u64) -> Entity {
    let action = format!("rndr-ui:{:?}", HostIntent::Command(id));
    children_of(world, parent)
        .into_iter()
        .find(|e| world.get::<Button>(*e).is_some_and(|b| b.action == action))
        .unwrap_or_else(|| panic!("missing mounted button {id}"))
}

fn send_button(app: &mut App) -> ActivationResult {
    let ui = *app.world().resource::<Ui>().unwrap();
    let button = mounted_button(app.world(), ui.controls, SEND);
    let result = try_activate(app.world_mut(), button);
    app.update();
    result
}

// Existing chats request collaboration metadata as their pane mounts.
fn drain_collaboration(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Request>, owner: &str) {
    while let Ok(request) = rx.try_recv() {
        assert!(matches!(
            request.command,
            Command::PeerCollaboration { .. } | Command::Collaboration { .. }
        ));
        assert_eq!(request.command.session_owner().as_deref(), Some(owner));
    }
}

fn expect_send(
    request: Request,
    generation: u64,
    owner: &str,
    raw: &str,
    prompt: &str,
    provider: &str,
) {
    assert_eq!(request.generation, generation);
    assert_eq!(request.command.session_owner().as_deref(), Some(owner));
    let Command::Send(wire) = request.command.into_wire(owner).unwrap() else {
        panic!("expected Send");
    };
    let expected = crate::chat::turn_request(raw, prompt, provider, "fixture-model");
    assert_eq!(
        serde_json::to_value(wire).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

fn admit(app: &mut App, generation: u64, prompt: &str) {
    assert_eq!(composer_draft(app.world()).0, prompt);
    apply_reply(
        app.world_mut(),
        Reply {
            generation,
            update: Update::Admitted("fixture-turn".into(), prompt.into()),
        },
    );
    assert_eq!(composer_draft(app.world()).0, "");
}

fn choose(app: &mut App, view: SurfaceId, source: u64) {
    crate::surfaces::select(app.world_mut(), SurfaceId::Settings);
    crate::settings::show_connection_fixture(app.world_mut());
    app.update();
    let index = match view {
        SurfaceId::Chat => 0,
        SurfaceId::Notes => 1,
        SurfaceId::Code => 2,
        SurfaceId::Create => 3,
        SurfaceId::Reviews => 4,
        SurfaceId::Calendar => 5,
        SurfaceId::Peers => 6,
        SurfaceId::Settings => 7,
        SurfaceId::Artifacts => 8,
        SurfaceId::Terminal => 9,
        SurfaceId::Data => 10,
        SurfaceId::Board => 11,
        SurfaceId::Workspace | SurfaceId::Bots | SurfaceId::Web | SurfaceId::Profile => {
            panic!("View does not have a global workshop binding")
        }
    };
    assert!(workshops::action(
        app.world_mut(),
        &HostIntent::Command(0x5753_4000 + index)
    ));
    assert!(workshops::action(
        app.world_mut(),
        &HostIntent::Command(0x5753_3000 + source)
    ));
    app.update();
}
#[test]
#[ignore = "Offscreen GPU quiet workshop acceptance"]
fn workshop_setup_visual_acceptance() {
    let (mut app, _dir, _channels) = boot();
    let engine: std::sync::Arc<dyn TextEngine> =
        std::sync::Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine);
    choose(&mut app, SurfaceId::Notes, 0);
    choose(&mut app, SurfaceId::Chat, 0);
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    let kb = qualify("authority-b", "s");
    conversations::open(app.world_mut(), Some(kb.clone()));
    let generation = app.world().resource::<Model>().unwrap().generation;
    apply_reply(
        app.world_mut(),
        Reply {
            generation,
            update: Update::History(
                kb,
                "authority-b".into(),
                vec![
                    serde_json::json!({"entry_id":"e","entry_seq":1,"role":"user","content":"This conversation belongs to Laptop. New chats are destined for Studio."}),
                ],
                None,
            ),
        },
    );
    std::fs::create_dir_all(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/verification-inputs/native"),
    )
    .unwrap();
    let mut exporter = rndr_render::Exporter::new().unwrap();
    for surface in [SurfaceId::Chat, SurfaceId::Notes] {
        crate::surfaces::select(app.world_mut(), surface);
        for _ in 0..4 {
            app.update();
        }
        let (_, frame) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, 1280, 900, 1.)
                .unwrap()
        });
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/verification-inputs/native/workshops-{}.png",
            if surface == SurfaceId::Notes {
                "notes"
            } else {
                "chat"
            }
        ));
        image::save_buffer(
            path,
            &frame.rgba,
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
#[test]
fn colliding_chat_ids_keep_owners_replies_actions_and_offline_recovery_separate() {
    let (mut app, _dir, mut channels) = boot();
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    let mut b = channels.pop().unwrap();
    let mut a = channels.pop().unwrap();
    catalog(&mut app, 0, "provider-a");
    let ka = qualify("authority-a", "s");
    let kb = qualify("authority-b", "s");
    assert_eq!(app.world().resource::<Model>().unwrap().sessions.len(), 2);
    let labels: Vec<_> = app
        .world()
        .entities_with::<Label>()
        .into_iter()
        .filter_map(|e| app.world().get::<Label>(e))
        .map(|l| l.text.clone())
        .collect();
    assert!(labels.iter().any(|s| s == "Studio"));
    assert!(labels.iter().any(|s| s == "Laptop"));
    conversations::open(app.world_mut(), Some(ka.clone()));
    let ga = app.world().resource::<Model>().unwrap().generation;
    assert!(matches!(a.try_recv().unwrap().command,Command::Open(s) if s==ka));
    assert!(b.try_recv().is_err());
    apply_reply(
        app.world_mut(),
        Reply {
            generation: ga,
            update: Update::History(ka.clone(), "authority-a".into(), vec![], None),
        },
    );
    app.world_mut().resource_mut::<Model>().unwrap().depth = 2;
    conversations::open(app.world_mut(), Some(kb.clone()));
    let gb = app.world().resource::<Model>().unwrap().generation;
    assert_ne!(ga, gb);
    assert!(matches!(b.try_recv().unwrap().command,Command::Open(s) if s==kb));
    apply_reply(
        app.world_mut(),
        Reply {
            generation: gb,
            update: Update::History(kb.clone(), "authority-b".into(), vec![], None),
        },
    );
    apply_reply(
        app.world_mut(),
        Reply {
            generation: ga,
            update: Update::Notice("A background notice".into()),
        },
    );
    assert_eq!(
        app.world().resource::<Model>().unwrap().chat.session(),
        Some(kb.as_str())
    );
    assert_ne!(
        app.world().resource::<Model>().unwrap().chat.status,
        "A background notice"
    );
    conversations::open(app.world_mut(), Some(ka.clone()));
    assert_eq!(app.world().resource::<Model>().unwrap().depth, 2);
    app.world_mut().resource_mut::<Model>().unwrap().depth = 1;
    app.update();
    runtimes::complete_fixture_refreshes(app.world_mut());
    type_in_composer(&mut app, "Send only to Studio");
    drain_collaboration(&mut a, "authority-a");
    drain_collaboration(&mut b, "authority-b");
    assert_eq!(send_button(&mut app), ActivationResult::Accepted);
    expect_send(
        a.try_recv().unwrap(),
        ga,
        "authority-a",
        "s",
        "Send only to Studio",
        "provider-a",
    );
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    admit(&mut app, ga, "Send only to Studio");
    apply_reply(
        app.world_mut(),
        Reply {
            generation: ga,
            update: Update::SettledHistory(
                ka,
                "authority-a".into(),
                vec![],
                "fixture-turn".into(),
                None,
            ),
        },
    );
    app.update();
    // A dead owner channel is not substituted with B's live channel.
    drop(a);
    app.update();
    type_in_composer(&mut app, "Reply after reconnect");
    assert_eq!(send_button(&mut app), ActivationResult::Rejected);
    enter(&mut app);
    assert_eq!(composer_draft(app.world()).0, "Reply after reconnect");
    assert!(b.try_recv().is_err());
    let mut recovered = workshops::recover_fixture(app.world_mut(), "authority-a");
    app.update();
    assert!(recovered.try_recv().is_err());
    enter(&mut app);
    expect_send(
        recovered.try_recv().unwrap(),
        ga,
        "authority-a",
        "s",
        "Reply after reconnect",
        "provider-a",
    );
    assert!(recovered.try_recv().is_err() && b.try_recv().is_err());
    admit(&mut app, ga, "Reply after reconnect");
}
#[test]
fn create_and_notes_browse_without_a_surface_binding() {
    let (mut app, _dir, _channels) = boot();
    crate::surfaces::select(app.world_mut(), SurfaceId::Notes);
    app.update();
    assert!(workshops::binding(app.world(), SurfaceId::Notes).is_none());
    crate::surfaces::select(app.world_mut(), SurfaceId::Create);
    app.update();
    assert!(workshops::binding(app.world(), SurfaceId::Create).is_none());
    assert!(workshops::binding(app.world(), SurfaceId::Notes).is_none());
}

#[test]
fn saved_settings_defaults_reach_next_chat_without_restart() {
    let (mut app, _dir, _channels) = boot();
    choose(&mut app, SurfaceId::Chat, 0);
    choose(&mut app, SurfaceId::Settings, 0);
    workshops::saved_chat_defaults(
        app.world_mut(),
        &serde_json::json!({
            "provider":"preferred", "model":"saved", "response_depth_mode":"deep"
        }),
    );
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    conversations::open(app.world_mut(), None);
    let m = app.world().resource::<Model>().unwrap();
    assert_eq!(
        m.models[m.selected.unwrap()],
        ("preferred".into(), "saved".into())
    );
    assert_eq!(m.depth, 2);
}

#[test]
fn terminal_destination_has_independent_workshop_and_binding_epoch() {
    let (mut app, _dir, _channels) = boot();
    let code = workshops::binding(app.world(), SurfaceId::Code);
    choose(&mut app, SurfaceId::Terminal, 1);
    let old = workshops::binding(app.world(), SurfaceId::Terminal).unwrap();
    assert_eq!(old.authority, "authority-b");
    assert_eq!(workshops::binding(app.world(), SurfaceId::Code), code);
    choose(&mut app, SurfaceId::Code, 1);
    assert_eq!(
        workshops::binding(app.world(), SurfaceId::Terminal),
        Some(old.clone())
    );
    choose(&mut app, SurfaceId::Terminal, 0);
    let new = workshops::binding(app.world(), SurfaceId::Terminal).unwrap();
    assert_eq!(new.authority, "authority-a");
    assert!(!new.accepts(&old));
    assert_eq!(
        workshops::binding(app.world(), SurfaceId::Code)
            .unwrap()
            .authority,
        "authority-b"
    );
}

#[test]
fn chat_destination_and_browse_filter_are_independent() {
    let (mut app, dir, mut channels) = boot();
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    let notes = workshops::binding(app.world(), SurfaceId::Notes);
    let mut a = channels.remove(0);
    let mut b = channels.remove(0);
    catalog(&mut app, 1, "provider-b");
    action(app.world_mut(), NEW);
    app.update();
    assert_eq!(chat_history_source(app.world()), None);
    let doc = app.world().resource::<Model>().unwrap().document;
    type_in_composer(&mut app, "Keep this draft");
    let context_line = app.world().resource::<Ui>().unwrap().context_line;
    let picker = mounted_button(app.world(), context_line, CHAT_OWNER);
    assert_eq!(
        try_activate(app.world_mut(), picker),
        ActivationResult::Accepted
    );
    app.update();
    chat_sidebar::pick_source_fixture(app.world_mut(), Some("authority-b"));
    app.update();
    assert_eq!(
        app.world()
            .get::<Semantics>(picker)
            .unwrap()
            .name
            .as_deref(),
        Some("Chat workshop: Laptop")
    );
    let w = app.world();
    assert!(w.query::<Label>().into_iter().any(|(mut e, label)| {
        if label.text != "Laptop" {
            return false;
        }
        while let Some(parent) = w.get::<Parent>(e) {
            e = parent.entity;
            if e == picker {
                return true;
            }
        }
        false
    }));
    action(app.world_mut(), CHAT_SOURCE);
    chat_sidebar::pick_source_fixture(app.world_mut(), Some("authority-a"));
    app.update();
    assert_eq!(
        chat_history_source(app.world()).as_deref(),
        Some("authority-a")
    );
    assert_eq!(
        app.world().resource::<Model>().unwrap().owner,
        "authority-b"
    );
    assert_eq!(app.world().resource::<Model>().unwrap().document, doc);
    assert_eq!(workshops::binding(app.world(), SurfaceId::Notes), notes);
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    let saved =
        crate::source_preferences::Preferences::read(&dir.path().join("sources.json")).unwrap();
    assert_eq!(saved.new_chat.as_deref(), Some("authority-b"));
    drop(b);
    app.update();
    assert!(!chat_transport_available(app.world()));
    assert_eq!(send_button(&mut app), ActivationResult::Rejected);
    enter(&mut app);
    assert!(a.try_recv().is_err());
    assert_eq!(composer_draft(app.world()).0, "Keep this draft");
    let mut b = workshops::recover_fixture(app.world_mut(), "authority-b");
    app.update();
    assert!(b.try_recv().is_err());
    assert_eq!(send_button(&mut app), ActivationResult::Accepted);
    let creation = b.try_recv().unwrap();
    assert!(matches!(
        creation.command,
        Command::New | Command::NewWithMode(_)
    ));
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    assert_eq!(composer_draft(app.world()).0, "Keep this draft");
    let key = qualify("authority-b", "created");
    apply_reply(
        app.world_mut(),
        Reply {
            generation: creation.generation,
            update: Update::History(key.clone(), "New chat".into(), vec![], None),
        },
    );
    expect_send(
        b.try_recv().unwrap(),
        creation.generation,
        "authority-b",
        "created",
        "Keep this draft",
        "provider-b",
    );
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    admit(&mut app, creation.generation, "Keep this draft");
    conversations::choose_draft_owner(app.world_mut(), "authority-a");
    let m = app.world().resource::<Model>().unwrap();
    assert_eq!(m.chat.session(), Some(key.as_str()));
    assert_eq!(m.owner, "authority-b");
    // A bare next draft uses the remembered destination, not the browse filter.
    action(app.world_mut(), NEW);
    assert_eq!(
        app.world().resource::<Model>().unwrap().owner,
        "authority-b"
    );
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
}

#[test]
fn new_chat_in_project_context_prefers_project_owner_over_remembered_destination() {
    let (mut app, _dir, mut channels) = boot();
    workshops::remember_chat_destination(app.world_mut(), "authority-b");
    let session = qualify("authority-a", "s");
    conversations::open(app.world_mut(), Some(session.clone()));
    let open = channels[0].try_recv().unwrap();
    assert!(matches!(open.command, Command::Open(ref id) if id == &session));
    apply_reply(
        app.world_mut(),
        Reply {
            generation: open.generation,
            update: Update::History(session.clone(), "Studio project chat".into(), vec![], None),
        },
    );
    chat_context::loaded_for_test(app.world_mut(), &session, Some("w1"));
    action(app.world_mut(), NEW);
    let m = app.world().resource::<Model>().unwrap();
    assert_eq!(m.owner, "authority-a");
    assert!(m.chat.session().is_none());
    // Context overrides the destination for this draft only.
    action(app.world_mut(), NEW);
    assert_eq!(
        app.world().resource::<Model>().unwrap().owner,
        "authority-b"
    );
    assert!(channels.iter_mut().all(|rx| rx.try_recv().is_err()));
}

#[test]
fn single_workshop_draft_needs_no_picker_and_creates_only_on_send() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app();
    let mut rx = workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("authority-a", "Studio")],
    )
    .pop()
    .unwrap();
    app.world_mut().insert_resource(Viewport::new(1280., 900.));
    app.update();
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    catalog(&mut app, 0, "provider-a");
    action(app.world_mut(), NEW);
    app.update();
    type_in_composer(&mut app, "Single workshop draft");
    let ui = *app.world().resource::<Ui>().unwrap();
    assert!(
        app.world()
            .has::<Hidden>(mounted_button(app.world(), ui.context_line, CHAT_OWNER))
    );
    assert_eq!(
        app.world().resource::<Model>().unwrap().owner,
        "authority-a"
    );
    // Only the list's own periodic read; nothing is created before send.
    while let Ok(r) = rx.try_recv() {
        assert!(matches!(r.command, Command::RefreshSidebar { .. }));
    }
    enter(&mut app);
    let create = rx.try_recv().unwrap();
    assert!(matches!(create.command, Command::New));
    assert!(rx.try_recv().is_err());
    apply_reply(
        app.world_mut(),
        Reply {
            generation: create.generation,
            update: Update::History(
                qualify("authority-a", "new"),
                "authority-a".into(),
                vec![],
                None,
            ),
        },
    );
    expect_send(
        rx.try_recv().unwrap(),
        create.generation,
        "authority-a",
        "new",
        "Single workshop draft",
        "provider-a",
    );
    assert!(rx.try_recv().is_err());
    admit(&mut app, create.generation, "Single workshop draft");
}

#[test]
fn unknown_creation_refreshes_only_owner_without_replaying_or_adopting_a_session() {
    let (mut app, _dir, mut channels) = boot();
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    let mut a = channels.remove(0);
    let mut b = channels.remove(0);
    workshops::remember_chat_destination(app.world_mut(), "authority-b");
    catalog(&mut app, 1, "provider-b");
    action(app.world_mut(), NEW);
    app.update();
    type_in_composer(&mut app, "Keep after uncertain creation");
    assert_eq!(send_button(&mut app), ActivationResult::Accepted);
    let create = b.try_recv().unwrap();
    assert!(matches!(create.command, Command::New));
    apply_reply(
        app.world_mut(),
        Reply {
            generation: create.generation,
            update: Update::Failure("Daemon request failed".into()),
        },
    );
    app.update();
    let ui = *app.world().resource::<Ui>().unwrap();
    let status = &app.world().get::<Label>(ui.status).unwrap().text;
    assert!(status.contains("Couldn’t confirm creation on Laptop"));
    assert!(status.contains("Select Laptop in the sidebar"));
    assert!(status.contains("Inspect or copy your draft"));
    assert_eq!(
        composer_draft(app.world()).0,
        "Keep after uncertain creation"
    );
    assert_eq!(send_button(&mut app), ActivationResult::Rejected);
    enter(&mut app);
    conversations::choose_draft_owner(app.world_mut(), "authority-a");
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    action(app.world_mut(), CHAT_SOURCE);
    chat_sidebar::pick_source_fixture(app.world_mut(), Some("authority-a"));
    app.update();
    drop(b);
    app.update();
    assert!(
        app.world()
            .get::<Label>(ui.status)
            .unwrap()
            .text
            .contains("Inspect or copy")
    );
    let mut b = workshops::recover_fixture(app.world_mut(), "authority-b");
    app.update();
    assert!(b.try_recv().is_err());
    let refresh = mounted_button(app.world(), ui.footer, CHAT_OWNER_RETRY);
    assert_eq!(
        try_activate(app.world_mut(), refresh),
        ActivationResult::Accepted
    );
    app.update();
    let request = b.try_recv().unwrap();
    assert!(matches!(request.command, Command::List(ref query) if query.is_empty()));
    apply_reply(
        app.world_mut(),
        Reply {
            generation: request.generation,
            update: Update::SessionsPage {
                query: String::new(),
                rows: vec![(qualify("authority-b", "possibly-created"), "Today".into())],
                summaries: vec![],
                cursor: None,
                append: false,
            },
        },
    );
    app.update();
    enter(&mut app);
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    let m = app.world().resource::<Model>().unwrap();
    assert_eq!(m.owner, "authority-b");
    assert!(m.chat.session().is_none() && !m.loading && m.creation_uncertain);
    assert!(m.pending_first_send.is_none());
    assert_eq!(
        chat_history_source(app.world()).as_deref(),
        Some("authority-a")
    );
    assert_eq!(
        composer_draft(app.world()).0,
        "Keep after uncertain creation"
    );
}

#[test]
fn sidebar_refresh_adds_chats_started_elsewhere_and_their_new_names() {
    let (mut app, _dir, _channels) = boot();
    let summary = |id: &str, name: Option<&str>, preview: &str, day: u32| {
        serde_json::from_value::<medousa_types::SessionHistorySummary>(serde_json::json!({
            "session_id": qualify("authority-a", id), "display_name": name, "preview": preview,
            "turns": 2, "verification_runs": 0,
            "last_timestamp": format!("2026-12-{day:02}T00:00:00Z")
        }))
        .unwrap()
    };
    let revision = workshops::sidebar_revision_fixture(app.world(), "authority-a");
    apply_reply(
        app.world_mut(),
        Reply {
            generation: u64::MAX,
            update: Update::SidebarSnapshot {
                revision,
                query: String::new(),
                summaries: vec![
                    // Named "Today" by older builds: reads by its first line.
                    summary("s", Some("Today"), "Fix the login redirect\nmore", 1),
                    summary("phone", None, "Started on my phone", 2),
                ],
            },
        },
    );
    let sessions = &app.world().resource::<Model>().unwrap().sessions;
    let label = |id: &str| {
        sessions
            .iter()
            .find(|r| r.0 == qualify("authority-a", id))
            .map(|r| r.1.clone())
    };
    assert_eq!(label("s").as_deref(), Some("Fix the login redirect"));
    assert_eq!(label("phone").as_deref(), Some("Started on my phone"));
}

#[test]
fn history_fences_same_query_and_keeps_other_source_after_failure() {
    let (mut app, _dir, mut channels) = boot();
    let mut a = channels.remove(0);
    let mut b = channels.remove(0);
    for query in ["same", "different", "same"] {
        workshops::dispatch_list(app.world_mut(), query.into(), false);
    }
    let old = a.try_recv().unwrap();
    let _ = a.try_recv().unwrap();
    let new = a.try_recv().unwrap();
    let _ = b.try_recv().unwrap();
    let _ = b.try_recv().unwrap();
    let b = b.try_recv().unwrap();
    let page = |generation, owner: &str, day| {
        let session_id = qualify(owner, "s");
        let summary = serde_json::from_value(serde_json::json!({
            "session_id": session_id, "display_name": "Same title", "preview": "", "turns": 1,
            "verification_runs": 0, "last_timestamp": format!("2026-12-{day:02}T00:00:00Z")
        }))
        .unwrap();
        Reply {
            generation,
            update: Update::SessionsPage {
                query: "same".into(),
                rows: vec![(session_id, "Same title".into())],
                summaries: vec![summary],
                cursor: Some("next".into()),
                append: false,
            },
        }
    };
    apply_reply(app.world_mut(), page(b.generation, "authority-b", 4));
    apply_reply(app.world_mut(), page(new.generation, "authority-a", 7));
    apply_reply(app.world_mut(), page(old.generation, "authority-a", 1));
    assert_eq!(
        app.world()
            .resource::<Model>()
            .unwrap()
            .sessions
            .iter()
            .map(|r| r.0.clone())
            .collect::<Vec<_>>(),
        vec![qualify("authority-a", "s"), qualify("authority-b", "s")]
    );
    workshops::dispatch_list(app.world_mut(), "same".into(), false);
    let retry = a.try_recv().unwrap();
    apply_reply(
        app.world_mut(),
        Reply {
            generation: retry.generation,
            update: Update::ChatListFailed {
                query: "same".into(),
                revision: None,
            },
        },
    );
    assert_eq!(
        workshops::missing_history(app.world(), None),
        vec!["Studio"]
    );
    assert!(!workshops::can_page(app.world(), Some("authority-b"))); // refresh outstanding
    assert!(
        app.world()
            .resource::<Model>()
            .unwrap()
            .sessions
            .iter()
            .any(|r| r.0 == qualify("authority-b", "s"))
    );
    assert!(!workshops::chat_available(app.world(), "authority-a"));
    assert!(workshops::chat_available(app.world(), "authority-b"));
}

#[test]
fn partial_chat_history_uses_a_header_retry_without_a_list_banner() {
    let (mut app, _dir, mut channels) = boot();
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    app.update();
    let retry = app
        .world()
        .entities_with::<Button>()
        .into_iter()
        .find(|&e| rndr_ui::identity(app.world(), e) == Some(UiId(CHAT_HISTORY_RETRY)))
        .unwrap();
    assert!(app.world().has::<Hidden>(retry));

    drop(channels.pop());
    for _ in 0..4 {
        app.update();
    }
    let w = app.world();
    assert!(!w.has::<Hidden>(retry));
    let header = w.get::<Parent>(retry).unwrap().entity;
    assert!(!w.has::<Hidden>(mounted_button(w, header, NEW)));
    assert!(!w.has::<Hidden>(mounted_button(w, header, TOGGLE_SEARCH)));
    let name = w.get::<Semantics>(retry).unwrap().name.as_deref().unwrap();
    assert!(name.contains("Laptop") && name.contains("Retry"));
    let sessions = w.resource::<Ui>().unwrap().sessions;
    assert!(children_of(w, sessions).iter().all(|&e| {
        !matches!(
            rndr_ui::identity(w, e),
            Some(UiId(0x5347_0100)) | Some(UiId(0x5347_0101))
        ) || w.has::<Hidden>(e)
    }));
    assert_eq!(
        try_activate(app.world_mut(), retry),
        ActivationResult::Accepted
    );
}

#[test]
#[ignore = "Offscreen GPU native Chat smoke"]
fn multi_workshop_chat_visual_smoke() {
    let (mut app, _dir, mut channels) = boot();
    let engine: std::sync::Arc<dyn TextEngine> =
        std::sync::Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine);
    crate::surfaces::select(app.world_mut(), SurfaceId::Chat);
    let mut exporter = rndr_render::Exporter::new().unwrap();
    let output =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/verification-inputs/native");
    std::fs::create_dir_all(&output).unwrap();
    for (name, offline) in [("all", false), ("partial", true)] {
        if offline {
            drop(channels.pop());
        }
        for _ in 0..4 {
            app.update();
        }
        let (_, frame) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, 1280, 900, 1.)
                .unwrap()
        });
        image::save_buffer(
            output.join(format!("multi-workshop-chat-{name}.png")),
            &frame.rgba,
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
