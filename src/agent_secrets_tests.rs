use super::*;
use crate::{auxiliary, ui::Model};
use serde_json::{Value, json};

const FAKE: &str = "test-only-credential";
type Requests = tokio::sync::mpsc::UnboundedReceiver<auxiliary::Command>;

fn record(backend: Backend) -> Record {
    serde_json::from_value(json!({
        "request_id":"key-1","turn_id":"turn","session_id":"test",
        "provider_type":"github","credential_key":"GITHUB_TOKEN",
        "label":"GitHub token","reason":"Check the private repository’s release status.",
        "backend":backend,"allowed_hosts":["api.github.com"],"status":"pending",
        "created_at_utc":"2026-12-26T10:00:00Z","updated_at_utc":"2026-12-26T10:00:00Z"
    }))
    .unwrap()
}

fn fixture() -> (App, Requests) {
    let mut app = crate::ui::app();
    app.world_mut().insert_resource(Viewport::new(1200., 850.));
    app.update();
    let w = app.world_mut();
    w.resource_mut::<Model>().unwrap().chat.hydrate("test".into(),"Personal workshop".into(),vec![
        json!({"entry_id":"one","entry_seq":1,"role":"user","content":"Can you check the latest release?"}),
        json!({"entry_id":"two","entry_seq":2,"role":"assistant","content":"I’ll need a GitHub token to read the private repository."})
    ],None).unwrap();
    let (aux, rx) = auxiliary::fixture(w, 41);
    w.insert_resource(aux);
    app.update();
    (app, rx)
}

fn next(rx: &mut Requests) -> Command {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(auxiliary::Command::Secret(c)) = rx.try_recv() {
            return c;
        }
        assert!(Instant::now() < deadline, "expected credential operation");
        std::thread::yield_now();
    }
}
fn show(app: &mut App, rx: &mut Requests, backend: Backend) -> Entity {
    let command = next(rx);
    assert!(matches!(command.operation, Operation::Pending));
    let root = command.root;
    apply(
        app.world_mut(),
        Update {
            root,
            serial: command.serial,
            result: Ok(Some(record(backend))),
        },
    );
    for _ in 0..6 {
        app.update();
    }
    root
}
fn card(app: &App, root: Entity) -> &Card {
    app.world()
        .get::<State>(root)
        .unwrap()
        .card
        .as_ref()
        .unwrap()
}
fn type_secret(app: &mut App, root: Entity) -> Entity {
    let field = card(app, root).field;
    assert!(app.world().has::<Secure>(field));
    request_focus(app.world_mut(), field);
    app.update();
    app.world_mut().resource_mut::<Input>().unwrap().chars = FAKE.into();
    app.update();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .chars
        .clear();
    assert_eq!(app.world().get::<Label>(field).unwrap().text, FAKE);
    field
}
fn click(app: &mut App, e: Entity) {
    assert_eq!(try_activate(app.world_mut(), e), ActivationResult::Accepted);
    app.update();
}

#[test]
fn submit_destroys_input_and_an_old_refresh_cannot_restore_the_card() {
    let (mut app, mut rx) = fixture();
    let root = show(&mut app, &mut rx, Backend::OpenshellProvider);
    let field = type_secret(&mut app, root);
    refresh(app.world_mut(), root);
    app.update();
    let refresh = next(&mut rx);
    let give = card(&app, root).give;
    click(&mut app, give);
    let command = next(&mut rx);
    assert_eq!(command.session, "test");
    assert!(matches!(command.operation,Operation::Fulfill(id,b) if id=="key-1" && b.value==FAKE));
    assert!(!app.world().is_alive(field));
    let chat = app
        .world()
        .resource::<Model>()
        .unwrap()
        .chat
        .snapshot()
        .unwrap();
    assert!(!serde_json::to_string(chat).unwrap().contains(FAKE));
    assert!(
        !app.world()
            .query::<Label>()
            .iter()
            .any(|(_, l)| l.text.contains(FAKE))
    );
    apply(
        app.world_mut(),
        Update {
            root,
            serial: command.serial,
            result: Ok(None),
        },
    );
    apply(
        app.world_mut(),
        Update {
            root,
            serial: refresh.serial,
            result: Ok(Some(record(Backend::OpenshellProvider))),
        },
    );
    app.update();
    assert!(app.world().has::<Hidden>(root));
}

#[test]
fn deny_discards_typed_value_and_retry_never_reuses_it() {
    let (mut app, mut rx) = fixture();
    let root = show(&mut app, &mut rx, Backend::GraphemeRuntime);
    let field = type_secret(&mut app, root);
    assert!(
        app.world()
            .query::<Label>()
            .iter()
            .any(|(_, l)| l.text.contains("api.github.com") && l.text.contains("one run"))
    );
    let deny = card(&app, root).deny;
    click(&mut app, deny);
    let c = next(&mut rx);
    assert!(matches!(c.operation,Operation::Deny(id) if id=="key-1"));
    apply(
        app.world_mut(),
        Update {
            root,
            serial: c.serial,
            result: Err(()),
        },
    );
    app.update();
    assert!(!app.world().is_alive(field));
    assert!(
        app.world()
            .get::<Label>(card(&app, root).field)
            .unwrap()
            .text
            .is_empty()
    );
    assert!(matches!(next(&mut rx).operation, Operation::Pending));
}

#[test]
fn expiry_and_reconnection_retire_the_old_field_and_action() {
    let (mut app, mut rx) = fixture();
    let root = show(&mut app, &mut rx, Backend::GraphemeRuntime);
    let field = type_secret(&mut app, root);
    refresh(app.world_mut(), root);
    app.update();
    let c = next(&mut rx);
    apply(
        app.world_mut(),
        Update {
            root,
            serial: c.serial,
            result: Ok(None),
        },
    );
    app.update();
    assert!(!app.world().is_alive(field));
    assert!(app.world().has::<Hidden>(root));
    refresh(app.world_mut(), root);
    app.update();
    show(&mut app, &mut rx, Backend::OpenshellProvider);
    let field = type_secret(&mut app, root);
    let give = card(&app, root).give;
    let (aux, mut other) = auxiliary::fixture(app.world_mut(), 42);
    app.world_mut().insert_resource(aux);
    click(&mut app, give);
    assert!(!app.world().is_alive(field));
    assert!(matches!(next(&mut other).operation, Operation::Pending));
}

#[tokio::test]
async fn sdk_only_sends_the_value_to_fulfill_and_filters_foreign_and_expired_requests() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    let record = || record(Backend::OpenshellProvider);
    let router = Router::new()
        .route(
            "/v1/agents/secret-requests",
            get(move || async move {
                let mut foreign = record();
                foreign.session_id = "other".into();
                let mut done = record();
                done.status = Status::Expired;
                Json(json!({"requests":[foreign,done,record()]}))
            }),
        )
        .route(
            "/v1/agents/secret-requests/key-1/fulfill",
            post(move |Json(body): Json<Value>| async move {
                assert_eq!(body["value"], FAKE);
                let mut done = record();
                done.status = Status::Fulfilled;
                Json(json!({"request":done}))
            }),
        )
        .route(
            "/v1/agents/secret-requests/key-1/deny",
            post(move |Json(body): Json<Value>| async move {
                assert!(body.get("value").is_none());
                let mut done = record();
                done.status = Status::Denied;
                Json(json!({"request":done}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = MedousaClient::new(format!("http://{}", listener.local_addr().unwrap()));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let root = World::new().spawn((Hidden,));
    let cmd = |operation| Command {
        root,
        serial: 1,
        session: "test".into(),
        operation,
    };
    let row = execute(&client, cmd(Operation::Pending))
        .await
        .result
        .unwrap()
        .unwrap();
    assert_eq!(row.session_id, "test");
    assert_eq!(row.status, Status::Pending);
    let submit = Operation::Fulfill(
        row.request_id.clone(),
        AgentSecretFulfillRequest {
            value: FAKE.into(),
            resolved_by: None,
        },
    );
    assert!(
        execute(&client, cmd(submit))
            .await
            .result
            .unwrap()
            .is_none()
    );
    assert!(
        execute(&client, cmd(Operation::Deny(row.request_id)))
            .await
            .result
            .unwrap()
            .is_none()
    );
    server.abort();
}

#[test]
#[ignore = "GPU preview with a synthetic credential"]
fn secret_card_preview() {
    let (mut app, mut rx) = fixture();
    let root = show(&mut app, &mut rx, Backend::GraphemeRuntime);
    type_secret(&mut app, root);
    crate::ui::visual_tests::render_dark(&mut app, "../target/secret-card");
    crate::ui::visual_tests::render_sized(&mut app, "../target/secret-card-small", 760, 540);
}

#[test]
fn hiding_a_tab_discards_the_credential_draft() {
    let (mut app, mut rx) = fixture();
    let root = show(&mut app, &mut rx, Backend::GraphemeRuntime);
    let field = type_secret(&mut app, root);
    let pane = app.world().get::<Parent>(root).unwrap().entity;
    app.world_mut().insert(pane, Hidden);
    discard_hidden(app.world_mut());
    assert!(!app.world().is_alive(field));
    app.world_mut().remove::<Hidden>(pane);
    app.update();
    assert!(
        app.world()
            .get::<Label>(card(&app, root).field)
            .unwrap()
            .text
            .is_empty()
    );
}

#[test]
fn same_session_id_on_two_workshops_does_not_transfer_the_request() {
    use crate::workshops;
    let (mut app, _fallback) = fixture();
    let w = app.world_mut();
    let _commands =
        workshops::install_fixture(w, Default::default(), &[("a", "Office"), ("b", "Personal")]);
    let mut a = workshops::attach_browse_fixture(w, "a", 1);
    let mut b = workshops::attach_browse_fixture(w, "b", 2);
    let parent = w.spawn((Layout::column(),));
    let root = setup(w, parent);
    let mut chat = crate::chat::Chat::default();
    let mut load = |w: &mut World, owner: &str, authority: &str| {
        chat.hydrate(
            routing::qualify(owner, "test"),
            authority.into(),
            vec![],
            None,
        )
        .unwrap();
        sync(w, root, chat.snapshot());
    };
    load(w, "a", "b");
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    load(w, "a", "a");
    let first = next(&mut a);
    assert_eq!(first.session, "test");
    apply(
        w,
        Update {
            root,
            serial: first.serial,
            result: Ok(Some(record(Backend::OpenshellProvider))),
        },
    );
    refresh(w, root);
    load(w, "a", "a");
    let delayed = next(&mut a);
    let field = w.get::<State>(root).unwrap().card.as_ref().unwrap().field;
    w.get_mut::<Label>(field).unwrap().text = FAKE.into();
    load(w, "b", "b");
    let second = next(&mut b);
    assert!(matches!(second.operation, Operation::Pending));
    assert_eq!(second.session, "test");
    assert!(!w.is_alive(field));
    apply(
        w,
        Update {
            root,
            serial: delayed.serial,
            result: Ok(Some(record(Backend::OpenshellProvider))),
        },
    );
    load(w, "b", "b");
    assert!(w.get::<State>(root).unwrap().pending.is_none());
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
}

#[test]
fn streamed_prompt_immediately_queries_the_workshop_and_only_displays_verified_details() {
    use crate::backend::{Reply, Update as ChatUpdate};
    use medousa_types::{TurnStreamEnvelopeV3, TurnStreamEventV3};
    let (mut app, mut rx) = fixture();
    let initial = next(&mut rx);
    let root = initial.root;
    apply(
        app.world_mut(),
        Update {
            root,
            serial: initial.serial,
            result: Ok(None),
        },
    );
    app.update();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(4));
    let row = record(Backend::GraphemeRuntime);
    let event = TurnStreamEventV3::SecretRequest {
        request_id: row.request_id,
        label: row.label,
        reason: row.reason,
        provider_type: row.provider_type,
        credential_key: row.credential_key,
        backend: "grapheme_runtime".into(),
        allowed_hosts: vec!["stale.example".into()],
    };
    let envelope = TurnStreamEnvelopeV3::new("turn", 1, row.created_at_utc, event).unwrap();
    assert!(
        tx.try_send(Reply {
            generation: 0,
            update: ChatUpdate::Stream(envelope)
        })
        .is_ok()
    );
    app.update();
    assert!(app.world().has::<Hidden>(root));
    assert_eq!(show(&mut app, &mut rx, Backend::GraphemeRuntime), root);
    let labels = app.world().query::<Label>();
    assert!(
        labels
            .iter()
            .any(|(_, l)| l.text.contains("api.github.com"))
    );
    assert!(!labels.iter().any(|(_, l)| l.text.contains("stale.example")));
}
