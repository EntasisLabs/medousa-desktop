use super::*;
use crate::surfaces::SurfaceId;
use medousa_types::UserProfileRecordDto;
use serde_json::json;
#[path = "profile_orb_tests.rs"]
mod orb;

fn context() -> Value {
    json!({
        "graph_depth_used": 1,
        "user": {"user_id": "user:default", "timezone": "UTC", "preferences": {
            "timezone": "Europe/Lisbon",
            "display_name": "Dee Vaz",
            "reply_length": "short",
            "note_1": "Allergic to cilantro",
            "empty": ""
        }},
        "contacts": [
            {"contact_id": "c1", "display_name": "Sam"},
            {"contact_id": "c2", "display_name": "Alex"}
        ],
        "relationships": [
            {"relationship_id": "r1", "relationship_kind": "manager", "trust_level": 0.8,
             "confidence": 0.9, "policy_tags": ["role:engineering_lead", "employer:Acme"],
             "target_entity_ref": {"entity_type": "ContactEntity", "entity_id": "c1"}},
            {"relationship_id": "r2", "relationship_kind": {"type": "Legacy", "value": "mentor"},
             "trust_level": 0.5, "confidence": 0.4,
             "target_entity_ref": {"entity_type": "OrgEntity", "entity_id": "o1"}}
        ],
        "flattened_claims": [{"claim_id": "k1", "summary": "Builds Medousa", "confidence": 0.7}]
    })
}

fn profiles() -> ListUserProfilesResponse {
    let record = |id: &str, name: &str, default: bool| UserProfileRecordDto {
        profile_id: id.into(),
        display_name: name.into(),
        created_at: chrono::Utc::now(),
        is_default: default,
        archived: false,
    };
    ListUserProfilesResponse {
        profiles: vec![
            record("user:default", "Personal", true),
            record("user:work", "Work", false),
        ],
        active_profile_id: "user:default".into(),
        resolved_user_id: "user:default".into(),
    }
}

fn node(key: &str, when: &str, summary: &str) -> LocusNodeSummary {
    serde_json::from_value(json!({
        "sync_key": key, "session_id": "s1", "tier": "raw", "timestamp": when,
        "context_summary": summary, "psi": 1.0, "rho": 0.5, "kappa": 0.5,
        "user_avec": {"stability": 0.8, "friction": 0.2, "logic": 0.6, "autonomy": 0.7, "psi": 2.3}
    }))
    .unwrap()
}

#[test]
fn context_becomes_people_facts_preferences_and_connections() {
    let e = entries(&context());
    let titles: Vec<_> = e.iter().map(|e| (e.shelf, e.title.as_str())).collect();
    assert_eq!(
        titles,
        [
            (Shelf::Person, "Alex"),
            (Shelf::Person, "Sam"),
            (Shelf::Connection, "Mentor"),
            (Shelf::Fact, "Builds Medousa"),
            (Shelf::Fact, "Saved fact"),
            (Shelf::Preference, "Display Name"),
            (Shelf::Preference, "Reply Length"),
            (Shelf::Preference, "Timezone"),
        ]
    );
    let sam = e.iter().find(|e| e.title == "Sam").unwrap();
    assert_eq!(sam.detail, "Manager · engineering lead · at Acme");
    assert_eq!((sam.trust, sam.confidence), (Some(0.8), Some(0.9)));
    assert_eq!(sam.correction, "Sam is my ");
    let alex = e.iter().find(|e| e.title == "Alex").unwrap();
    assert_eq!(alex.detail, "Person in your profile");
    assert_eq!(alex.trust, None);
    let tz = e.iter().find(|e| e.title == "Timezone").unwrap();
    assert_eq!(
        tz.detail, "Europe/Lisbon",
        "the preference outranks the user field"
    );
    assert!(
        e.iter().all(|e| e.title != "Empty"),
        "blank preferences are left out"
    );
    assert!(entries(&json!({})).is_empty());
}

#[test]
fn telling_medousa_reads_people_preferences_and_notes() {
    let t = |s: &str| {
        let r = teach(s).unwrap();
        (r.fact_kind, r.subject, r.statement)
    };
    let own = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(t("Sam is my manager"), own("person", "Sam", "manager"));
    assert_eq!(
        t("my time zone is America/Chicago"),
        own("preference", "timezone", "America/Chicago")
    );
    assert_eq!(
        t("I prefer short answers"),
        own("preference", "preference", "short answers")
    );
    assert_eq!(t("call me Dee"), own("preference", "display_name", "Dee"));
    assert_eq!(t("My manager is Sam"), own("person", "Sam", "manager"));
    assert_eq!(
        t("my team lead is Ana Ruiz"),
        own("person", "Ana Ruiz", "team lead")
    );
    assert_eq!(t("My favourite colour is blue").0, "note");
    // What each suggestion starts the bar with reads as what it suggests,
    // once finished.
    let finish = ["Europe/Lisbon", "Sam", "short"];
    let kinds = [
        own("preference", "timezone", "Europe/Lisbon"),
        own("person", "Sam", "manager"),
        own("preference", "preference", "answers that are short"),
    ];
    for ((_, start), (end, want)) in space::EXAMPLES.iter().zip(finish.iter().zip(kinds)) {
        assert_eq!(t(&format!("{start}{end}")), want);
    }
    let long = "é".repeat(60);
    let (kind, subject, statement) = t(&long);
    assert_eq!((kind.as_str(), subject.chars().count()), ("note", 48));
    assert_eq!(statement, long);
    assert!(teach("   ").is_none());
    assert_eq!(teach("x").unwrap().source.as_deref(), Some("user_direct"));
}

fn app() -> (App, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = crate::ui::app();
    crate::workshops::install_fixture(
        app.world_mut(),
        dir.path().join("sources.json"),
        &[("authority-a", "Studio")],
    );
    // Settings is about the Studio. The fixture runs no worker, so the
    // reads wait for each test to answer them.
    app.world_mut()
        .resource_mut::<crate::workshops::Workshops>()
        .unwrap()
        .bindings
        .insert(SurfaceId::Settings, Binding::new("authority-a".into()));
    app.world_mut().insert_resource(Viewport::new(1280., 900.));
    app.update();
    (app, dir)
}

fn state(w: &World) -> &State {
    w.resource::<Slot>().unwrap().0.as_ref().unwrap()
}

/// Answer the queued reads as the daemon would.
fn answer(w: &mut World) {
    for command in take_commands(w) {
        let result = Ok(match &command.kind {
            Kind::Profiles => Response::Profiles(profiles()),
            Kind::Context(user) => {
                assert_eq!(user.as_deref(), Some("user:default"));
                Response::Context(context())
            }
            Kind::Nodes => Response::Nodes(LocusNodesListResponse {
                retrieved: 2,
                nodes: vec![
                    node("old", "2026-11-01T10:00:00Z", "An older chat"),
                    node(
                        "new",
                        "2026-12-01T10:00:00Z",
                        "Planned the profile\nwith rndr",
                    ),
                ],
            }),
            _ => continue,
        });
        apply(w, Update { command, result });
    }
}

fn show(app: &mut App, mode: Mode) {
    let s = app
        .world_mut()
        .resource_mut::<Slot>()
        .unwrap()
        .0
        .as_mut()
        .unwrap();
    s.mode = mode;
    s.redraw = true;
    app.update();
}

fn state_mut(w: &mut World) -> &mut State {
    w.resource_mut::<Slot>().unwrap().0.as_mut().unwrap()
}

/// Memories from two sessions: `a` with three, the newest, and `b` with one.
fn sessions() -> Vec<LocusNodeSummary> {
    let at = |key: &str, session: &str, when: &str| {
        let mut n = node(key, when, &format!("Memory {key}"));
        n.session_id = session.into();
        n
    };
    vec![
        at("a1", "a", "2026-12-01T09:00:00Z"),
        at("a2", "a", "2026-12-01T10:00:00Z"),
        at("a3", "a", "2026-12-01T11:00:00Z"),
        at("b1", "b", "2026-11-20T10:00:00Z"),
    ]
}

/// One note written in session `a`, and one on its own.
fn notes() -> Vec<VaultNoteSummary> {
    let note = |path: &str, title: &str, tags: &[&str]| VaultNoteSummary {
        path: path.into(),
        title: title.into(),
        modified_at_utc: chrono::Utc::now(),
        kind: "note".into(),
        tags: tags.iter().map(|t| t.to_string()).collect(),
    };
    vec![
        note("plans/profile.md", "Profile plan", &["chat:a", "design"]),
        note("ideas.md", "Ideas", &[]),
    ]
}

fn bundle_json() -> Value {
    json!({
        "format_version": 1,
        "profile_id": "user:work",
        "display_name": "Work",
        "exported_at": "2026-12-01T10:00:00Z",
        "identity": {"user_id": "user:work", "channel_id": "default", "identity_context": {}},
        "locus": {"profile_slug": "work", "sessions": [], "node_count": 0}
    })
}

/// Forge work in two projects; the launch mentions Sam.
fn work() -> Value {
    json!([
        {"id": "w1", "title": "Ship the launch page", "brief": "Sam wants it before Friday",
         "human_phase": "in_review", "target": {"kind": "git", "repo_path": "/code/launch"},
         "updated_at": "2026-12-04T10:00:00Z"},
        {"id": "w2", "title": "Write the press note", "brief": "",
         "human_phase": "draft", "target": {"kind": "git", "repo_path": "/code/launch"},
         "updated_at": "2026-12-02T10:00:00Z"},
        {"id": "w3", "title": "Split the engine crate", "brief": "",
         "human_phase": "running", "target": {"kind": "git", "repo_path": "/code/medousa"},
         "updated_at": "2026-11-20T10:00:00Z"}
    ])
}

/// The profile open on its space, with everything answered.
fn open_space() -> (App, tempfile::TempDir) {
    open_space_with(work(), notes())
}

/// The profile open on its space, with this work and these notes.
fn open_space_with(work: Value, notes: Vec<VaultNoteSummary>) -> (App, tempfile::TempDir) {
    open_space_from(context(), sessions(), work, notes)
}

/// The profile open on its space, with everything answered as given.
fn open_space_from(
    context: Value,
    sessions: Vec<LocusNodeSummary>,
    work: Value,
    notes: Vec<VaultNoteSummary>,
) -> (App, tempfile::TempDir) {
    let (mut app, dir) = app();
    answer(app.world_mut());
    answer(app.world_mut());
    press(&mut app, OPEN);
    for _ in 0..2 {
        for command in take_commands(app.world_mut()) {
            let result = Ok(match &command.kind {
                Kind::Profiles => Response::Profiles(profiles()),
                Kind::Context(_) => Response::Context(context.clone()),
                Kind::Nodes => Response::Nodes(LocusNodesListResponse {
                    retrieved: sessions.len(),
                    nodes: sessions.clone(),
                }),
                Kind::Notes => Response::Notes(VaultNotesListResponse {
                    notes: notes.clone(),
                    vault_generation: None,
                    next_cursor: None,
                    truncated: false,
                    reset_required: false,
                }),
                Kind::Work => Response::Work(work.clone()),
                _ => continue,
            });
            apply(app.world_mut(), Update { command, result });
        }
    }
    app.update();
    app.update();
    (app, dir)
}

/// A few frames, with flights as cuts: enough for everything to land.
fn land(app: &mut App) {
    rndr_core::publish_system_appearance(
        app.world_mut(),
        rndr_core::SystemAppearance {
            dark: Some(true),
            reduced_motion: true,
            ..Default::default()
        },
    );
    for _ in 0..6 {
        rndr_paint::frame(app);
    }
}

fn labels(app: &App) -> Vec<String> {
    let all = app.world().query::<Label>();
    all.iter().map(|(_, l)| l.text.clone()).collect()
}

fn says(app: &App, words: &str) -> bool {
    labels(app).iter().any(|l| l == words)
}

/// The control that does what `is` picks out.
fn doing(app: &App, is: impl Fn(&Action) -> bool) -> Option<u64> {
    let actions = &state(app.world()).actions;
    actions.iter().find(|(_, a)| is(a)).map(|(id, _)| *id)
}

fn press(app: &mut App, id: u64) {
    let host = HostIntent::Command(id);
    let w = app.world_mut();
    assert!(crate::surfaces::action(w, &host) || action(w, &host));
    app.update();
}

#[test]
fn the_rail_avatar_opens_the_profile_with_what_medousa_knows() {
    let (mut app, _dir) = app();
    // The rail learns the person's name before the profile ever opens.
    answer(app.world_mut());
    answer(app.world_mut());
    app.update();
    let w = app.world();
    assert_eq!(state(w).name().as_deref(), Some("Dee Vaz"));
    assert!(
        state(w).nodes.is_none(),
        "memories wait for the profile to open"
    );
    let rail = crate::surfaces::rail(w).unwrap();
    let children = &w.get::<Children>(rail).unwrap().list;
    let avatar = state(w).avatar;
    assert_eq!(
        children[children.len() - 2],
        avatar,
        "the avatar sits just above Settings"
    );
    assert!(
        w.has::<Hidden>(state(w).glyph),
        "initials replace the glyph"
    );
    // The initials sit on a small version of the person's orb, in the
    // accent until their memories are read.
    let orb = children_of(w, state(w).face)[0];
    assert_eq!(w.get::<EffectSlot>(orb).map(|e| e.id), Some(avatar::AVATAR));
    let initials = children_of(w, orb)[0];
    assert_eq!(w.get::<Label>(initials).unwrap().text, "DV");
    let face = space::face_now(w);
    let accent = w
        .resource::<rndr_ui::UiTheme>()
        .unwrap()
        .color(rndr_ui::Token::Accent);
    assert_eq!(face[0][..3], [accent.r, accent.g, accent.b]);

    press(&mut app, OPEN);
    assert_eq!(crate::surfaces::active(app.world()), SurfaceId::Profile);
    answer(app.world_mut());
    show(&mut app, Mode::List);
    let s = state(app.world());
    assert_eq!(s.nodes.as_ref().unwrap()[0].sync_key, "new", "newest first");
    let felt = space::face_now(app.world());
    assert_ne!(felt, face, "the orb takes how memories felt");
    assert!(s.switch.is_some(), "two profiles offer a switch");
    let wash = children_of(app.world(), avatar)[0];
    assert!(
        !app.world().has::<Hidden>(wash),
        "the avatar shows it is current"
    );

    // Selecting a person opens the card; correcting prefills the field.
    let sam = s
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Select(Selected::Entry(id)) if id == "contact:c1"))
        .map(|(id, _)| *id)
        .unwrap();
    press(&mut app, sam);
    let s = state(app.world());
    assert_eq!(s.selected, Some(Selected::Entry("contact:c1".into())));
    let correct = s
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Correct(_)))
        .map(|(id, _)| *id)
        .unwrap();
    press(&mut app, correct);
    let s = state(app.world());
    let field = s.teach.unwrap();
    assert_eq!(app.world().get::<Label>(field).unwrap().text, "Sam is my ");
}

#[test]
fn remembering_sends_the_resolved_user_and_reloads() {
    let (mut app, _dir) = app();
    answer(app.world_mut());
    answer(app.world_mut());
    press(&mut app, OPEN);
    answer(app.world_mut());
    answer(app.world_mut());
    run(app.world_mut(), Action::Asking(false));
    app.update();
    let field = state(app.world()).teach.unwrap();
    app.world_mut().get_mut::<Label>(field).unwrap().text = "Sam is my manager".into();
    app.update();
    run(app.world_mut(), Action::Remember);
    let commands = take_commands(app.world_mut());
    let [command] = &commands[..] else {
        panic!("one remember request")
    };
    let Kind::Remember(r) = &command.kind else {
        panic!("a remember request")
    };
    assert_eq!(r.user_id.as_deref(), Some("user:default"));
    assert_eq!(r.fact_kind, "person");
    let command = commands.into_iter().next().unwrap();
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Remembered(IdentityRememberResponse {
                committed: true,
                requires_confirmation: false,
                proposal_ids: vec![],
                digest_preview: None,
                message: String::new(),
            })),
        },
    );
    app.update();
    let s = state(app.world());
    assert_eq!(s.notice.as_deref(), Some("Remembered."));
    assert!(s.profiles_read.is_some(), "the profile reloads");
    let field = s.teach.unwrap();
    assert!(app.world().get::<Label>(field).unwrap().text.is_empty());
}

#[test]
fn stale_answers_and_another_workshop_leave_the_profile_alone() {
    let (mut app, _dir) = app();
    let stale = take_commands(app.world_mut());
    assert_eq!(stale.len(), 1);
    // A newer read replaces the one in flight.
    {
        let s = app
            .world_mut()
            .resource_mut::<Slot>()
            .unwrap()
            .0
            .as_mut()
            .unwrap();
        s.profiles_read = None;
        s.refresh();
    }
    for command in stale {
        apply(
            app.world_mut(),
            Update {
                command,
                result: Ok(Response::Profiles(profiles())),
            },
        );
    }
    assert!(
        state(app.world()).profiles.is_none(),
        "an old answer is dropped"
    );
    answer(app.world_mut());
    answer(app.world_mut());
    assert!(state(app.world()).context.is_some());
    // Pointing Settings at another workshop starts over.
    let w = app.world_mut();
    let mut binding = crate::workshops::binding(w, SurfaceId::Settings).unwrap();
    binding.select("authority-b".into());
    w.resource_mut::<crate::workshops::Workshops>()
        .unwrap()
        .bindings
        .insert(SurfaceId::Settings, binding);
    app.update();
    let s = state(app.world());
    assert!(s.context.is_none() && s.entries.is_empty());
    assert!(s.profiles_read.is_some(), "the new workshop is read");
}

#[test]
fn opening_a_memory_reads_its_session_and_shows_how_it_felt() {
    let (mut app, _dir) = open_space();
    space::go(
        state_mut(app.world_mut()),
        space::Level::Item(space::Thing::Memory("a2".into())),
    );
    // The session's own memories are read past the newest 200.
    let commands = take_commands(app.world_mut());
    let [command] = &commands[..] else {
        panic!("one session read")
    };
    assert!(matches!(&command.kind, Kind::Session(id) if id == "a"));
    let mut older = node("a0", "2026-10-01T10:00:00Z", "Where it began");
    older.session_id = "a".into();
    apply(
        app.world_mut(),
        Update {
            command: commands.into_iter().next().unwrap(),
            result: Ok(Response::Nodes(LocusNodesListResponse {
                retrieved: 1,
                nodes: vec![older],
            })),
        },
    );
    land(&mut app);
    let s = state(app.world());
    let lately = space::groups_of(s, space::Region::Lately);
    assert!(lately[0].1.contains(&"Where it began".into()), "{lately:?}");
    assert_eq!(
        s.selected,
        Some(Selected::Memory("a2".into())),
        "its card opens"
    );
    // How it felt: a bar for each part but ψ, in that part's colour. The
    // card stays as it is from frame to frame, so its bars are drawn.
    let bars = |app: &App| -> Vec<(Entity, String, Option<Color>)> {
        let w = app.world();
        w.entities_with::<AccessMark>()
            .into_iter()
            .filter(|e| w.get::<AccessMark>(*e).map(|m| m.0) == Some(AccessRole::ProgressIndicator))
            .map(|e| {
                let name = w
                    .get::<Semantics>(e)
                    .and_then(|s| s.name.clone())
                    .unwrap_or_default();
                let fill = rndr_core::children_of(w, e)
                    .into_iter()
                    .find(|c| !w.has::<Hidden>(*c))
                    .and_then(|c| w.get::<Color>(c).copied());
                (e, name, fill)
            })
            .collect()
    };
    let before = bars(&app);
    app.update();
    assert_eq!(bars(&app), before, "the card isn't built again every frame");
    let ui = app.world().resource::<rndr_ui::UiTheme>().unwrap();
    for (k, part) in space::PARTS[..4].iter().enumerate() {
        let hue = ui.color(space::HUES[k]);
        assert!(
            before
                .iter()
                .any(|(_, name, fill)| name == part && *fill == Some(hue)),
            "{part} in its colour: {before:?}"
        );
    }
}

fn pointer(app: &mut App, at: [f32; 2], pressed: bool, down: bool, released: bool) {
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.pointer.position = at;
    input.pointer.press_at = pressed.then_some(at).or(input.pointer.press_at);
    input.pointer.pressed = pressed;
    input.pointer.down = down;
    input.pointer.released = released;
    input.pointer.button = PointerButton::Left;
    app.update();
}

fn blank() -> (App, tempfile::TempDir) {
    open_space_from(
        json!({"graph_depth_used": 1, "user": {"user_id": "user:default"}}),
        vec![],
        json!([]),
        vec![],
    )
}

#[test]
fn a_new_profile_suggests_what_to_tell_and_choosing_one_starts_the_bar() {
    let (mut app, _dir) = blank();
    land(&mut app);
    let s = state(app.world());
    assert!(s.space.fresh, "nothing known yet");
    assert!(s.asking);
    assert!(says(&app, "Nothing here yet. Tell Medousa about:"));
    // Choosing a suggestion turns the bar to Tell and starts the sentence.
    let manager = doing(
        &app,
        |a| matches!(a, Action::Correct(t) if t == "My manager is "),
    );
    press(&mut app, manager.expect("a suggestion"));
    app.update();
    let s = state(app.world());
    assert!(!s.asking);
    assert_eq!(s.teach_text, "My manager is ");
    let field = s.teach.expect("the tell field");
    assert_eq!(
        app.world().get::<Label>(field).unwrap().text,
        "My manager is "
    );

    let (mut app, _dir) = open_space();
    land(&mut app);
    assert!(!state(app.world()).space.fresh);
    assert!(says(&app, "Scroll to explore"));
}

/// The nearest of `e`'s ancestors that floats as glass.
fn glass_over(w: &World, e: Entity) -> Option<Entity> {
    let mut at = w.get::<Parent>(e)?.entity;
    while !w.has::<BackdropBlur>(at) {
        at = w.get::<Parent>(at)?.entity;
    }
    Some(at)
}

#[test]
fn the_orb_fills_the_page_and_the_bar_floats_on_it_dark_by_day_too() {
    let (mut app, _dir) = open_space();
    land(&mut app);
    let w = app.world();
    let s = state(w);
    assert!(s.ask.is_some() && s.teach.is_none(), "it asks first");
    let page = *w.get::<Rect>(s.root).unwrap();
    let margin = crate::ui::chrome::FRAME_MARGIN;
    assert_eq!(s.space.size, [page.w - margin, page.h], "edge to edge");
    // Its dock's margins let the orb take the pointer.
    let bar = glass_over(w, s.ask.unwrap()).expect("glass");
    let dock = w.get::<Parent>(bar).unwrap().entity;
    assert!(w.has::<Absolute>(dock) && w.has::<PointerPassThrough>(dock));
    assert!(
        doing(&app, |a| matches!(a, Action::Visit(_))).is_none(),
        "outside, there's nowhere further out to go"
    );
    run(app.world_mut(), Action::Asking(false));
    land(&mut app);
    let s = state(app.world());
    assert!(s.teach.is_some() && s.ask.is_none(), "one field at a time");

    // The same card and controls by day as by night.
    space::go(
        state_mut(app.world_mut()),
        space::Level::Item(space::Thing::Work("w1".into())),
    );
    land(&mut app);
    fn inks(app: &App) -> Vec<(String, Option<Color>)> {
        let w = app.world();
        let mut left = state(w).over.clone();
        let mut out = vec![];
        while let Some(e) = left.pop() {
            left.extend(children_of(w, e));
            if let Some(l) = w.get::<Label>(e) {
                out.push((l.text.clone(), l.color));
            }
        }
        out
    }
    let night = inks(&app);
    assert!(night.iter().any(|(l, _)| l == "Ship the launch page"));
    let light = |app: &mut App| {
        rndr_core::publish_system_appearance(
            app.world_mut(),
            rndr_core::SystemAppearance {
                dark: Some(false),
                reduced_motion: true,
                ..Default::default()
            },
        );
        for _ in 0..6 {
            rndr_paint::frame(app);
        }
    };
    light(&mut app);
    assert_eq!(inks(&app), night, "nothing on the orb changes colour");
}

#[test]
fn a_thread_card_lists_everything_in_it_and_asking_finds_things() {
    use space::{Level, Region, Thing};
    let (mut app, _dir) = open_space_with(many_tasks(30), vec![]);
    land(&mut app);
    space::ask(state_mut(app.world_mut()), "repo0");
    land(&mut app);
    assert!(says(&app, "Project"));
    assert!(says(&app, "10 pieces of work"));
    for n in (0..30).step_by(3) {
        let id = format!("w{n}");
        let open = doing(
            &app,
            |a| matches!(a, Action::Visit(Level::Item(Thing::Work(w))) if *w == id),
        );
        assert!(open.is_some(), "Task {n} is a click away");
    }

    let (mut app, _dir) = open_space();
    land(&mut app);
    space::ask(state_mut(app.world_mut()), "  sam ");
    land(&mut app);
    let sam = Selected::Entry("contact:c1".into());
    assert_eq!(state(app.world()).selected, Some(sam.clone()));
    // Sam's card says where else Sam shows up, and leads there.
    assert_eq!(
        space::also(state(app.world()), &sam),
        [(
            "Ship the launch page · launch".to_string(),
            Thing::Work("w1".into())
        )]
    );
    let across = doing(
        &app,
        |a| matches!(a, Action::Visit(Level::Item(Thing::Work(id))) if id == "w1"),
    );
    press(&mut app, across.expect("the card offers the project"));
    land(&mut app);
    assert_eq!(
        state(app.world()).selected,
        Some(Selected::Work("w1".into()))
    );
    assert!(says(&app, "In review"), "the card names the work's stage");
    let names: Vec<String> = space::crumbs(state(app.world()))
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(names, ["Memories", "launch", "Ship the launch page"]);

    space::ask(state_mut(app.world_mut()), "kites");
    land(&mut app);
    assert!(says(
        &app,
        "Medousa doesn't know anything about “kites” yet."
    ));

    // People gather by how they relate, projects by repository.
    let groups = |r| -> Vec<String> {
        let all = space::groups_of(state(app.world()), r);
        all.into_iter().map(|g| g.0).collect()
    };
    assert_eq!(groups(Region::People), ["Work", "Others", "Connections"]);
    assert_eq!(groups(Region::Projects), ["launch", "medousa"]);
}

fn many_tasks(n: usize) -> Value {
    Value::Array(
        (0..n)
            .map(|i| {
                json!({"id": format!("w{i}"), "title": format!("Task {i}"), "brief": "",
                       "human_phase": "running",
                       "target": {"kind": "git", "repo_path": format!("/code/repo{}", i % 3)},
                       "updated_at": "2026-12-01T10:00:00Z"})
            })
            .collect(),
    )
}

#[test]
#[ignore = "GPU capture of the profile"]
fn profile_visual_acceptance() {
    let (mut app, _dir) = app();
    answer(app.world_mut());
    answer(app.world_mut());
    press(&mut app, OPEN);
    answer(app.world_mut());
    answer(app.world_mut());
    show(&mut app, Mode::List);
    run(
        app.world_mut(),
        Action::Select(Selected::Memory("new".into())),
    );
    crate::ui::visual_tests::render_sized(&mut app, "profile", 1280, 860);
}

#[test]
fn notes_and_sessions_sit_lately_in_the_order_they_happened() {
    let (mut app, _dir) = open_space();
    let s = state(app.world());
    let lately = space::groups_of(s, space::Region::Lately);
    assert_eq!(
        lately.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(),
        ["Memory a3", "Memory b1"]
    );
    assert!(
        lately[0].1.contains(&"Profile plan".to_string()),
        "the chat: tag ties the note to its session"
    );
    assert_eq!(
        space::groups_of(s, space::Region::Notes),
        [("Notes".to_string(), vec!["Ideas".to_string()])],
        "a note of its own sits with your notes"
    );
    // Asking for the note opens its card.
    space::ask(state_mut(app.world_mut()), "profile plan");
    assert_eq!(
        state(app.world()).selected,
        Some(Selected::Note("plans/profile.md".into()))
    );
    // The list shows notes too.
    show(&mut app, Mode::List);
    assert!(
        state(app.world())
            .actions
            .values()
            .any(|a| matches!(a, Action::Select(Selected::Note(p)) if p == "ideas.md"))
    );
}

#[test]
fn looking_for_a_feeling_says_how_many_memories_had_it() {
    let (mut app, _dir) = open_space();
    // Every fixture memory felt most like stability.
    run(app.world_mut(), Action::Felt(Some(1)));
    land(&mut app);
    assert!(says(&app, "No memory felt mostly like Friction"));
    run(app.world_mut(), Action::Felt(Some(0)));
    land(&mut app);
    assert!(says(&app, "4 memories felt mostly like Stability"));
    let all = doing(&app, |a| matches!(a, Action::Felt(None)));
    press(&mut app, all.expect("a way to show the rest again"));
    land(&mut app);
    assert!(says(&app, "Scroll to explore"));
}

#[test]
fn profile_files_read_as_bundles_and_names_become_file_names() {
    let plain = serde_json::to_vec(&bundle_json()).unwrap();
    assert_eq!(bundle(&plain).unwrap().display_name, "Work");
    let wrapped = serde_json::to_vec(&json!({"bundle": bundle_json()})).unwrap();
    assert_eq!(bundle(&wrapped).unwrap().profile_id, "user:work");
    assert!(bundle(b"not json").is_err());
    assert!(bundle(br#"{"hello": 1}"#).is_err());
    assert_eq!(file_label("Dee's Work!", "user:x"), "dee-s-work");
    assert_eq!(file_label("  ", "user:abc123456"), "userabc1");
}

#[test]
fn exporting_saves_the_active_profile_and_importing_asks_first() {
    let (mut app, _dir) = open_space();
    run(app.world_mut(), Action::Export);
    let commands = take_commands(app.world_mut());
    assert!(matches!(
        &commands[..],
        [Command { kind: Kind::Export(id, label), .. }] if id == "user:default" && label == "personal"
    ));
    let command = commands.into_iter().next().unwrap();
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Exported(true)),
        },
    );
    assert_eq!(
        state(app.world()).notice.as_deref(),
        Some("Exported your profile.")
    );

    run(app.world_mut(), Action::Import);
    let command = take_commands(app.world_mut()).into_iter().next().unwrap();
    assert!(matches!(command.kind, Kind::Pick), "choose a file first");
    let preview = ImportUserProfileResponse {
        dry_run: true,
        profile_id: "user:work".into(),
        created_profile: true,
        identity_user_imported: true,
        contacts_imported: 2,
        relationships_imported: 1,
        locus_nodes_imported: 40,
        locus_sessions_touched: 3,
        message: String::new(),
    };
    let bundle: ProfileExportBundle = serde_json::from_value(bundle_json()).unwrap();
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Picked(Some((Box::new(bundle), preview.clone())))),
        },
    );
    app.update();
    assert!(state(app.world()).pending.is_some(), "nothing imports yet");
    assert!(take_commands(app.world_mut()).is_empty());
    let shown = app.world().query::<Label>().iter().any(|(_, l)| {
        l.text
            .contains("adds 2 people, 1 connection and 40 memories as a new profile")
    });
    assert!(shown, "the dry run says what importing adds");

    run(app.world_mut(), Action::ConfirmImport);
    let command = take_commands(app.world_mut()).into_iter().next().unwrap();
    assert!(matches!(command.kind, Kind::Import(_)));
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Imported(ImportUserProfileResponse {
                dry_run: false,
                message: "Imported Work.".into(),
                ..preview
            })),
        },
    );
    let s = state(app.world());
    assert_eq!(s.notice.as_deref(), Some("Imported Work."));
    assert!(s.pending.is_none());
    assert!(s.profiles_read.is_some(), "everything is read again");
}

fn escape_anywhere(app: &mut App) {
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.keys = vec![KeyEvent::named(NamedKey::Escape, Modifiers::default())];
    app.update();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .keys
        .clear();
    land(app);
}

#[test]
fn there_is_always_a_way_back_out() {
    use space::{Group, Level, Region, Thing};
    let (mut app, _dir) = open_space();
    land(&mut app);
    let memory = Level::Item(Thing::Memory("a2".into()));
    let launch = Level::Group(Group {
        region: Region::Projects,
        key: "launch".into(),
    });
    let level = |app: &App| state(app.world()).space.level.clone();
    let visit = |app: &mut App, to: &Level| {
        space::go(state_mut(app.world_mut()), to.clone());
        take_commands(app.world_mut());
        land(app);
    };

    // The card's × goes out, as Escape does.
    visit(&mut app, &memory);
    let close = doing(&app, |a| matches!(a, Action::Close));
    press(&mut app, close.expect("the card has its ×"));
    land(&mut app);
    assert_eq!(level(&app), Level::All);
    assert_eq!(state(app.world()).selected, None, "and the card closes");

    // The breadcrumb leads back out too.
    visit(&mut app, &launch);
    let out = doing(&app, |a| matches!(a, Action::Visit(Level::All)));
    press(&mut app, out.expect("a way back to them all"));
    land(&mut app);
    assert_eq!(level(&app), Level::All);

    // Escape goes out whatever has the keys, except the bar.
    visit(&mut app, &launch);
    let ask = state(app.world()).ask.expect("the bar");
    app.world_mut().resource_mut::<Focus>().unwrap().entity = Some(ask);
    escape_anywhere(&mut app);
    assert_eq!(level(&app), launch, "typing keeps you where you are");
    app.world_mut().resource_mut::<Focus>().unwrap().entity = None;
    escape_anywhere(&mut app);
    assert_eq!(level(&app), Level::All);

    // The mouse's back button and ⌘[ go back to where you just were, such as
    // across from a card's "Also shows up in".
    visit(&mut app, &launch);
    visit(&mut app, &memory);
    visit(&mut app, &Level::Item(Thing::Work("w3".into())));
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.pointer.pressed = true;
    input.pointer.button = PointerButton::Other(8);
    app.update();
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.pointer.pressed = false;
    input.pointer.button = PointerButton::Left;
    land(&mut app);
    assert_eq!(level(&app), memory);
    let platform = app
        .world()
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let modifiers = Modifiers {
        super_key: platform == Platform::Mac,
        ctrl: platform != Platform::Mac,
        ..Default::default()
    };
    app.world_mut().resource_mut::<Input>().unwrap().keys =
        vec![KeyEvent::character('[', modifiers)];
    app.update();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .keys
        .clear();
    land(&mut app);
    assert_eq!(level(&app), launch, "and back again before that");
}

#[test]
fn a_memory_card_shows_what_the_memory_holds() {
    use space::{Level, Thing};
    let (mut app, _dir) = open_space();
    land(&mut app);
    space::go(
        state_mut(app.world_mut()),
        Level::Item(Thing::Memory("a2".into())),
    );
    app.update();
    let stored: Vec<Command> = take_commands(app.world_mut())
        .into_iter()
        .filter(|c| matches!(&c.kind, Kind::Stored(k) if k == "a2"))
        .collect();
    let [command] = <[Command; 1]>::try_from(stored)
        .ok()
        .expect("one read of how it's stored");
    assert!(labels(&app).iter().any(|l| l == "Reading what it holds…"));
    let raw = r#"⊕⟨ ⏣0{ trigger: manual, semantic_links: [{ rel: "depends_on", target: "node:a1", confidence: 0.9 }, { rel: "applies_to", target: "src/parser.rs", confidence: 0.9 }] } ⟩
⦿⟨ ⏣0{ tier: raw, session_id: "a" } ⟩
◈⟨ ⏣0{ memory_kind(.99): "decision", summary(.98): "Memory a2", repo_id(.99): "repo-1", dedupe_key(.99): "dk", author_agent(.99): "coder", paths(.98): ["src/parser.rs"], symbols(.4): ["Parser::value"] } ⟩
⍉⟨ ⏣0{ rho: 0.9, kappa: 0.9, psi: 2.9 } ⟩"#;
    let detail = LocusNodeDetailResponse {
        node: state(app.world())
            .nodes
            .iter()
            .flatten()
            .find(|n| n.sync_key == "a2")
            .cloned()
            .unwrap(),
        raw: raw.into(),
    };
    apply(
        app.world_mut(),
        Update {
            command,
            result: Ok(Response::Stored(detail)),
        },
    );
    land(&mut app);
    let shown = labels(&app);
    for want in [
        "What it holds",
        "Kind",
        "decision",
        "Files",
        "src/parser.rs",
        "In the code · not sure",
        "Connected to",
        "Applies to: src/parser.rs",
        "How it felt",
        "Show how it's stored",
    ] {
        assert!(shown.iter().any(|l| l == want), "the card shows {want:?}");
    }
    for hidden in [
        "Repo id",
        "repo-1",
        "Dedupe key",
        "Author agent",
        "Summary",
        "Reading what it holds…",
    ] {
        assert!(
            !shown.iter().any(|l| l == hidden),
            "the card leaves out {hidden:?}"
        );
    }
    // The stored form shows on asking, as it is.
    let s = state(app.world());
    let show = s
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Stored(Some(_))))
        .map(|(id, _)| *id)
        .unwrap();
    press(&mut app, show);
    land(&mut app);
    assert!(labels(&app).iter().any(|l| l == raw.trim()));
    assert!(labels(&app).iter().any(|l| l == "Hide how it's stored"));
    // A link to a memory Medousa has read leads to it.
    let to_a1 = state(app.world())
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Visit(Level::Item(Thing::Memory(k))) if k == "a1"))
        .map(|(id, _)| *id)
        .expect("the linked memory is a way across");
    press(&mut app, to_a1);
    land(&mut app);
    assert_eq!(
        state(app.world()).space.level,
        Level::Item(Thing::Memory("a1".into()))
    );

    // An engine that can't say how a memory's stored leaves the card as it was.
    app.update();
    let commands = take_commands(app.world_mut());
    let command = commands
        .into_iter()
        .find(|c| matches!(&c.kind, Kind::Stored(k) if k == "a1"))
        .expect("the next memory is read too");
    apply(
        app.world_mut(),
        Update {
            command,
            result: Err("404 Not Found".into()),
        },
    );
    land(&mut app);
    let shown = labels(&app);
    assert!(shown.iter().any(|l| l == "How it felt"));
    assert!(
        !shown
            .iter()
            .any(|l| l == "What it holds" || l == "Reading what it holds…")
    );
    app.update();
    assert!(
        !take_commands(app.world_mut())
            .iter()
            .any(|c| matches!(&c.kind, Kind::Stored(_))),
        "and doesn't ask again"
    );
}

/// A memory Coder saved, as the engine stores it.
const STORED: &str = r#"⊕⟨ ⏣0{ trigger: manual, response_format: temporal_node, origin_session: "a", compression_depth: 1, parent_node: null, semantic_links: [{ rel: "depends_on", target: "node:a1", confidence: 0.900 }, { rel: "applies_to", target: "the profile space", confidence: 0.800 }], prime: { attractor_config: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84 }, context_summary: "decision: Memory a2", relevant_tier: raw, retrieval_budget: 12, semantic_tags: ["kind:decision"] } } ⟩
⦿⟨ ⏣0{ timestamp: "2026-12-01T10:00:00.000Z", tier: raw, session_id: "a", schema_version: "sttp-1.0", user_avec: { stability: 0.90, friction: 0.20, logic: 0.96, autonomy: 0.84, psi: 2.90 }, model_avec: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84, psi: 2.93 } } ⟩
◈⟨ ⏣0{
    memory_kind(.99): "decision",
    summary(.98): "Memory a2",
    observed_head(.99): "4b0ad6d1d",
    dedupe_key(.99): "4f1c",
    repo_id(.99): "repo-1",
    work_id(.99): "w1",
    branch(.99): "medousa/native-polish",
    environment_id(.99): "9a:g1",
    environment_generation(.99): 1,
    author_agent(.99): "coder",
    author_session(.99): "a",
    author_turn(.99): "t-3",
    author_attempt(.99): "1",
    details(.95): "Light the profile's glass from the same side as the space, so every lit edge agrees.",
    paths(.98): ["apps/medousa-native/src/profile_space.rs", "apps/medousa-native/src/profile_view.rs"],
    symbols(.5): ["glass_sheet"]
} ⟩
⍉⟨ ⏣0{ rho: 0.98, kappa: 0.99, psi: 2.93, compression_avec: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84, psi: 2.93 } } ⟩"#;

/// Answer any memory asked for as it's stored with [`STORED`].
fn answer_stored(app: &mut App) {
    for command in take_commands(app.world_mut()) {
        let Kind::Stored(key) = &command.kind else {
            continue;
        };
        let Some(node) = state(app.world())
            .nodes
            .iter()
            .flatten()
            .find(|n| &n.sync_key == key)
            .cloned()
        else {
            continue;
        };
        let raw = STORED.into();
        apply(
            app.world_mut(),
            Update {
                command,
                result: Ok(Response::Stored(LocusNodeDetailResponse { node, raw })),
            },
        );
    }
}

/// Types `words` and Return into whatever has the keyboard.
fn type_and_enter(app: &mut App, words: &str) {
    let mut keys: Vec<KeyEvent> = words
        .chars()
        .map(|c| KeyEvent::character(c, Modifiers::default()))
        .collect();
    keys.push(KeyEvent::named(NamedKey::Enter, Modifiers::default()));
    for key in keys {
        app.world_mut().resource_mut::<Input>().unwrap().keys = vec![key];
        app.update();
        let input = app.world_mut().resource_mut::<Input>().unwrap();
        input.keys.clear();
        app.update();
    }
}

#[test]
fn typing_a_question_and_return_flies_to_the_answer() {
    let (mut app, _dir) = open_space();
    land(&mut app);
    let ask = state(app.world()).ask.unwrap();
    request_focus(app.world_mut(), ask);
    app.update();
    type_and_enter(&mut app, "sam");
    land(&mut app);
    let sam = Selected::Entry("contact:c1".into());
    assert_eq!(state(app.world()).selected, Some(sam));
}
