use super::*;
use rndr_space::Level as Reached;
use space::{Group, Level, Region, Thing, orb};

/// The profile on its orb, with everything answered and flights as cuts.
fn open_orb() -> (App, tempfile::TempDir) {
    let (app, dir) = open_space();
    (enter_mode(app), dir)
}
fn enter_mode(mut app: App) -> App {
    still(&mut app, true);
    run(app.world_mut(), Action::Mode(Mode::Orb));
    settle(&mut app);
    app
}
fn still(app: &mut App, reduced_motion: bool) {
    rndr_core::publish_system_appearance(
        app.world_mut(),
        rndr_core::SystemAppearance {
            dark: Some(true),
            reduced_motion,
            ..Default::default()
        },
    );
}
/// A few frames, answering nothing: enough for the camera, the card and the
/// names to land.
fn settle(app: &mut App) {
    for _ in 0..6 {
        rndr_paint::frame(app);
    }
}
fn scroll(app: &mut App, by: f32) {
    let r = *app.world().get::<Rect>(orb_surface(app)).expect("laid out");
    let input = app.world_mut().resource_mut::<Input>().unwrap();
    input.pointer.position = [r.x + r.w / 2., r.y + r.h / 2.];
    input.scroll = [0., -by];
    app.update();
    app.world_mut().resource_mut::<Input>().unwrap().scroll = [0.; 2];
    settle(app);
}
fn orb_surface(app: &App) -> Entity {
    let slot = orb::view_of(app.world(), state(app.world())).slot();
    rndr_paint::pan_zoom::slot_entity(app.world(), slot).unwrap()
}
fn press_at(app: &mut App, at: [f32; 2]) {
    pointer(app, at, true, true, false);
    pointer(app, at, false, false, true);
    pointer(app, at, false, false, false);
    settle(app);
}
fn choose(app: &mut App, level: &Level) {
    let at = orb::pearl_at(app.world(), state(app.world()), level).expect("in view");
    press_at(app, at);
}
fn escape(app: &mut App) {
    app.world_mut().resource_mut::<Input>().unwrap().keys =
        vec![KeyEvent::named(NamedKey::Escape, Modifiers::default())];
    app.update();
    app.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .keys
        .clear();
    settle(app);
}
fn reached(app: &App) -> Reached {
    orb::view_of(app.world(), state(app.world())).travel.level()
}
fn level(app: &App) -> Level {
    state(app.world()).space.level.clone()
}
fn group(region: Region, key: &str) -> Level {
    Level::Group(Group {
        region,
        key: key.into(),
    })
}
fn crumbs(app: &App) -> Vec<String> {
    let steps = space::crumbs(state(app.world()));
    steps.into_iter().map(|(name, _)| name).collect()
}
fn threads(app: &App) -> Vec<Option<(String, Vec<String>)>> {
    orb::threads_of(state(app.world()))
}
fn thread(app: &App, name: &str) -> Vec<String> {
    let mut all = threads(app).into_iter().flatten();
    all.find(|t| t.0 == name).expect("a thread").1
}
fn thread_names(app: &App) -> Vec<String> {
    threads(app).into_iter().flatten().map(|t| t.0).collect()
}

#[test]
fn projects_and_sessions_are_threads_you_go_into_and_back_out_of() {
    let (mut app, _dir) = open_orb();
    assert_eq!(reached(&app), Reached::Outside);
    assert_eq!(crumbs(&app), ["Everything"]);
    let shown = threads(&app);
    // Its note was written just now, so this session shows from outside, and
    // the note comes before what was remembered earlier.
    let first = shown[0].clone().unwrap();
    assert_eq!(first.0, "Memory a3", "the last one touched");
    assert_eq!(
        first.1,
        ["Profile plan", "Memory a3", "Memory a2", "Memory a1"]
    );
    assert_eq!(
        thread(&app, "launch"),
        ["Ship the launch page", "Write the press note"]
    );
    // Both projects and both sessions, and what else is known.
    let names = thread_names(&app);
    assert!(names.contains(&"medousa".into()), "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("Memory a")), "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("Memory b")), "{names:?}");

    // Nothing is named or chosen from outside.
    assert!(orb::names_of(app.world(), state(app.world())).is_empty());
    scroll(&mut app, 400.);
    assert_eq!(reached(&app), Reached::Inside);
    let named: Vec<String> = orb::names_of(app.world(), state(app.world()))
        .into_iter()
        .map(|n| n.0)
        .collect();
    assert_eq!(named.len(), names.len(), "each thread is named: {named:?}");

    // A thread names its own pearls, and the camera stays among them.
    let launch = group(Region::Projects, "launch");
    choose(&mut app, &launch);
    assert_eq!(
        (level(&app), reached(&app)),
        (launch.clone(), Reached::Inside)
    );
    assert_eq!(crumbs(&app), ["Everything", "launch"]);
    let named: Vec<String> = orb::names_of(app.world(), state(app.world()))
        .into_iter()
        .map(|n| n.0)
        .collect();
    // Text measures about twice as wide here as it does drawn, so one may
    // not fit; pointing at its pearl names it all the same.
    let own = ["launch", "Ship the launch page", "Write the press note"];
    assert_eq!(named[0], "launch");
    assert!(named.iter().all(|n| own.contains(&n.as_str())), "{named:?}");
    for (id, title) in [("w1", own[1]), ("w2", own[2])] {
        let pearl = Level::Item(Thing::Work(id.into()));
        let at = orb::pearl_at(app.world(), state(app.world()), &pearl).unwrap();
        pointer(&mut app, at, false, false, false);
        settle(&mut app);
        let names = orb::names_of(app.world(), state(app.world()));
        assert!(names.iter().any(|n| n.0 == title), "{title}: {names:?}");
    }

    // A pearl opens the card the space does.
    let page = Level::Item(Thing::Work("w1".into()));
    choose(&mut app, &page);
    assert_eq!(level(&app), page);
    assert!(matches!(reached(&app), Reached::Focused(_)));
    let s = state(app.world());
    assert_eq!(s.selected, Some(Selected::Work("w1".into())));
    assert!(s.card.is_some_and(|e| app.world().is_alive(e)));
    assert_eq!(
        crumbs(&app),
        ["Everything", "launch", "Ship the launch page"]
    );

    // And back out, a level at a time.
    escape(&mut app);
    assert_eq!((level(&app), reached(&app)), (launch, Reached::Inside));
    assert_eq!(state(app.world()).selected, None);
    escape(&mut app);
    assert_eq!((level(&app), reached(&app)), (Level::All, Reached::Inside));
    escape(&mut app);
    assert_eq!(reached(&app), Reached::Outside);
}

#[test]
fn its_tab_shows_it_and_the_others_leave_it() {
    let (mut app, _dir) = open_space();
    still(&mut app, true);
    assert_eq!(state(app.world()).mode, Mode::Space, "to start with");
    for (tab, mode) in [
        ("Orb", Mode::Orb),
        ("List", Mode::List),
        ("Orb", Mode::Orb),
        ("Space", Mode::Space),
    ] {
        settle(&mut app);
        let w = app.world();
        let label = w
            .query::<Label>()
            .into_iter()
            .find(|(e, l)| l.text == tab && rndr_core::interaction_visible(w, *e))
            .map(|(e, _)| e)
            .expect(tab);
        let r = *w.get::<Rect>(label).unwrap();
        press_at(&mut app, [r.x + r.w / 2., r.y + r.h / 2.]);
        assert_eq!(state(app.world()).mode, mode, "{tab}");
    }
}

#[test]
fn a_pearl_chosen_from_among_the_threads_goes_back_there() {
    let (mut app, _dir) = open_orb();
    scroll(&mut app, 400.);
    let page = Level::Item(Thing::Work("w1".into()));
    choose(&mut app, &page);
    assert_eq!(level(&app), page);
    // Closing its card is the way out too.
    run(app.world_mut(), Action::Close);
    settle(&mut app);
    assert_eq!((level(&app), reached(&app)), (Level::All, Reached::Inside));
    // The breadcrumb leads to its thread, and scrolling out lets go of that
    // before it leaves the orb.
    choose(&mut app, &page);
    let launch = group(Region::Projects, "launch");
    run(app.world_mut(), Action::Visit(launch.clone()));
    settle(&mut app);
    assert_eq!((level(&app), reached(&app)), (launch, Reached::Inside));
    scroll(&mut app, -60.);
    assert_eq!((level(&app), reached(&app)), (Level::All, Reached::Inside));
    scroll(&mut app, -400.);
    assert_eq!(reached(&app), Reached::Outside);
}

#[test]
fn threads_and_pearls_keep_their_places_as_things_come_and_go() {
    let (mut app, _dir) = open_orb();
    scroll(&mut app, 400.);
    let page = Level::Item(Thing::Work("w1".into()));
    choose(&mut app, &page);
    let view = orb_surface(&app);
    let before = threads(&app);

    // Newer work in another project, and one piece of the launch gone.
    let s = state_mut(app.world_mut());
    let mut work = work().as_array().unwrap().clone();
    work.retain(|w| w["id"] != "w2");
    work.push(json!({"id": "w9", "title": "Tune the gauge", "brief": "",
        "human_phase": "running", "target": {"repo_path": "/code/launch"},
        "updated_at": "2026-12-05T10:00:00Z"}));
    s.work = Some(work);
    s.space.stale = true;
    settle(&mut app);
    let after = threads(&app);
    for (lane, (was, is)) in before.iter().zip(&after).enumerate() {
        let name = |t: &Option<(String, Vec<String>)>| t.as_ref().map(|t| t.0.clone());
        assert_eq!(name(was), name(is), "lane {lane}");
    }
    assert_eq!(
        thread(&app, "launch"),
        ["Ship the launch page", "Tune the gauge"],
        "the newcomer takes the place that was freed"
    );
    assert_eq!(level(&app), page, "what's open stays open");
    assert_eq!(orb_surface(&app), view, "in the same view");

    // The open one goes: its card closes and nothing takes its place.
    let s = state_mut(app.world_mut());
    s.work.as_mut().unwrap().retain(|w| w["id"] != "w1");
    s.space.stale = true;
    settle(&mut app);
    assert_eq!((level(&app), reached(&app)), (Level::All, Reached::Inside));
    assert_eq!(state(app.world()).selected, None);
}

#[test]
fn it_holds_still_while_the_window_is_in_the_background() {
    let (mut app, _dir) = open_orb();
    let paused = |app: &App| {
        orb::view_of(app.world(), state(app.world()))
            .travel
            .paused()
    };
    let look = |app: &mut App, focused: bool| {
        app.world_mut().insert_resource(rndr_core::WindowPhase {
            focused,
            ..rndr_core::WindowPhase::focused()
        });
        settle(app);
    };
    look(&mut app, true);
    assert!(!paused(&app));
    look(&mut app, false);
    assert!(paused(&app));
    look(&mut app, true);
    assert!(!paused(&app));
}

#[test]
fn asking_brings_in_what_does_not_show() {
    let (app, _dir) = open_space_with(many_tasks(30), vec![]);
    let mut app = enter_mode(app);
    let all: Vec<String> = threads(&app)
        .into_iter()
        .flatten()
        .flat_map(|t| t.1)
        .collect();
    assert!(!all.contains(&"Task 27".into()), "it starts out of sight");
    space::ask(state_mut(app.world_mut()), "Task 27");
    settle(&mut app);
    assert_eq!(level(&app), Level::Item(Thing::Work("w27".into())));
    assert!(matches!(reached(&app), Reached::Focused(_)));
    assert!(thread(&app, "repo0").contains(&"Task 27".into()));

    // A person's name reaches a thread that wasn't there, and a project's
    // or an area's name chooses a thread whole.
    space::ask(state_mut(app.world_mut()), "alex");
    settle(&mut app);
    assert_eq!(level(&app), Level::Item(Thing::Entry("contact:c2".into())));
    assert!(matches!(reached(&app), Reached::Focused(_)));
    space::ask(state_mut(app.world_mut()), "repo1");
    settle(&mut app);
    assert_eq!(level(&app), group(Region::Projects, "repo1"));
    space::ask(state_mut(app.world_mut()), "people");
    settle(&mut app);
    assert!(matches!(level(&app), Level::Group(g) if g.region == Region::People));
}

#[test]
fn the_space_and_the_orb_keep_the_same_place() {
    let (mut app, _dir) = open_space();
    still(&mut app, true);
    let memory = Level::Item(Thing::Memory("a2".into()));
    space::go(state_mut(app.world_mut()), memory.clone());
    settle(&mut app);
    let mut app = enter_mode(app);
    assert_eq!(level(&app), memory);
    assert!(matches!(reached(&app), Reached::Focused(_)));
    let surface = orb_surface(&app);
    run(app.world_mut(), Action::Mode(Mode::Space));
    settle(&mut app);
    let s = state(app.world());
    assert_eq!((s.mode, &s.space.level), (Mode::Space, &memory));
    assert_eq!(s.selected, Some(Selected::Memory("a2".into())));
    assert!(
        !rndr_core::interaction_visible(app.world(), surface),
        "put away while the space shows"
    );

    // What the list has open, too; and an area, which the orb doesn't have,
    // is everything.
    run(app.world_mut(), Action::Mode(Mode::List));
    run(app.world_mut(), Action::Select(Selected::Work("w3".into())));
    run(app.world_mut(), Action::Mode(Mode::Orb));
    settle(&mut app);
    assert_eq!(level(&app), Level::Item(Thing::Work("w3".into())));
    assert_eq!(orb_surface(&app), surface);
    run(app.world_mut(), Action::Mode(Mode::Space));
    space::go(state_mut(app.world_mut()), Level::Region(Region::People));
    run(app.world_mut(), Action::Mode(Mode::Orb));
    settle(&mut app);
    assert_eq!((level(&app), reached(&app)), (Level::All, Reached::Inside));
}

#[test]
fn every_thread_is_named_clear_of_the_others_and_of_the_glass() {
    for size in [[1280., 860.], [1728., 1040.], [1000., 700.], [760., 540.]] {
        for busy in [false, true] {
            let (app, _dir) = if busy {
                open_space_with(many_tasks(30), notes())
            } else {
                open_space()
            };
            let mut app = enter_mode(app);
            app.world_mut()
                .insert_resource(Viewport::new(size[0], size[1]));
            scroll(&mut app, 400.);
            // Off the orb, so nothing is named for being pointed at.
            pointer(&mut app, [1., 1.], false, false, false);
            settle(&mut app);
            let threads = thread_names(&app).len();
            let whole = names_hold(&app, size);
            if size[0] >= 1000. {
                assert_eq!(whole, threads, "each thread at {size:?}, busy {busy}");
            }
            let chosen = group(Region::Projects, if busy { "repo0" } else { "launch" });
            space::go(state_mut(app.world_mut()), chosen);
            settle(&mut app);
            let pearls = names_hold(&app, size);
            if size[0] >= 1000. {
                // Short names all fit; see above for longer ones.
                assert!(pearls >= if busy { 6 } else { 2 }, "its pearls at {size:?}");
            }
        }
    }
}

/// How many names show, none over another, over the glass or past the edge.
fn names_hold(app: &App, size: [f32; 2]) -> usize {
    let s = state(app.world());
    let names = orb::names_of(app.world(), s);
    let room = s.space.size;
    let glass = space::glass(s, room.map(f64::from))
        .map(|g| g.map(|v| v as f32))
        .map(|[x, y, w, h]| Rect { x, y, w, h });
    let hits = |a: &Rect, b: &Rect| {
        a.x + 1. < b.x + b.w && b.x + 1. < a.x + a.w && a.y + 1. < b.y + b.h && b.y + 1. < a.y + a.h
    };
    for (n, (said, r)) in names.iter().enumerate() {
        assert!(
            r.x >= -1. && r.y >= -1. && r.x + r.w <= room[0] + 1. && r.y + r.h <= room[1] + 1.,
            "{said:?} past the edge at {size:?}: {r:?}"
        );
        for g in &glass {
            assert!(!hits(r, g), "{said:?} under the glass at {size:?}: {r:?}");
        }
        for (other, o) in &names[n + 1..] {
            assert!(!hits(r, o), "{said:?} over {other:?} at {size:?}");
        }
    }
    names.len()
}

#[test]
fn work_without_an_id_does_not_stop_the_rest_showing() {
    let mut work = work().as_array().unwrap().clone();
    for title in ["One", "Two"] {
        work.push(
            json!({"title": title, "target": {"repo_path": "/code/launch"},
            "updated_at": "2026-12-06T10:00:00Z"}),
        );
    }
    let (app, _dir) = open_space_with(Value::Array(work), notes());
    let app = enter_mode(app);
    let scene = orb::view_of(app.world(), state(app.world())).scene();
    assert!(scene.point("work:w1").is_some() && scene.point("work:w3").is_some());
}

#[test]
fn a_new_profile_and_another_workshop_have_an_orb_too() {
    let (app, _dir) = blank();
    let mut app = enter_mode(app);
    assert!(thread_names(&app).is_empty());
    scroll(&mut app, 400.);
    assert_eq!(reached(&app), Reached::Inside);
    let fresh = orb::view_of(app.world(), state(app.world())).scene();
    assert!(fresh.points().is_empty());

    let (mut app, _dir) = open_orb();
    let surface = orb_surface(&app);
    app.world_mut()
        .resource_mut::<crate::workshops::Workshops>()
        .unwrap()
        .bindings
        .insert(SurfaceId::Settings, Binding::new("authority-b".into()));
    settle(&mut app);
    assert!(thread_names(&app).is_empty(), "nothing carries over");
    let view = orb::view_of(app.world(), state(app.world()));
    assert!(view.scene().points().is_empty());
    assert_eq!(orb_surface(&app), surface);
}

#[test]
#[ignore = "GPU capture of the profile's orb"]
fn profile_orb_visual_acceptance() {
    let capture = |app: &mut App, name: &str, size: [u32; 2], dark: bool| {
        settle(app);
        let world = app.world_mut();
        with(world, |w, s| orb::redraw_on_new_device(w, s));
        space::install(app.world_mut());
        crate::ui::visual_tests::render_sized_as(app, name, size[0], size[1], dark);
        still(app, true);
    };
    let wide = [1280, 860];
    let (mut app, _dir) = open_orb();
    app.world_mut().insert_resource(Viewport::new(1280., 860.));
    capture(&mut app, "profile-orb-outside", wide, true);
    capture(&mut app, "profile-orb-outside-light", wide, false);
    scroll(&mut app, 230.);
    capture(&mut app, "profile-orb-crossing", wide, true);
    scroll(&mut app, 400.);
    capture(&mut app, "profile-orb-inside", wide, true);
    capture(&mut app, "profile-orb-inside-light", wide, false);
    choose(&mut app, &group(Region::Projects, "launch"));
    capture(&mut app, "profile-orb-thread", wide, true);
    choose(&mut app, &Level::Item(Thing::Work("w1".into())));
    capture(&mut app, "profile-orb-work", wide, true);
    space::go(
        state_mut(app.world_mut()),
        Level::Item(Thing::Memory("a2".into())),
    );
    settle(&mut app);
    answer_stored(&mut app);
    capture(&mut app, "profile-orb-memory", wide, true);
    capture(&mut app, "profile-orb-memory-light", wide, false);
    capture(&mut app, "profile-orb-narrow", [760, 700], true);

    let (app, _dir) = open_space_with(many_tasks(30), notes());
    let mut app = enter_mode(app);
    app.world_mut().insert_resource(Viewport::new(1280., 860.));
    scroll(&mut app, 400.);
    capture(&mut app, "profile-orb-busy", wide, true);
    space::go(state_mut(app.world_mut()), group(Region::Projects, "repo0"));
    capture(&mut app, "profile-orb-busy-thread", wide, true);
}
