//! The profile as its orb: the orb fills the page, and everything else floats
//! on it. Who the person is and where they are runs along the top, with the
//! way to the list. The bar to ask or tell Medousa something sits at the foot,
//! and what's open has its card above that.
//!
//! The orb is made of light, so it's as dark by day as by night. What floats
//! on it always takes the theme's dark colours; see [`night`].
use super::*;
use rndr_core::{LabelBox, TextStyle, motion};
use rndr_ui::{Appearance, UiColor, UiRecipe, UiTheme};
use space::orb::{self, BRIGHT, SOFT};

/// From what floats to the orb's edge, and between two things that do.
const EDGE: f32 = 18.;
const GAP: f32 = 12.;
const FACE: f32 = 36.;
/// The bar at the foot, and the switch at the top right.
const BAR: f32 = 60.;
const BAR_WIDTH: f32 = 720.;
const SWITCH: f32 = 38.;
const SEND: f32 = 40.;
const CARD_WIDTH: f32 = 560.;
/// From the middle of an open pearl to clear of its glow.
const PEARL: f32 = 44.;
/// Narrower than this, the breadcrumb is only where you are.
const ROOMY: f32 = 860.;

const BLUR: f32 = 6.;
const PANEL: Color = Color::rgba(0.055, 0.063, 0.135, 0.72);
const LINE: Color = Color::rgba(0.62, 0.68, 1., 0.16);
const CHOSEN: Color = Color::rgba(0.42, 0.46, 0.72, 0.38);

fn hug(axis: Layout, gap: f32) -> Layout {
    Layout {
        width: Size::Hug,
        height: Size::Hug,
        gap,
        ..axis
    }
}

fn centred(w: &mut World, e: Entity) {
    let align = Align {
        items: Items::Center,
        justify: Justify::Center,
    };
    w.insert(e, align);
}

/// Words on the orb, sized with the rest of the app's.
fn say(w: &mut World, p: Entity, words: &str, size: f32, weight: u16, color: Color) -> Entity {
    let ui = w.resource::<UiTheme>().cloned().unwrap_or_default();
    let e = w.spawn((
        hug(Layout::column(), 0.),
        Label {
            color: Some(color),
            overflow: TextOverflow::Ellipsis,
            ..Label::new(words)
        },
        TextStyle {
            size: size * ui.text_scale,
            weight,
            ..ui.typography(Typography::Emphasis)
        },
        LabelBox::CONTENT,
    ));
    set_parent(w, e, p);
    e
}

/// Puts a control's label in the middle of it.
fn middle(w: &mut World, label: Entity) {
    w.get_mut::<Layout>(label).unwrap().width = Size::Hug;
    if let Some(face) = w.get::<Parent>(label).map(|p| p.entity) {
        w.insert(face, Align::center());
    }
}

/// Dark glass, cut to `radius`.
///
/// What it blurs is close by, so that near the orb's edge it doesn't take in
/// the window past it.
pub(super) fn panel(w: &mut World, e: Entity, radius: f32) {
    fill(w, e, PANEL);
    w.insert(e, Radius(radius));
    w.insert(e, BackdropBlur(BLUR));
    let edge = Border {
        color: LINE,
        width: 1.,
    };
    w.insert(e, edge);
    let shadow = Shadow::drop(10., 30., Color::rgba(0., 0., 0., 0.35));
    w.insert(e, Shadows(vec![shadow]));
}

fn fill(w: &mut World, e: Entity, color: Color) {
    let style = UiStyle {
        background: Some(UiColor::Explicit(color)),
        ..w.get::<UiStyle>(e).cloned().unwrap_or_default()
    };
    w.insert(e, style);
}

fn ink(w: &mut World, e: Entity, color: Color) {
    let style = UiStyle {
        foreground: Some(UiColor::Explicit(color)),
        ..w.get::<UiStyle>(e).cloned().unwrap_or_default()
    };
    w.insert(e, style);
}

/// The orb's width, or a guess at it before it's laid out.
fn width(w: &World, s: &State) -> f32 {
    let wide = w.get::<Rect>(s.root).map_or(0., |r| r.w);
    if wide > 0. { wide } else { 1200. }
}

pub(super) fn draw(w: &mut World, s: &mut State) {
    s.over.clear();
    let fill = Layout {
        width: Size::Fill,
        height: Size::Fill,
        min_width: 0.,
        min_height: 0.,
        ..Layout::column()
    };
    // As far from the window's right edge as from its foot, and the rail from
    // its left.
    let page = node(w, s.root, fill);
    let margin = Padding {
        right: crate::ui::chrome::FRAME_MARGIN,
        ..Padding::default()
    };
    w.insert(page, margin);
    let well = node(w, page, fill);
    let radius = w
        .resource::<rndr_ui::RadiusScale>()
        .copied()
        .unwrap_or_default()
        .of(rndr_ui::RadiusRole::Card);
    orb::view(w, s, well, radius);
    whereabouts(w, s, well);
    ways(w, s, well);
    trouble(w, s, well);
    foot(w, s, well);
}

/// Something that floats: labels keep off it.
fn over(s: &mut State, e: Entity) {
    s.over.push(e);
}

/// What floats on the orb, in the orb's own points.
pub(in super::super) fn covered(w: &World, s: &State, orb: Entity) -> Vec<Rect> {
    let Some(orb) = w.get::<Rect>(orb) else {
        return vec![];
    };
    (s.over.iter())
        .filter_map(|e| w.get::<Rect>(*e))
        .filter(|r| r.w > 0. && r.h > 0.)
        .map(|r| Rect {
            x: r.x - orb.x,
            y: r.y - orb.y,
            ..*r
        })
        .collect()
}

/// Who the person is, the profile they're in, and where they are.
fn whereabouts(w: &mut World, s: &mut State, well: Entity) {
    let row = node(w, well, hug(Layout::row(), 4.));
    centred(w, row);
    w.insert(
        row,
        Absolute {
            left: Some(EDGE + 2.),
            top: Some(EDGE),
            ..Default::default()
        },
    );
    w.insert(row, PointerPassThrough);
    over(s, row);
    face(w, s, row, FACE);
    let who = node(w, row, hug(Layout::row(), 0.));
    let pad = Padding {
        left: 10.,
        right: 4.,
        ..Padding::default()
    };
    w.insert(who, pad);
    let name = s.person().unwrap_or_else(|| "You".into());
    say(w, who, &space::clip(&name, 28), 20., 640, BRIGHT);

    let roomy = width(w, s) >= ROOMY;
    let steps = if s.orb.inside || s.space.level != space::Level::All {
        space::crumbs(s)
    } else {
        vec![]
    };
    if roomy || steps.is_empty() {
        profile(w, s, row);
    }
    let skip = if roomy {
        0
    } else {
        steps.len().saturating_sub(1)
    };
    for (name, to) in steps.into_iter().skip(skip) {
        let mark = glyph(w, row, Icon::ChevronRight);
        ink(w, mark, SOFT);
        match to {
            Some(level) => {
                let id = act(s, Action::Visit(level));
                let h = style::document_action(w, row, id, &name, true);
                ink(w, h.label, SOFT);
            }
            None => {
                let here = node(w, row, hug(Layout::row(), 0.));
                let pad = Padding {
                    left: 8.,
                    right: 8.,
                    ..Padding::default()
                };
                w.insert(here, pad);
                say(w, here, &name, 14.5, 560, BRIGHT);
            }
        }
    }
}

fn glyph(w: &mut World, row: Entity, icon: Icon) -> Entity {
    let e = rndr_ui::text(w, row, &icon.scalar().to_string(), Typography::Secondary).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
    w.insert(e, LabelBox::CONTENT);
    w.insert(e, IgnorePointer);
    e
}

/// The profile the person is in; with more than one, a way to the others.
fn profile(w: &mut World, s: &mut State, row: Entity) {
    let Some(name) = s.profile_name() else {
        return;
    };
    let profiles = s.profiles.iter().flat_map(|p| &p.profiles);
    if profiles.filter(|r| !r.archived).count() < 2 {
        let cell = node(w, row, hug(Layout::row(), 0.));
        let pad = Padding {
            left: 8.,
            right: 8.,
            ..Padding::default()
        };
        w.insert(cell, pad);
        say(w, cell, &name, 14.5, 440, SOFT);
        return;
    }
    let id = act(s, Action::Switch);
    let menu = format!("{name}  {}", Icon::ChevronDown.scalar());
    let h = style::document_action(w, row, id, &menu, s.mutation.is_none());
    ink(w, h.label, SOFT);
    style::action_hint(w, h.root, "Switch profile");
    s.switch = Some(h.root);
}

/// The way to the list, and the menu.
fn ways(w: &mut World, s: &mut State, well: Entity) {
    let row = node(w, well, hug(Layout::row(), 8.));
    centred(w, row);
    w.insert(
        row,
        Absolute {
            right: Some(EDGE),
            top: Some(EDGE - 1.),
            ..Default::default()
        },
    );
    w.insert(row, PointerPassThrough);
    over(s, row);
    let modes = [("Space", Mode::Space), ("List", Mode::List)];
    let names = modes.map(|(name, mode)| (name, s.mode == mode));
    switch(w, s, row, &names, modes.map(|(_, m)| Action::Mode(m)));
    let id = act(s, Action::Menu);
    let h = style::icon_action(w, row, id, Icon::Ellipsis, "More", true);
    ink(w, h.label, BRIGHT);
    s.more = Some(h.root);
}

/// Two choices in a capsule, the current one raised.
fn switch(
    w: &mut World,
    s: &mut State,
    parent: Entity,
    names: &[(&str, bool); 2],
    actions: [Action; 2],
) {
    let capsule = node(
        w,
        parent,
        Layout {
            height: Size::Px(SWITCH),
            width: Size::Hug,
            padding: 3.,
            gap: 2.,
            ..Layout::row()
        },
    );
    panel(w, capsule, SWITCH / 2.);
    w.remove::<Shadows>(capsule);
    let first = next();
    next();
    for (id, action) in (first..).zip(actions) {
        s.actions.insert(id, action);
    }
    style::palette_tabs(w, capsule, first, names, 120.);
    let tall = SWITCH - 6.;
    for (tab, (_, on)) in children_of(w, capsule).into_iter().zip(names) {
        w.get_mut::<Layout>(tab).unwrap().height = Size::Px(tall);
        w.insert(tab, Radius(tall / 2.));
        let Some(fit) = w.get_mut::<style::FitLabel>(tab) else {
            continue;
        };
        fit.extra = 14.;
        let label = fit.label;
        ink(w, label, if *on { BRIGHT } else { SOFT });
        middle(w, label);
        // Between the two are the room for a focus ring, an edge and a face:
        // each follows the capsule, and the face holds the label centred.
        let mut at = label;
        while let Some(up) = w.get::<Parent>(at).map(|p| p.entity)
            && up != tab
        {
            w.insert(up, Radius(tall / 2.));
            if at == label {
                w.get_mut::<Layout>(up).unwrap().height = Size::Px(tall - 6.);
            }
            if *on {
                fill(
                    w,
                    up,
                    if at == label {
                        CHOSEN
                    } else {
                        Color::TRANSPARENT
                    },
                );
            }
            at = up;
        }
    }
}

/// What went wrong loading, and what importing a profile would add.
fn trouble(w: &mut World, s: &mut State, well: Entity) {
    if s.error.is_none() && s.pending.is_none() {
        return;
    }
    let dock = node(
        w,
        well,
        Layout {
            width: Size::Fill,
            ..Layout::column()
        },
    );
    centred(w, dock);
    w.insert(
        dock,
        Absolute {
            left: Some(0.),
            right: Some(0.),
            top: Some(EDGE + FACE + GAP + 4.),
            ..Default::default()
        },
    );
    w.insert(dock, PointerPassThrough);
    let wide = (width(w, s) - 2. * EDGE).min(CARD_WIDTH);
    let sheet = node(
        w,
        dock,
        Layout {
            width: Size::Px(wide),
            height: Size::Hug,
            padding: 12.,
            gap: 10.,
            ..Layout::column()
        },
    );
    panel(w, sheet, 16.);
    over(s, sheet);
    importing(w, s, sheet);
    failed(w, s, sheet);
}

/// The bar at the foot, under what's open or what to do next.
fn foot(w: &mut World, s: &mut State, well: Entity) {
    let dock = node(
        w,
        well,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: GAP,
            ..Layout::column()
        },
    );
    centred(w, dock);
    w.insert(
        dock,
        Absolute {
            left: Some(0.),
            right: Some(0.),
            bottom: Some(EDGE),
            ..Default::default()
        },
    );
    w.insert(dock, PointerPassThrough);
    let room = width(w, s) - 2. * EDGE;
    side(w, s, dock, Some(room.min(CARD_WIDTH)));
    if let Some(card) = card(w, s) {
        over(s, card);
    } else {
        hint(w, s, dock);
    }
    let said = if s.asking { &s.space.said } else { &s.notice };
    if let Some(said) = said.clone() {
        let pill = node(w, dock, hug(Layout::row(), 0.));
        let pad = Padding {
            left: 14.,
            right: 14.,
            top: 7.,
            bottom: 7.,
        };
        w.insert(pill, pad);
        panel(w, pill, 15.);
        over(s, pill);
        say(w, pill, &space::clip(&said, 96), 13., 460, BRIGHT);
    }
    bar(w, s, dock, room.min(BAR_WIDTH));
}

/// The floating card, when something is open.
pub(in super::super) fn card(w: &World, s: &State) -> Option<Entity> {
    let body = s.card.filter(|e| w.is_alive(*e))?;
    w.get::<Parent>(body).map(|p| p.entity)
}

/// How tall the card may be, so the pearl it's about still shows above it.
/// The rest of it scrolls.
pub(in super::super) fn card_room(s: &State) -> f32 {
    let below = s.space.size[1] * (1. - orb::MIDDLE);
    (below - PEARL - GAP - BAR - EDGE).max(130.)
}

/// What to do next, or why there's nothing to see.
fn hint(w: &mut World, s: &mut State, dock: Entity) {
    let new = s.space.fresh && !s.orb.unsupported && (s.context.is_some() || !s.loading());
    // What to tell goes under why, where they don't fit side by side.
    let axis = if new && width(w, s) < ROOMY {
        Layout::column()
    } else {
        Layout::row()
    };
    let row = node(w, dock, hug(axis, 10.));
    centred(w, row);
    w.insert(row, PointerPassThrough);
    let pad = Padding {
        bottom: 14.,
        ..Padding::default()
    };
    w.insert(row, pad);
    let line = |w: &mut World, words: &str| {
        say(w, row, words, 14.5, 440, SOFT);
    };
    if s.orb.unsupported {
        line(
            w,
            "This device can't draw the orb. The list shows the same things.",
        );
    } else if s.context.is_none() && s.loading() {
        line(w, "Reading what Medousa knows…");
    } else if new {
        line(w, "Nothing here yet. Tell Medousa about:");
        let chips = node(w, row, hug(Layout::row(), 10.));
        w.insert(chips, PointerPassThrough);
        for (name, start) in space::EXAMPLES {
            let id = act(s, Action::Correct(start.into()));
            let chip = node(w, chips, hug(Layout::row(), 0.));
            panel(w, chip, style::ACTION_SIZE / 2.);
            let h = style::document_action(w, chip, id, name, true);
            w.insert(h.root, Radius(style::ACTION_SIZE / 2.));
            middle(w, h.label);
            ink(w, h.label, BRIGHT);
        }
    } else if let Some(k) = s.felt {
        let part = space::PARTS[k];
        let said = match space::felt_like(s, k) {
            0 => format!("No memory felt mostly like {part}"),
            1 => format!("1 memory felt mostly like {part}"),
            n => format!("{n} memories felt mostly like {part}"),
        };
        line(w, &said);
        panel(w, row, 18.);
        let pad = Padding {
            left: 16.,
            right: 6.,
            top: 2.,
            bottom: 2.,
        };
        w.insert(row, pad);
        let id = act(s, Action::Felt(None));
        let h = style::document_action(w, row, id, "Show all", true);
        ink(w, h.label, BRIGHT);
    } else if !s.orb.inside && s.space.level == space::Level::All {
        mouse(w, row);
        line(w, "Scroll to explore");
    } else {
        despawn(w, row);
        return;
    }
    over(s, row);
}

/// A mouse, for scrolling.
fn mouse(w: &mut World, row: Entity) {
    let sized = |width: f32, height: f32| Layout {
        width: Size::Px(width),
        height: Size::Px(height),
        ..Layout::column()
    };
    let body = node(w, row, sized(17., 26.));
    w.insert(body, Radius(8.5));
    let edge = Border {
        color: SOFT,
        width: 1.25,
    };
    w.insert(body, edge);
    w.insert(body, IgnorePointer);
    let wheel = node(w, body, sized(2., 6.));
    w.insert(
        wheel,
        Absolute {
            left: Some(7.5),
            top: Some(5.),
            ..Default::default()
        },
    );
    w.insert(wheel, Radius(1.));
    fill(w, wheel, BRIGHT);
}

/// The bar: ask what Medousa remembers, or tell it something.
fn bar(w: &mut World, s: &mut State, dock: Entity, width: f32) {
    let bar = node(
        w,
        dock,
        Layout {
            width: Size::Px(width),
            height: Size::Px(BAR),
            gap: 10.,
            ..Layout::row()
        },
    );
    w.insert(bar, Align::center());
    let pad = Padding {
        left: 11.,
        right: (BAR - SEND) / 2.,
        ..Padding::default()
    };
    w.insert(bar, pad);
    panel(w, bar, BAR / 2.);
    over(s, bar);
    let names = [("Ask", s.asking), ("Tell", !s.asking)];
    let actions = [Action::Asking(true), Action::Asking(false)];
    switch(w, s, bar, &names, actions);
    let (words, placeholder, name) = if s.asking {
        let hint = "What do you remember?".to_string();
        (s.ask_text.clone(), hint, "Ask what Medousa remembers")
    } else {
        let hint = suggestion(s);
        (
            s.teach_text.clone(),
            hint,
            "Tell Medousa something about you",
        )
    };
    let ui = w.resource::<UiTheme>().cloned().unwrap_or_default();
    let field = w.spawn((
        Layout {
            width: Size::Fill,
            min_width: 0.,
            height: Size::Px(40.),
            padding: 9.,
            ..Layout::column()
        },
        Label::new(words),
        Focusable,
        Prompt {
            submit_on_enter: true,
            max_lines: 1,
            ..Default::default()
        },
        Placeholder::new(placeholder),
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    ));
    let style = TextStyle {
        size: 15.5 * ui.text_scale,
        ..ui.typography(Typography::Reading)
    };
    w.insert(field, style);
    ink(w, field, BRIGHT);
    set_parent(w, field, bar);
    let (action, name, ready) = if s.asking {
        s.ask = Some(field);
        (Action::Ask, "Ask", true)
    } else {
        s.teach = Some(field);
        (Action::Remember, "Remember", s.mutation.is_none())
    };
    let id = act(s, action);
    let h = style::icon_action(w, bar, id, Icon::ArrowUp, name, ready);
    let layout = w.get_mut::<Layout>(h.root).unwrap();
    (layout.width, layout.height) = (Size::Px(SEND), Size::Px(SEND));
    w.insert(h.root, Radius(SEND / 2.));
    fill(w, h.root, CHOSEN);
    ink(w, h.label, BRIGHT);
}

/// The card rises into place as the camera reaches what it's about.
pub(in super::super) fn arrive(w: &mut World, s: &State, near: f32) {
    let Some(card) = card(w, s) else {
        return;
    };
    let shown = if motion::reduced_motion(w) {
        1.
    } else {
        ((near - 0.55) / 0.4).clamp(0., 1.)
    };
    w.insert(card, Opacity(shown));
}

/// The style something had, and what [`night`] gave it instead.
struct Night {
    own: UiStyle,
    given: UiStyle,
}
impl Component for Night {}

/// By day, gives everything floating on the orb the colours it would have at
/// night: whatever it takes from the theme, it takes from the theme's dark
/// side. Runs each frame, since a control's colours follow the pointer.
pub(in super::super) fn night(w: &mut World, s: &State) {
    let Some(ui) = w.resource::<UiTheme>().cloned() else {
        return;
    };
    let day = ui.appearance == Appearance::Light && s.mode == Mode::Space;
    let dark = UiTheme {
        appearance: Appearance::Dark,
        ..ui
    };
    if !day {
        return;
    }
    let mut left: Vec<Entity> = s.over.iter().copied().filter(|e| w.is_alive(*e)).collect();
    while let Some(e) = left.pop() {
        left.extend(children_of(w, e));
        let now = w.get::<UiStyle>(e).cloned();
        let own = match (w.get::<Night>(e), &now) {
            (Some(n), Some(now)) if n.given == *now => n.own.clone(),
            _ => now.clone().unwrap_or_default(),
        };
        let recipe = w
            .get::<UiRecipe>(e)
            .map(|r| r.0.clone())
            .unwrap_or_default();
        let shade = |own: Option<UiColor>, recipe: Option<UiColor>| {
            own.or(recipe).map(|c| UiColor::Explicit(c.resolve(&dark)))
        };
        let given = UiStyle {
            background: shade(own.background, recipe.background),
            foreground: shade(own.foreground, recipe.foreground),
            ..own.clone()
        };
        if given != own && now.as_ref() != Some(&given) {
            w.insert(e, given.clone());
            w.insert(e, Night { own, given });
        }
        if let Some(token) = w.get::<style::SemanticBorder>(e).map(|b| b.0) {
            w.remove::<style::SemanticBorder>(e);
            if let Some(border) = w.get_mut::<Border>(e) {
                border.color = dark.color(token);
            }
        }
    }
}
