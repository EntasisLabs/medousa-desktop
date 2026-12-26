use super::*;
use serde_json::json;

struct Fixture {
    app: App,
    dir: tempfile::TempDir,
    _rx: Vec<tokio::sync::mpsc::UnboundedReceiver<crate::backend::Request>>,
}
impl Fixture {
    fn new(front: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::ui::app();
        let w = app.world_mut();
        let _rx = workshops::install_fixture(
            w,
            dir.path().join("sources.json"),
            &[("a", "Studio"), ("b", "Laptop")],
        );
        workshops::attach_browse_fixture(w, "a", 11);
        workshops::attach_browse_fixture(w, "b", 22);
        let (feed, sender) = feed::open(w, FeedConfig::queue(64));
        let store = Arc::new(Store::new(dir.path().join("notifications.json")));
        put(
            w,
            Saved::default(),
            Some(store),
            Access::Allowed,
            feed,
            sender,
        );
        w.resource_mut::<Notifications>().unwrap().fixture = Some((front, vec![]));
        app.update();
        Self { app, dir, _rx }
    }
    fn hear(&mut self, incoming: Incoming) {
        let n = self.app.world().resource::<Notifications>().unwrap();
        n.sender.send(incoming).unwrap();
        self.app.update();
    }
    fn shown(&self) -> Vec<String> {
        let n = self.app.world().resource::<Notifications>().unwrap();
        let shown = &n.fixture.as_ref().unwrap().1;
        shown.iter().map(|n| n.id.clone()).collect()
    }
    fn click(&mut self, owner: &str, place: Place) {
        let target = Target {
            owner: owner.into(),
            place,
        };
        self.hear(Incoming::Clicked(serde_json::to_string(&target).unwrap()));
    }
}
fn notice(owner: &str, id: &str, category: Option<Category>, place: Place) -> Notice {
    Notice {
        id: id.into(),
        category,
        title: "Title".into(),
        body: "Body".into(),
        target: Target {
            owner: owner.into(),
            place,
        },
    }
}
fn intent(kind: &str, id: &str, card: &str) -> HomeNotificationIntent {
    serde_json::from_value(json!({
        "notification_id": id, "kind": kind, "subject_id": card, "card_id": card,
        "title": "Medousa — turn ready", "body": "Done", "emitted_at_utc": "2026-12-01T00:00:00Z",
    }))
    .unwrap()
}

#[test]
fn each_category_follows_its_choice_and_the_rest_always_show() {
    let mut f = Fixture::new(false);
    let all = [
        ("turn", Some(Category::Turns)),
        ("input", Some(Category::Input)),
        ("peer", Some(Category::Peers)),
        ("reminder", Some(Category::Reminders)),
        ("always", None),
    ];
    for (id, category) in all {
        f.hear(Incoming::Notice(notice("a", id, category, Place::App)));
    }
    // Finished turns are the one thing off until asked for.
    assert_eq!(f.shown(), ["input", "peer", "reminder", "always"]);

    let w = f.app.world_mut();
    choose(w, Category::Turns, true);
    choose(w, Category::Input, false);
    for (id, category) in all {
        let id = format!("{id}-2");
        f.hear(Incoming::Notice(notice("a", &id, category, Place::App)));
    }
    assert_eq!(
        f.shown()[4..],
        ["turn-2", "peer-2", "reminder-2", "always-2"]
    );
    let kinds = [
        "fatal_turn",
        "scheduled_delivery",
        "turn_update",
        "needs_input",
    ]
    .map(|k| announced("a", intent(k, "n", "t"), None).category);
    assert_eq!(
        kinds,
        [None, None, Some(Category::Turns), Some(Category::Input)]
    );
}

#[test]
fn news_is_shown_once_even_after_a_restart() {
    let mut f = Fixture::new(false);
    for owner in ["a", "a", "b", "gone"] {
        f.hear(Incoming::Notice(notice(owner, "n", None, Place::App)));
    }
    // Workshops number their own; one no longer on the list is ignored.
    assert_eq!(f.shown().len(), 2);
    let w = f.app.world_mut();
    choose(w, Category::Peers, false);
    let store = w
        .resource::<Notifications>()
        .unwrap()
        .store
        .clone()
        .unwrap();
    store.flush(Duration::from_secs(5)).unwrap();
    let saved = load(&f.dir.path().join("notifications.json"))
        .unwrap()
        .unwrap();
    let saved: Saved = serde_json::from_value(saved).unwrap();
    assert_eq!(saved.shown, ["a\nn", "b\nn"]);
    assert!(!saved.choices.peers && saved.choices.input);

    let mut f = Fixture::new(false);
    f.app
        .world_mut()
        .resource_mut::<Notifications>()
        .unwrap()
        .saved = saved;
    f.hear(Incoming::Notice(notice("a", "n", None, Place::App)));
    assert!(f.shown().is_empty());
    for i in 0..SHOWN + 5 {
        receive(
            f.app.world_mut(),
            notice("a", &format!("{i}"), None, Place::App),
        );
    }
    let n = f.app.world().resource::<Notifications>().unwrap();
    assert_eq!(n.saved.shown.len(), SHOWN);
}

#[test]
fn the_conversation_being_read_is_not_announced() {
    for front in [true, false] {
        let mut f = Fixture::new(front);
        f.click("a", Place::Chat("s1".into()));
        let w = f.app.world_mut();
        let model = w.resource_mut::<crate::ui::Model>().unwrap();
        let key = qualify("a", "s1");
        model
            .chat
            .hydrate(key, "a".into(), vec![], None)
            .expect("conversation opens");
        for session in ["s1", "s2"] {
            let place = Place::Chat(session.into());
            f.hear(Incoming::Notice(notice("a", session, None, place)));
        }
        // Behind another app, the same conversation is news again.
        let expected: &[&str] = if front { &["s2"] } else { &["s1", "s2"] };
        assert_eq!(f.shown(), expected);
    }
}

#[test]
fn a_click_opens_what_it_is_about_in_its_own_workshop() {
    let mut f = Fixture::new(false);
    f.click("b", Place::Calendar);
    let w = f.app.world();
    assert_eq!(surfaces::active(w), SurfaceId::Calendar);
    assert_eq!(
        workshops::binding(w, SurfaceId::Calendar)
            .unwrap()
            .authority,
        "b"
    );
    f.click("a", Place::Peers);
    let w = f.app.world();
    assert_eq!(surfaces::active(w), SurfaceId::Peers);
    assert_eq!(
        workshops::binding(w, SurfaceId::Peers).unwrap().authority,
        "a"
    );
    // Never seen in any list: the key alone is enough.
    f.click("b", Place::Chat("elsewhere".into()));
    let w = f.app.world();
    assert_eq!(surfaces::active(w), SurfaceId::Chat);
    let wanted = qualify("b", "elsewhere");
    assert!(
        crate::ui::conversations::workspace_items(w)
            .iter()
            .any(|i| i.session.as_deref() == Some(&wanted) && i.owner == "b")
    );
    f.hear(Incoming::Clicked("not ours".into()));
    assert_eq!(surfaces::active(f.app.world()), SurfaceId::Chat);
}

#[test]
fn a_click_waits_for_its_workshop_then_gives_up() {
    let mut f = Fixture::new(false);
    f.click("later", Place::Calendar);
    let w = f.app.world_mut();
    assert_ne!(surfaces::active(w), SurfaceId::Calendar);
    let n = w.resource_mut::<Notifications>().unwrap();
    let (target, _) = n.opening.clone().expect("still waiting");
    n.opening = Some((target, Instant::now()));
    f.app.update();
    let n = f.app.world().resource::<Notifications>().unwrap();
    assert!(n.opening.is_none());
}

#[test]
fn only_messages_that_arrive_later_are_news() {
    let message = |id: &str, extra: Value| {
        let mut m =
            json!({"id": id, "fromName": "Dee", "body": "hi  there\nyou", "direction": "in"});
        for (k, v) in extra.as_object().unwrap() {
            m[k] = v.clone();
        }
        m
    };
    let mut seen = None;
    let old = message("old", json!({}));
    assert!(arrived("a", std::slice::from_ref(&old), &mut seen).is_empty());
    let now = [
        old,
        message("new", json!({})),
        message("read", json!({"readAt": "2026-12-01T00:00:00Z"})),
        message("mine", json!({"direction": "out"})),
        message("review", json!({"kind": "review_request"})),
        message("long", json!({"body": "é".repeat(400)})),
        message("file", json!({"body": ""})),
    ];
    let news = arrived("a", &now, &mut seen);
    let said: Vec<_> = news
        .iter()
        .map(|n| (n.id.as_str(), n.body.as_str()))
        .collect();
    assert_eq!(said[0], ("peer:new", "hi there you"));
    assert_eq!(said[1], ("peer:review", "Asked for a review"));
    assert_eq!(said[2].1.chars().count(), 120);
    assert_eq!(said[3], ("peer:file", "Shared attachment"));
    assert_eq!(news[0].title, "Dee");
    assert!(arrived("a", &now, &mut seen).is_empty());
}

#[test]
fn reminders_come_due_once_per_occurrence() {
    let event = |start: &str, all_day: bool, alarms: &[i32]| -> CalendarEvent {
        serde_json::from_value(json!({
            "uid": "u", "summary": "Standup", "dtstart": start, "all_day": all_day,
            "calendar_path": "calendar/personal.ics",
            "alarms": alarms.iter().map(|m| json!({"trigger_minutes_before": m})).collect::<Vec<_>>(),
        }))
        .unwrap()
    };
    let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
    let events = [event("2026-12-19T12:00:00Z", false, &[30, 60, 0, -5])];
    let ids = |now: &str| -> Vec<String> {
        due("a", &events, at(now))
            .into_iter()
            .map(|n| n.id)
            .collect()
    };
    assert!(ids("2026-12-19T10:59:59Z").is_empty());
    assert_eq!(ids("2026-12-19T11:00:00Z").len(), 1);
    // Still the same one at the next check, so it shows once.
    assert_eq!(ids("2026-12-19T11:00:00Z"), ids("2026-12-19T11:10:00Z"));
    assert!(
        ids("2026-12-19T11:20:00Z").is_empty(),
        "too late to be news"
    );
    assert_ne!(ids("2026-12-19T11:30:00Z"), ids("2026-12-19T11:00:00Z"));
    let weekly = [
        event("2026-12-19T12:00:00Z", false, &[30]),
        event("2026-12-19T12:10:00Z", false, &[30]),
    ];
    let both = due("a", &weekly, at("2026-12-19T11:42:00Z"));
    assert_ne!(both[0].id, both[1].id, "each occurrence has its own");
    let day = event("2026-12-25T00:00:00Z", true, &[1440]);
    assert_eq!(
        starts(&day, at("2026-12-24T00:00:00Z")),
        "All day Friday, December 25"
    );
}

/// A workshop: announces once, then holds the stream open.
#[test]
fn announcements_are_heard_with_the_conversation_they_belong_to() {
    use axum::{Json, Router, http::StatusCode, routing::get};
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let frame = |intent: Option<HomeNotificationIntent>| {
        format!(
            "event: x\ndata: {}\n\n",
            json!({"notification": intent, "snapshot": {"new": 1}})
        )
    };
    let body = [
        frame(None),
        "data: not json\n\n".into(),
        frame(Some(intent("turn_update", "turn-update:t1", "t1"))),
        frame(Some(intent("needs_input", "needs-input:b1", "b1"))),
        frame(Some(intent(
            "scheduled_delivery",
            "scheduled-delivery:j1",
            "j1",
        ))),
    ]
    .concat();
    let card = json!({
        "card": {"id": "b1", "column": "in_flight", "title": "", "status_label": "",
            "created_at_utc": "2026-12-01T00:00:00Z", "updated_at_utc": "2026-12-01T00:00:00Z"},
        "kind": "turn_budget_request", "terminal": false, "session_id": "s-card",
    });
    let router = Router::new()
        .route("/v1/workspace/stream", get(move || async move { body }))
        .route(
            "/v1/turns/t1",
            get(|| async { Json(json!({"session_id": "s-turn"})) }),
        )
        .route(
            "/v1/workspace/cards/b1",
            get(move || async move { Json(card) }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND });
    runtime.spawn(async move { axum::serve(listener, router).await.unwrap() });

    let mut app = App::new();
    let (_feed, sender) = feed::open::<Incoming>(app.world_mut(), FeedConfig::queue(64));
    runtime.spawn(async move {
        let client = MedousaClient::new(origin);
        intents(&client, "a", &sender).await;
    });
    let mut heard = vec![];
    let until = Instant::now() + Duration::from_secs(10);
    while heard.len() < 3 && Instant::now() < until {
        app.update();
        for incoming in events::<Incoming>(app.world()).to_vec() {
            if let Incoming::Notice(n) = incoming {
                heard.push((n.id, n.target.place));
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    runtime.shutdown_background();
    assert_eq!(
        heard[..3],
        [
            ("turn-update:t1".into(), Place::Chat("s-turn".into())),
            ("needs-input:b1".into(), Place::Chat("s-card".into())),
            ("scheduled-delivery:j1".into(), Place::App),
        ]
    );
}
