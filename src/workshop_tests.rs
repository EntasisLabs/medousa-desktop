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
    let mut b = channels.pop().unwrap();
    let mut a = channels.pop().unwrap();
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
    // A dead owner channel is not substituted with B's live channel.
    drop(a);
    dispatch(
        app.world_mut(),
        Command::SetMode(ka.clone(), serde_json::from_str("\"general\"").unwrap()),
    );
    assert!(
        app.world()
            .resource::<Model>()
            .unwrap()
            .chat
            .status
            .contains("Owning workshop unavailable")
    );
    assert!(b.try_recv().is_err());
    let mut recovered = workshops::recover_fixture(app.world_mut(), "authority-a");
    dispatch(
        app.world_mut(),
        Command::Rename {
            session: ka.clone(),
            title: "Recovered A".into(),
        },
    );
    assert!(
        matches!(recovered.try_recv().unwrap().command,Command::Rename{session,..} if session==ka)
    );
    assert!(b.try_recv().is_err());
}
#[test]
fn vault_and_canvas_destinations_are_view_local_and_epoch_fenced() {
    let (mut app, _dir, _channels) = boot();
    choose(&mut app, SurfaceId::Notes, 0);
    let notes = workshops::binding(app.world(), SurfaceId::Notes).unwrap();
    assert_eq!(notes.authority, "authority-a");
    choose(&mut app, SurfaceId::Create, 1);
    let old = workshops::binding(app.world(), SurfaceId::Create).unwrap();
    assert_eq!(old.authority, "authority-b");
    assert_eq!(
        workshops::binding(app.world(), SurfaceId::Notes).unwrap(),
        notes
    );
    choose(&mut app, SurfaceId::Create, 0);
    let now = workshops::binding(app.world(), SurfaceId::Create).unwrap();
    assert_eq!(now.authority, "authority-a");
    assert!(!now.accepts(&old));
    assert_eq!(
        workshops::binding(app.world(), SurfaceId::Notes).unwrap(),
        notes
    );
}
#[test]
fn artifact_destination_is_independent_rebindable_and_source_chat_stays_with_owner() {
    let (mut app, _dir, _channels) = boot();
    choose(&mut app, SurfaceId::Artifacts, 1);
    let old = workshops::binding(app.world(), SurfaceId::Artifacts).unwrap();
    assert_eq!(old.authority, "authority-b");
    let notes = workshops::binding(app.world(), SurfaceId::Notes);
    choose(&mut app, SurfaceId::Artifacts, 0);
    let new = workshops::binding(app.world(), SurfaceId::Artifacts).unwrap();
    assert_eq!(new.authority, "authority-a");
    assert!(!new.accepts(&old));
    assert_eq!(workshops::binding(app.world(), SurfaceId::Notes), notes);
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
    action(app.world_mut(), NEW);
    app.update();
    assert_eq!(chat_history_source(app.world()), None);
    let doc = app.world().resource::<Model>().unwrap().document;
    let source = app
        .world_mut()
        .resource_mut::<SourceDocuments>()
        .unwrap()
        .get_mut(doc)
        .unwrap();
    source
        .commit(rndr_core::editing::SourceBatch {
            document: doc,
            base: source.revision(),
            origin: rndr_core::editing::EditOrigin::Host(99),
            changes: vec![rndr_core::editing::SourceChange {
                range: 0..0,
                replacement: "Keep this draft".into(),
            }],
        })
        .unwrap();
    action(app.world_mut(), CHAT_OWNER);
    chat_sidebar::pick_source_fixture(app.world_mut(), Some("authority-b"));
    app.update();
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
    action(app.world_mut(), SEND);
    assert!(a.try_recv().is_err());
    assert_eq!(
        app.world()
            .resource::<SourceDocuments>()
            .unwrap()
            .get(doc)
            .unwrap()
            .text(),
        "Keep this draft"
    );
    let mut b = workshops::recover_fixture(app.world_mut(), "authority-b");
    create_initial_conversation(app.world_mut(), false);
    let creation = b.try_recv().unwrap();
    assert!(matches!(
        creation.command,
        Command::New | Command::NewWithMode(_)
    ));
    let key = qualify("authority-b", "created");
    apply_reply(
        app.world_mut(),
        Reply {
            generation: creation.generation,
            update: Update::History(key.clone(), "New chat".into(), vec![], None),
        },
    );
    conversations::choose_draft_owner(app.world_mut(), "authority-a");
    let m = app.world().resource::<Model>().unwrap();
    assert_eq!(m.chat.session(), Some(key.as_str()));
    assert_eq!(m.owner, "authority-b");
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
