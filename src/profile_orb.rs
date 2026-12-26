//! What Medousa knows as an orb you can go inside.
//!
//! From outside it is a sphere woven from light, with the thread touched last
//! showing through. Scrolling passes through its surface to the threads: the
//! projects and sessions active lately, each with a named pearl and smaller
//! ones along it for the work and memories in it. Choosing a thread dims the
//! others and names its pearls; choosing a pearl flies to it and opens the
//! same card the space does. Escape goes back out the same way.
//!
//! It shows what the space built, and [`Space::level`] says where you are in
//! both, so switching between them keeps your place. The camera, picking,
//! keyboard and drawing are `rndr_space`'s.
use super::*;
use rndr_core::Opacity;
use rndr_render::GpuEffects;
use rndr_space::gpu::SpaceEffect;
use rndr_space::{
    Backdrop, Camera as Eye, Id, Level as Reached, Picture, Point, Route, Shell, SpaceView, Strand,
    Tag,
};

#[path = "profile_orb_corners.rs"]
mod corners;

/// Pearls a thread holds besides its own. The rest are in the list, and
/// asking for one brings it here.
const BEADS: usize = 5;
/// The keys rndr eases the fade round a chosen thread, and each label, by.
const CHOSEN: &str = "profile.orb.chosen";
const NAMED: &str = "profile.orb.named";
const NAME_TIME: f64 = 0.18;
/// Words over the orb, which is as dark by day as by night: it is made of
/// light, and light doesn't show on a pale ground.
const BRIGHT: Color = Color::rgb(0.97, 0.98, 1.);
const SOFT: Color = Color::rgb(0.74, 0.79, 0.94);

/// A path through the orb that a thread can take, as it was drawn: knots on
/// a 1600 by 1024 picture taken from [`EYE`], each `[x, y, how far away]`.
struct Lane {
    knots: &'static [[f32; 3]],
    /// Where along it, in knots, the thread's own pearl sits, and the others
    /// in the order they're filled: the newest beside it.
    head: f32,
    beads: [f32; BEADS],
    /// The side of its pearl the name goes, when there's room.
    side: [f32; 2],
    color: Color,
}

const EYE: [f32; 3] = [0.13, 0.015, 0.54];

/// The first shows from outside, so the thread touched last takes it.
const LANES: [Lane; 6] = [
    Lane {
        knots: &[
            [-500., 1000., 0.506],
            [-135., 826., 0.365],
            [266., 682., 0.36],
            [453., 565., 0.414],
            [580., 510., 0.45],
            [813., 473., 0.505],
            [997., 434., 0.62],
            [1124., 341., 0.753],
            [1278., 298., 0.81],
            [1457., 245., 0.848],
            [1775., 150., 0.68],
        ],
        head: 5.,
        beads: [4., 6.1, 3.1, 2.3, 7.3],
        side: [1., 1.],
        color: Color::rgb(1., 0.372, 0.195),
    },
    Lane {
        knots: &[
            [-700., 925., 0.418],
            [-50., 576., 0.32],
            [125., 404., 0.42],
            [264., 277., 0.62],
            [419., 333., 0.78],
            [554., 312., 0.94],
            [679., 126., 1.03],
            [670., -96., 1.1],
            [835., -260., 0.9],
        ],
        head: 3.,
        beads: [4., 2.2, 5., 1.6, 5.7],
        side: [1., -1.],
        color: Color::rgb(0.52, 0.24, 1.),
    },
    Lane {
        knots: &[
            [390., -385., 0.76],
            [726., 48., 1.06],
            [802., 217., 1.19],
            [940., 279., 1.073],
            [1125., 288., 0.758],
            [1340., 342., 0.617],
            [1582., 485., 0.398],
            [2058., 701., 0.376],
        ],
        head: 4.,
        beads: [3.2, 4.8, 2.4, 5.6, 1.8],
        side: [0., -1.],
        color: Color::rgb(0.14, 0.36, 1.),
    },
    Lane {
        knots: &[
            [525., 655., 1.34],
            [590., 622., 1.2],
            [628., 654., 0.997],
            [743., 682., 0.923],
            [905., 660., 0.803],
            [1054., 674., 0.661],
            [1005., 786., 0.432],
            [1104., 886., 0.335],
            [1640., 1093., 0.26],
            [2360., 1020., 0.34],
        ],
        head: 5.,
        beads: [4.2, 3.2, 5.6, 2.2, 1.],
        side: [1., 0.],
        color: Color::rgb(0.277, 0.216, 1.),
    },
    Lane {
        knots: &[
            [-620., 560., 0.52],
            [-160., 660., 0.46],
            [150., 800., 0.52],
            [400., 800., 0.62],
            [600., 770., 0.78],
            [760., 800., 0.96],
            [900., 880., 1.05],
            [1060., 1100., 0.9],
        ],
        head: 3.,
        beads: [4., 2.2, 4.9, 1.6, 5.6],
        side: [0., -1.],
        color: Color::rgb(0.08, 0.5, 0.72),
    },
    Lane {
        knots: &[
            [2050., 420., 0.42],
            [1640., 560., 0.5],
            [1390., 590., 0.64],
            [1240., 540., 0.84],
            [1130., 480., 1.04],
            [1010., 530., 1.22],
            [900., 600., 1.36],
        ],
        head: 2.,
        beads: [3., 1.4, 3.9, 4.9, 0.9],
        side: [0., 1.],
        color: Color::rgb(0.62, 0.2, 0.72),
    },
];

/// Two currents with nothing on them, for depth.
const CURRENTS: [(&str, &[[f32; 3]], Color); 2] = [
    (
        "above",
        &[
            [-1082., 128., 0.42],
            [-200., 274., 0.238],
            [214., 154., 0.218],
            [518., 161., 0.3],
            [739., 57., 0.4],
            [1129., -425., 0.516],
        ],
        Color::rgb(0.43, 0.21, 1.),
    ),
    (
        "below",
        &[
            [1830., 286., 0.579],
            [1514., 560., 0.273],
            [1412., 783., 0.226],
            [1175., 969., 0.201],
            [389., 1300., 0.239],
        ],
        Color::rgb(0.082, 0.19, 1.),
    ),
];

fn world(knots: &[[f32; 3]]) -> Vec<[f32; 3]> {
    knots
        .iter()
        .map(|&[x, y, away]| {
            [
                EYE[0] + (x - 800.) * away / 899.,
                EYE[1] + (y - 476.) * away / 899.,
                EYE[2] - away,
            ]
        })
        .collect()
}

fn route() -> Route {
    let outside = Eye {
        distance: 3.67,
        yaw: 0.26,
        focal: 1.085,
        center: [0.5, 0.47],
        ..Eye::default()
    };
    // Left of the middle, so what the camera flies to is clear of its card.
    let inside = Eye {
        target: [EYE[0], EYE[1], 0.],
        distance: EYE[2],
        focal: 0.86,
        center: [0.45, 0.47],
        ..Eye::default()
    };
    Route::through(outside, inside)
}

/// What a pearl stands for.
#[derive(Clone, Debug, PartialEq)]
enum Spot {
    Group(Group),
    Thing(Thing),
}
impl Spot {
    fn id(&self) -> Id {
        match self {
            Self::Group(g) => format!("group:{:?}:{}", g.region, g.key),
            Self::Thing(Thing::Entry(id)) => format!("entry:{id}"),
            Self::Thing(Thing::Work(id)) => format!("work:{id}"),
            Self::Thing(Thing::Memory(id)) => format!("memory:{id}"),
            Self::Thing(Thing::Note(id)) => format!("note:{id}"),
        }
        .into()
    }
    fn level(&self) -> Level {
        match self {
            Self::Group(g) => Level::Group(g.clone()),
            Self::Thing(t) => Level::Item(t.clone()),
        }
    }
}

/// A pearl, and the words beside it.
#[derive(Clone, Debug, PartialEq)]
struct Pearl {
    id: Id,
    spot: Spot,
    /// The lane it's on.
    lane: usize,
    title: String,
    detail: String,
}

/// What a scene was made from, to know when to make it again.
#[derive(Clone, Debug, PartialEq)]
struct Made {
    built: u64,
    felt: Option<usize>,
    /// What has to be there: where you are.
    level: Level,
    chosen: Option<Group>,
    /// How far the other threads have dimmed, 0 to 1.
    dim: f32,
    appearance: rndr_ui::Appearance,
    /// The size words are set at, which the reading zoom changes.
    words: f32,
}

#[derive(Default)]
pub(in super::super) struct Orb {
    view: Option<rndr_space::Space>,
    /// Where the view waits while the profile is drawn again, or shows
    /// something else.
    attic: Option<Entity>,
    /// Which thread is on each lane, and what's at each place along it. What
    /// stays keeps its place when something else comes or goes.
    lanes: [Option<Group>; LANES.len()],
    beads: [[Option<Thing>; BEADS]; LANES.len()],
    pearls: Vec<Pearl>,
    /// Each pearl's words, in the same order.
    labels: Vec<Entity>,
    made: Option<Made>,
    /// The thread chosen, and the one the others dim round: it stays while
    /// they brighten again.
    chosen: Option<Group>,
    lit: Option<Group>,
    /// Where you were when this last looked. None when it hasn't yet, so
    /// the camera goes there instead of the other way round.
    seen: Option<Level>,
    /// The camera is inside, or on its way there.
    inside: bool,
    /// The person has been inside, and has chosen something: the hints on
    /// how to stop showing.
    entered: bool,
    chose: bool,
    /// This device can't draw it.
    unsupported: bool,
    /// The window is in the background, and whether to sway again after.
    away: bool,
    resume: bool,
}
impl Orb {
    /// The same view with nothing in it, for another workshop.
    pub(in super::super) fn emptied(self) -> Self {
        Self {
            view: self.view,
            attic: self.attic,
            pearls: self.pearls,
            labels: self.labels,
            entered: self.entered,
            chose: self.chose,
            ..Self::default()
        }
    }
}

/// Puts `wanted` in `held`, leaving what's already there where it is.
fn keep<T: Clone + PartialEq>(held: &mut [Option<T>], wanted: &[T]) {
    for place in held.iter_mut() {
        if place.as_ref().is_some_and(|t| !wanted.contains(t)) {
            *place = None;
        }
    }
    for t in wanted {
        if held.iter().flatten().any(|h| h == t) {
            continue;
        }
        if let Some(free) = held.iter_mut().find(|h| h.is_none()) {
            *free = Some(t.clone());
        }
    }
}

/// `list` cut to `most`, with `must` in it.
fn cut<T: PartialEq>(mut list: Vec<T>, most: usize, must: Option<T>) -> Vec<T> {
    list.truncate(most);
    if let Some(must) = must.filter(|m| !list.contains(m)) {
        list.truncate(most - 1);
        list.push(must);
    }
    list
}

/// The groups to show as threads, best first: projects and sessions in turn,
/// starting with whichever was touched last, then whatever else is known.
fn threads(map: &Scene) -> Vec<usize> {
    let of = |region: Region| -> Vec<usize> {
        (0..map.clusters.len())
            .filter(|&k| map.clusters[k].region == region)
            .collect()
    };
    let newest = |k: usize| {
        map.chips
            .iter()
            .filter(|c| c.cluster == k)
            .map(|c| c.fresh)
            .fold(0., f64::max)
    };
    let (projects, sessions) = (of(Region::Projects), of(Region::Lately));
    let first = |of: &[usize]| of.first().map_or(0., |&k| newest(k));
    let (a, b) = if first(&projects) > first(&sessions) {
        (projects, sessions)
    } else {
        (sessions, projects)
    };
    let mut out = vec![];
    for n in 0..a.len().max(b.len()) {
        out.extend(a.get(n).into_iter().chain(b.get(n)));
    }
    for region in [
        Region::People,
        Region::You,
        Region::Preferences,
        Region::Notes,
    ] {
        out.extend(of(region));
    }
    out
}

/// The thread someone asking for `q` means: one called that, or the first of
/// the area they named.
pub(super) fn named(map: &Scene, q: &str, region: Option<Region>) -> Option<Group> {
    let of = |region: Region| map.clusters.iter().position(|c| c.region == region);
    map.clusters
        .iter()
        .position(|c| c.title.to_lowercase().starts_with(q))
        .or_else(|| region.and_then(of))
        .map(|k| map.group_of(k))
}

/// What a thread's name says under it: when a session was, or what it is.
fn kind(c: &Cluster) -> String {
    match c.region {
        Region::Lately => c.when.clone(),
        Region::Projects => "Project".into(),
        region => region.title().into(),
    }
}

pub(super) fn caption(s: &State) -> String {
    let o = &s.orb;
    if o.unsupported {
        return "This device can't draw the orb. Space and List show the same things.".into();
    }
    match &s.space.level {
        _ if s.space.fresh => "Nothing here yet. Tell Medousa something below.".into(),
        Level::Group(g) => {
            let all = s.space.scene.group(g).map_or(0, |k| {
                let chips = &s.space.scene.chips;
                chips.iter().filter(|c| c.cluster == k).count()
            });
            if all > BEADS {
                format!("The newest {BEADS}. Ask below for anything else in it.")
            } else {
                String::new()
            }
        }
        Level::Item(_) => String::new(),
        _ if o.inside && !o.chose => "Choose a thread or a pearl · Esc to go back".into(),
        _ if !o.inside && !o.entered => "Scroll to go inside · Drag to turn".into(),
        _ => String::new(),
    }
}

// ----------------------------------------------------------------- moving

/// Out of a pearl to the thread it was chosen from, or to them all.
pub(in super::super) fn out(s: &mut State) {
    let to = match (&s.space.level, &s.orb.chosen) {
        (Level::Item(_), Some(g)) => Level::Group(g.clone()),
        (Level::Item(_) | Level::Group(_), _) => Level::All,
        _ => return,
    };
    go(s, to);
}

/// Shows the profile another way, on the same thing where that has it.
pub(in super::super) fn switch(s: &mut State, mode: Mode) {
    if mode == Mode::Orb && s.mode != Mode::Orb {
        let to = match (&s.selected, &s.space.level) {
            (Some(sel), _) => Level::Item(Thing::of(sel)),
            (None, Level::Group(g)) => Level::Group(g.clone()),
            (None, _) => Level::All,
        };
        let to = if s.space.scene.has(&to) {
            to
        } else {
            Level::All
        };
        visit(s, to);
        s.orb.seen = None;
    }
    s.mode = mode;
}

/// Takes the view out of what's about to be drawn again.
pub(in super::super) fn park(w: &mut World, s: &mut State) {
    let Some(view) = s.orb.view.filter(|v| w.is_alive(v.view)) else {
        return;
    };
    let attic = match s.orb.attic.filter(|e| w.is_alive(*e)) {
        Some(e) => e,
        None => w.spawn((Layout::column(), Hidden)),
    };
    s.orb.attic = Some(attic);
    set_parent(w, view.view, attic);
}

/// The orb, below the header, under the same glass as the space.
pub(in super::super) fn view(w: &mut World, s: &mut State, parent: Entity, card: f32) -> Entity {
    s.space.inset = if s.selected.is_some() { card + 24. } else { 0. };
    let well = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        min_width: 0.,
        min_height: 0.,
        ..Layout::column()
    },));
    set_parent(w, well, parent);
    let orb = match s.orb.view.filter(|v| w.is_alive(v.view)) {
        Some(view) => view,
        None => {
            s.orb.made = None;
            let empty = rndr_space::Scene::default().with_shell(Shell::default());
            let view = SpaceView::spawn(w, "What Medousa knows, inside an orb", empty, route());
            draw_rounded(w, view.view);
            view
        }
    };
    s.orb.view = Some(orb);
    set_parent(w, orb.view, well);
    w.insert(orb.view, Absolute::fill(0.));
    let radius = sky_radius(w);
    if let Some(slot) = w.get_mut::<EffectSlot>(orb.view) {
        slot.backdrop = true;
        slot.data[0] = radius;
    }
    overlay(w, s, well);
    well
}

/// Draws the view with rounded corners, instead of as `SpaceRenderer` would.
fn draw_rounded(w: &mut World, view: Entity) {
    let Some((slot, orb)) = w
        .get::<SpaceView>(view)
        .map(|v| (v.slot(), SpaceEffect::new(v)))
    else {
        return;
    };
    if w.resource::<GpuEffects>().is_none() {
        w.insert_resource(GpuEffects::new());
    }
    if let Some(effects) = w.resource_mut::<GpuEffects>() {
        effects.insert(slot, corners::Rounded::new(orb));
    }
}

/// Each frame while the orb shows: lay out what changed, and keep where you
/// are and where the camera is the same place, whichever of them moved.
pub(in super::super) fn update(w: &mut World, s: &mut State) {
    refresh(w, s);
    let Some(orb) = s.orb.view.filter(|v| w.is_alive(v.view)) else {
        // Drawn for the first time once this returns.
        s.redraw = true;
        return;
    };
    if let Some(r) = w.get::<Rect>(orb.surface) {
        s.space.size = [r.w, r.h];
    }
    let slot = w.get::<SurfaceSlot>(orb.surface).map_or(0, |f| f.id);
    let way = way_back(w, s, slot);
    let away = w
        .resource::<rndr_core::WindowPhase>()
        .is_some_and(|p| p.armed && (!p.focused || !p.visible));
    let Some(view) = w.get_mut::<SpaceView>(orb.view) else {
        return;
    };
    let chosen = view.take_chosen().pop();
    // Nothing sways while the window is in the background.
    if away != s.orb.away {
        s.orb.away = away;
        if away {
            s.orb.resume = !view.travel.paused();
            view.travel.set_paused(true);
        } else if s.orb.resume {
            view.travel.set_paused(false);
        }
    }
    let reached = view.travel.level();
    let unsupported = view.picture() == Picture::Unsupported;
    if s.orb.seen.as_ref() == Some(&s.space.level) {
        // Nothing else moved you, so follow the camera.
        let spot = chosen.and_then(|id| s.orb.pearls.iter().find(|p| p.id == id));
        if let Some(to) = spot.map(|p| p.spot.level()) {
            s.orb.chose = true;
            go(s, to);
        } else {
            match (&s.space.level, &reached) {
                (Level::Item(_), Reached::Inside | Reached::Outside)
                | (Level::Group(_), Reached::Outside) => out(s),
                _ => {}
            }
        }
    }
    match way {
        Some(Way::Back) => {
            back(s);
        }
        Some(Way::Up) if matches!(s.space.level, Level::Item(_) | Level::Group(_)) => out(s),
        Some(Way::Up) => {
            if let Some(view) = w.get_mut::<SpaceView>(orb.view) {
                view.travel.back();
            }
        }
        None => {}
    }
    // A pearl keeps the thread it was chosen from only while it's on it.
    s.orb.chosen = match &s.space.level {
        Level::Group(g) => Some(g.clone()),
        Level::Item(t) => s.orb.chosen.take().filter(|g| {
            let map = &s.space.scene;
            map.chip(t).map(|i| map.chips[i].cluster) == map.group(g)
        }),
        _ => None,
    };
    if s.orb.chosen.is_some() {
        s.orb.lit = s.orb.chosen.clone();
    }
    compose(w, s, orb);
    steer(w, s, orb);
    s.orb.seen = Some(s.space.level.clone());

    let inside = w
        .get::<SpaceView>(orb.view)
        .is_some_and(|v| v.travel.level() != Reached::Outside);
    s.orb.entered |= inside;
    if (inside, unsupported) != (s.orb.inside, s.orb.unsupported) {
        s.orb.inside = inside;
        s.orb.unsupported = unsupported;
        s.redraw = true;
    }
}

/// Sends the camera where you are, if it isn't there or on its way.
fn steer(w: &mut World, s: &State, orb: rndr_space::Space) {
    let Some(view) = w.get_mut::<SpaceView>(orb.view) else {
        return;
    };
    let reached = view.travel.level();
    match &s.space.level {
        Level::Item(t) => {
            let id = Spot::Thing(t.clone()).id();
            if reached != Reached::Focused(id.clone()) && view.choose(&id) {
                view.take_chosen();
            }
        }
        // A thread is seen whole, from among them.
        Level::Group(_) => match reached {
            Reached::Outside => view.travel.enter(),
            Reached::Inside => {}
            Reached::Focused(_) => {
                view.travel.back();
            }
        },
        Level::All | Level::Region(_) => {
            // Scrolling out of a chosen thread lets go of it first.
            let left = matches!(s.orb.seen, Some(Level::Group(_)));
            match reached {
                Reached::Focused(_) => {
                    view.travel.back();
                }
                Reached::Outside if left => view.travel.enter(),
                _ => {}
            }
        }
    }
}

// --------------------------------------------------------------- the scene

/// Threads the orb with what the space holds, when that or where you are
/// changed.
fn compose(w: &mut World, s: &mut State, orb: rndr_space::Space) {
    let goal = if s.orb.chosen.is_some() { 1. } else { 0. };
    let ease = |secs: f64| Anim::new(Curve::tween(secs as f32, Easing::EaseInOut));
    motion::animate_value(w, CHOSEN, goal, ease(FOCUS_TIME));
    let dim = motion::value_of(w, CHOSEN).unwrap_or(goal);
    let Some(ui) = w.resource::<UiTheme>().cloned() else {
        return;
    };
    let made = Made {
        built: s.space.made,
        felt: s.felt,
        level: s.space.level.clone(),
        chosen: s.orb.lit.clone(),
        dim,
        appearance: ui.appearance,
        words: ui.typography(Typography::Emphasis).size,
    };
    if s.orb.made.as_ref() == Some(&made) {
        return;
    }
    let words = s.orb.made.as_ref().map(|m| m.words) != Some(made.words);
    s.orb.made = Some(made);

    let map = &s.space.scene;
    let at = match &s.space.level {
        Level::Item(t) => map.chip(t),
        _ => None,
    };
    let group = match &s.space.level {
        Level::Group(g) => map.group(g),
        _ => at.map(|i| map.chips[i].cluster),
    };
    let shown: Vec<Group> = cut(threads(map), LANES.len(), group)
        .into_iter()
        .map(|k| map.group_of(k))
        .collect();
    keep(&mut s.orb.lanes, &shown);

    let mut strands: Vec<Strand> = CURRENTS
        .iter()
        .map(|(id, knots, color)| {
            Strand::new(format!("current:{id}"), world(knots))
                .color(*color)
                .spread(0.03)
                .brightness(0.46 * (1. - 0.6 * dim))
                .fibers(96)
        })
        .collect();
    let mut points = vec![];
    let mut pearls: Vec<Pearl> = vec![];
    for (n, lane) in LANES.iter().enumerate() {
        let held = s.orb.lanes[n].clone();
        let Some((group, k)) = held.and_then(|g| map.group(&g).map(|k| (g, k))) else {
            s.orb.beads[n] = Default::default();
            continue;
        };
        let mut chips: Vec<usize> = (0..map.chips.len())
            .filter(|&i| map.chips[i].cluster == k)
            .collect();
        // The space keeps a session's notes after its memories.
        chips.sort_by(|&a, &b| map.chips[b].fresh.total_cmp(&map.chips[a].fresh));
        let must = at.filter(|&i| map.chips[i].cluster == k);
        let on: Vec<Thing> = cut(chips, BEADS, must)
            .into_iter()
            .map(|i| map.chips[i].thing.clone())
            .collect();
        keep(&mut s.orb.beads[n], &on);

        // Round a chosen thread the others dim.
        let light = if s.orb.lit.as_ref() == Some(&group) {
            1. + 0.3 * dim
        } else {
            1. - 0.86 * dim
        };
        let first = n == 0;
        let thread = Spot::Group(group.clone());
        let strand = Strand::new(thread.id(), world(lane.knots))
            .color(lane.color)
            .brightness(light);
        strands.push(if first {
            strand.spread(0.024).core(1.62 * light).through(0.02)
        } else {
            strand.core(0.25 * light)
        });

        let cluster = &map.clusters[k];
        let mut pearl = |spot: Spot, title: &str, detail: String, t: f32, r: f32, c: Color| {
            let id = spot.id();
            // Two things with one id can't both be chosen.
            if pearls.iter().any(|p| p.id == id) {
                return;
            }
            let said = if detail.is_empty() {
                title.to_string()
            } else {
                format!("{title}, {detail}")
            };
            let point = Point::on(id.clone(), thread.id(), t)
                .named(said)
                .radius(r)
                .color(scaled(c, light));
            points.push(if first && matches!(spot, Spot::Group(_)) {
                point.beacon()
            } else {
                point
            });
            pearls.push(Pearl {
                id,
                spot,
                lane: n,
                title: clip(title, 34),
                detail,
            });
        };
        let r = if first { 13. } else { 10.5 };
        pearl(
            thread.clone(),
            &cluster.title,
            kind(cluster),
            lane.head,
            r,
            lane.color,
        );
        for (thing, t) in s.orb.beads[n].iter().zip(lane.beads) {
            let Some(i) = thing.as_ref().and_then(|t| map.chip(t)) else {
                continue;
            };
            let c = &map.chips[i];
            // A memory's colour says how it felt; anything else takes its
            // thread's.
            let hue = match c.tint {
                Tint::Posture(_) => color(&ui, c.tint),
                Tint::Plain => lane.color,
            };
            let hue = if felt_shows(map, i, s.felt) {
                hue
            } else {
                scaled(hue, 0.12)
            };
            let spot = Spot::Thing(c.thing.clone());
            pearl(
                spot,
                &c.title,
                c.detail.clone(),
                t,
                (c.r * 0.72) as f32,
                hue,
            );
        }
    }
    // Every id and number above is checked here; a scene that isn't sound
    // leaves the last one up.
    let Ok(scene) = rndr_space::Scene::new(strands, points) else {
        return;
    };
    if let Some(view) = w.get_mut::<SpaceView>(orb.view) {
        view.set_scene(
            scene
                .with_shell(Shell::default())
                .with_backdrop(Backdrop::default()),
        );
    }
    if words || pearls != s.orb.pearls || s.orb.labels.len() != pearls.len() {
        name(w, s, orb, &ui, &pearls);
        s.orb.pearls = pearls;
    }
}

fn scaled(c: Color, by: f32) -> Color {
    Color::rgb(c.r * by, c.g * by, c.b * by)
}

// -------------------------------------------------------------- the labels

/// Writes each pearl's words, not yet shown.
fn name(w: &mut World, s: &mut State, orb: rndr_space::Space, ui: &UiTheme, pearls: &[Pearl]) {
    for old in std::mem::take(&mut s.orb.labels) {
        rndr_core::despawn(w, old);
    }
    let hug = Layout {
        width: Size::Hug,
        height: Size::Hug,
        gap: 1.,
        ..Layout::column()
    };
    for p in pearls {
        let label = w.spawn((
            hug,
            Absolute {
                left: Some(0.),
                top: Some(0.),
                ..Default::default()
            },
            // Laid out, so it can be measured.
            Opacity(0.),
        ));
        set_parent(w, label, orb.surface);
        let thread = matches!(p.spot, Spot::Group(_));
        let title = if thread {
            Typography::Emphasis
        } else {
            Typography::Label
        };
        for (words, role, color) in [
            (&p.title, title, BRIGHT),
            (&p.detail, Typography::Caption, SOFT),
        ] {
            if words.is_empty() {
                continue;
            }
            let line = Label {
                color: Some(color),
                ..Label::new(words.clone())
            };
            let e = w.spawn((hug, line, ui.typography(role), rndr_core::LabelBox::CONTENT));
            set_parent(w, e, label);
        }
        s.orb.labels.push(label);
    }
}

/// Puts names beside the pearls that show them: every thread's from among
/// them, a chosen thread's own pearls', and whatever the pointer or the
/// keyboard is on.
pub(in super::super) fn label(w: &mut World, s: &mut State) {
    let Some(orb) = s.orb.view.filter(|v| w.is_alive(v.view)) else {
        return;
    };
    let keyboard = focus_ring_visible(w, orb.surface);
    let Some(view) = w.get::<SpaceView>(orb.view) else {
        return;
    };
    let on = view
        .hovered()
        .or_else(|| view.cursor().filter(|_| keyboard))
        .cloned();
    let open = view.travel.is_open();
    let wanted: Vec<bool> = s
        .orb
        .pearls
        .iter()
        .map(|p| {
            let named = match (&s.orb.chosen, &p.spot) {
                (Some(g), _) => s.orb.lanes[p.lane].as_ref() == Some(g),
                (None, Spot::Group(_)) => true,
                (None, Spot::Thing(_)) => false,
            };
            open && (named || on.as_ref() == Some(&p.id))
        })
        .collect();
    let asked: Vec<usize> = (0..wanted.len()).filter(|&n| wanted[n]).collect();
    let tags: Vec<Tag> = asked
        .iter()
        .map(|&n| {
            let p = &s.orb.pearls[n];
            let size = w
                .get::<Rect>(s.orb.labels[n])
                .map_or([0.; 2], |r| [r.w, r.h]);
            let tag = Tag::new(p.id.clone(), size).toward(LANES[p.lane].side);
            // What's pointed at is always named, and threads before pearls.
            if on.as_ref() == Some(&p.id) || matches!(p.spot, Spot::Group(_)) {
                tag.first()
            } else {
                tag
            }
        })
        .collect();
    let clear: Vec<Rect> = s
        .space
        .glass(s.space.size.map(f64::from))
        .into_iter()
        .map(|[x, y, w, h]| Rect {
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
        })
        .filter(|r| r.w > 0. && r.h > 0.)
        .collect();
    let placed = match w.get_mut::<SpaceView>(orb.view) {
        Some(view) => view.place_labels(&tags, &clear),
        None => return,
    };
    let mut at = vec![None; wanted.len()];
    for (n, rect) in asked.into_iter().zip(placed) {
        at[n] = rect;
    }
    for (n, at) in at.into_iter().enumerate() {
        let label = s.orb.labels[n];
        let key = (NAMED, s.orb.pearls[n].id.to_string());
        if let Some(r) = at {
            w.insert(
                label,
                Absolute {
                    left: Some(r.x),
                    top: Some(r.y),
                    ..Default::default()
                },
            );
        }
        let goal = if at.is_some() { 1. } else { 0. };
        if motion::value_of(w, &key).is_none() {
            motion::set_value(w, &key, 0.);
        }
        let ease = Anim::new(Curve::tween(NAME_TIME as f32, Easing::EaseInOut));
        motion::animate_value(w, &key, goal, ease);
        let shown = motion::value_of(w, &key).unwrap_or(goal);
        w.insert(label, Opacity(shown));
    }
}

// ---------------------------------------------------------------- tests

/// The view, and what its latest frame shows.
#[cfg(test)]
pub(in super::super) fn view_of<'a>(w: &'a World, s: &State) -> &'a SpaceView {
    w.get::<SpaceView>(s.orb.view.unwrap().view).unwrap()
}

/// Each thread by lane, with its pearls in the order they're placed.
#[cfg(test)]
pub(in super::super) fn threads_of(s: &State) -> Vec<Option<(String, Vec<String>)>> {
    let title = |t: &Thing| {
        let map = &s.space.scene;
        map.chip(t).map(|i| map.chips[i].title.clone())
    };
    let lanes = s.orb.lanes.iter().zip(&s.orb.beads);
    lanes
        .map(|(g, beads)| {
            let k = s.space.scene.group(g.as_ref()?)?;
            let on = beads.iter().flatten().filter_map(title).collect();
            Some((s.space.scene.clusters[k].title.clone(), on))
        })
        .collect()
}

/// Where the pearl for `level` shows in the window.
#[cfg(test)]
pub(in super::super) fn pearl_at(w: &World, s: &State, level: &Level) -> Option<[f32; 2]> {
    let p = s.orb.pearls.iter().find(|p| p.spot.level() == *level)?;
    let r = w.get::<Rect>(s.orb.view?.surface)?;
    let at = view_of(w, s).frame()?.point(&p.id)?.at;
    Some([r.x + at[0], r.y + at[1]])
}

/// The names shown, and their boxes in the view.
#[cfg(test)]
pub(in super::super) fn names_of(w: &World, s: &State) -> Vec<(String, Rect)> {
    let surface = *w.get::<Rect>(s.orb.view.unwrap().surface).unwrap();
    s.orb
        .pearls
        .iter()
        .zip(&s.orb.labels)
        .filter(|(_, e)| w.get::<Opacity>(**e).is_some_and(|o| o.alpha() > 0.5))
        .map(|(p, e)| {
            let r = *w.get::<Rect>(*e).unwrap();
            let r = Rect {
                x: r.x - surface.x,
                y: r.y - surface.y,
                ..r
            };
            (p.title.clone(), r)
        })
        .collect()
}

/// Makes the renderer draw it afresh, on the next GPU device.
#[cfg(test)]
pub(in super::super) fn redraw_on_new_device(w: &mut World, s: &State) {
    draw_rounded(w, s.orb.view.unwrap().view);
}
