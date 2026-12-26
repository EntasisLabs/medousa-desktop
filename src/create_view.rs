//! Create's sidebar (search, a new canvas, pinned and recent projects) and the
//! frame the canvas and the controls over it mount into.
use super::*;
use crate::native_style as visual;
use rndr_ui::controls::{ButtonProps, NavigationMeta, NavigationRow};
use rndr_ui::{Token, Typography, UiId, UiStyle, text};

pub(super) struct Parts {
    pub sidebar: Entity,
    pub search: Entity,
    pub new: (u64, Entity),
    pub header: Entity,
    pub list: Entity,
    pub editor: Entity,
    pub empty: Entity,
    pub slot: Entity,
    pub chrome: super::canvas::Chrome,
}

fn panel(w: &mut World, parent: Entity, layout: Layout) -> Entity {
    let e = w.spawn((layout,));
    set_parent(w, e, parent);
    e
}

/// A clear text field for a well, `height` tall while it holds one line.
pub(super) fn field(w: &mut World, parent: Entity, name: &str, height: f32) -> Entity {
    let e = panel(
        w,
        parent,
        Layout {
            width: Size::Fill,
            min_height: height,
            ..Layout::column()
        },
    );
    w.insert(e, Label::new(""));
    w.insert(e, TextField);
    snug(w, e, height);
    w.get_mut::<LabelBox>(e).unwrap().inset_y = (height - 20.) / 2.;
    w.insert(
        e,
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    );
    w.insert(
        e,
        UiStyle {
            foreground: Some(Token::Text.into()),
            typography: Some(Typography::Label),
            ..Default::default()
        },
    );
    e
}
fn snug(w: &mut World, field: Entity, height: f32) {
    w.get_mut::<Layout>(field).unwrap().min_height = height;
    w.insert(field, RetainLabelBox);
    w.insert(
        field,
        LabelBox {
            inset_x: 8.,
            inset_y: (height - 24.) / 2.,
            min_height: height,
        },
    );
}

pub(super) fn mount(w: &mut World, root: Entity, slot_id: u64) -> Parts {
    let sidebar = panel(
        w,
        root,
        Layout {
            width: Size::Px(288.),
            height: Size::Fill,
            gap: 8.,
            ..Layout::column()
        },
    );
    visual::navigation_frame(w, sidebar);
    let top = panel(
        w,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 4.,
            ..Layout::row()
        },
    );
    w.insert(
        top,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let search = sidebar::search_field(w, top, "Search canvases", "Search canvases");
    let new = next();
    let button = visual::icon_action(w, top, new, Icon::Plus, "New canvas", true).root;
    let header = panel(
        w,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 4.,
            ..Layout::row()
        },
    );
    let list = panel(
        w,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 2.,
            ..Layout::column()
        },
    );
    w.insert(list, Scroll::default());
    let main = panel(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            ..Layout::column()
        },
    );
    crate::ui::chrome::frame_body(w, main);
    let editor = panel(
        w,
        main,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
    );
    w.insert(editor, Hidden);
    // The canvas fills the editor; tools, style, zoom and details float
    // over it, as in medousa-home's editor.
    let body = panel(
        w,
        editor,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
    );
    let slot = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            min_width: 0.,
            min_height: 0.,
            ..Layout::column()
        },
        SurfaceSlot { id: slot_id },
        Semantics {
            name: Some("Canvas".into()),
            ..Default::default()
        },
    ));
    set_parent(w, slot, body);
    let chrome = super::canvas::mount(w, body, slot);
    let empty = panel(
        w,
        main,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    w.insert(
        empty,
        Align {
            items: Items::Center,
            justify: Justify::Center,
        },
    );
    Parts {
        sidebar,
        search,
        new: (new, button),
        header,
        list,
        editor,
        empty,
        slot,
        chrome,
    }
}

pub(super) fn render(w: &mut World, s: &mut State) {
    let open = s.editor_loaded(w);
    let shown = format!(
        "{:?}|{:?}|{open}|{}|{:?}|{:?}|{:?}|{:?}|{}",
        s.projects,
        s.open,
        s.query,
        s.creating.as_ref().map(|c| c.pending),
        s.lists,
        s.sources,
        s.scope,
        s.message
    );
    // Keep the search input and New anchor alive across redraws.
    if w.get::<HeaderKey>(s.header)
        .is_none_or(|k| k.0 != header_key(s))
    {
        let key = header_key(s);
        for e in children_of(w, s.header) {
            despawn(w, e);
        }
        s.actions
            .retain(|_, a| !matches!(a, Action::Scope | Action::Availability));
        let id = next();
        sidebar::scope_button(
            w,
            s.header,
            id,
            s.scope
                .as_deref()
                .map_or("All workshops", |owner| s.label(owner)),
        );
        s.actions.insert(id, Action::Scope);
        if !s.warning_details().is_empty() {
            let id = next();
            sidebar::warning_button(w, s.header, id, "Canvas workshop availability");
            s.actions.insert(id, Action::Availability);
        }
        w.insert(s.header, HeaderKey(key));
    }
    if s.shown == shown {
        return;
    }
    s.shown = shown;
    // The canvas controls share this table and are drawn on their own.
    let new = s.new.0;
    s.actions.retain(|id, a| {
        *id == new || matches!(a, Action::Canvas(_) | Action::Scope | Action::Availability)
    });
    for root in [s.list_body, s.empty] {
        if let Some(f) = w.resource::<Focus>().and_then(|f| f.entity)
            && crate::surfaces::descendant(w, f, root)
        {
            w.resource_mut::<Focus>().unwrap().entity = None;
        }
        for e in children_of(w, root) {
            despawn(w, e);
        }
    }
    list(w, s);
    let (shown, hidden) = match open {
        true => (s.editor, s.empty),
        false => (s.empty, s.editor),
    };
    w.remove::<Hidden>(shown);
    w.insert(hidden, Hidden);
    if !open {
        landing(w, s);
    }
}

struct HeaderKey(String);
impl Component for HeaderKey {}
fn header_key(s: &State) -> String {
    format!(
        "{:?}|{:?}|{}",
        s.scope,
        s.scope.as_deref().map(|owner| s.label(owner)),
        !s.warning_details().is_empty()
    )
}
fn visible(s: &State, p: &Project) -> bool {
    s.scope.as_ref().is_none_or(|owner| p.owner == *owner)
}
fn list(w: &mut World, s: &mut State) {
    let body = s.list_body;
    let query = s.query.to_lowercase();
    let projects: Vec<_> = s
        .projects
        .iter()
        .filter(|p| visible(s, p))
        .filter(|p| {
            projects::named(&p.title).to_lowercase().contains(&query)
                || s.label(&p.owner).to_lowercase().contains(&query)
        })
        .cloned()
        .collect();
    let (pinned, recent): (Vec<_>, Vec<_>) = projects.iter().partition(|p| p.pinned);
    for (title, group) in [("Pinned", pinned), ("Recent", recent)] {
        if group.is_empty() {
            continue;
        }
        let e = line(w, body, title);
        visual::section_heading(w, e);
        for p in group {
            row(w, s, p);
        }
    }
    if projects.is_empty() {
        let loading = s
            .lists
            .keys()
            .any(|owner| s.scope.as_ref().is_none_or(|scope| scope == owner));
        let status = if loading {
            "Loading canvases…"
        } else if !query.is_empty() {
            "No matches."
        } else if !s.warning_details().is_empty() {
            "No canvases from available workshops."
        } else {
            "No projects yet."
        };
        line(w, body, status);
    }
    if let Some(c) = &s.creating {
        // A failed write is never redirected. Leaving it only stops retrying;
        // a request with a lost response may already exist on its owner.
        line(
            w,
            body,
            &format!("New canvas · {}", destination_name(&c.label)),
        );
        if c.pending.is_none() {
            if !s.message.is_empty() {
                line(w, body, &s.message);
            }
            let online = s.can_create(&c.owner);
            for (label, action, enabled) in [
                ("Retry creation", Action::Retry, online),
                ("Stop retrying", Action::CancelCreation, true),
            ] {
                let id = next();
                visual::document_action(w, body, id, label, enabled);
                s.actions.insert(id, action);
            }
        }
    } else if !s.message.is_empty() && !s.editor_loaded(w) {
        line(w, body, &s.message);
        let id = next();
        visual::document_action(w, body, id, "Refresh canvases", true);
        s.actions.insert(id, Action::Refresh);
    }
}
fn line(w: &mut World, parent: Entity, value: &str) -> Entity {
    let e = text(w, parent, value, Typography::Secondary).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    w.insert(
        e,
        LabelBox {
            inset_x: 8.,
            inset_y: 5.,
            min_height: 0.,
        },
    );
    e
}
fn metadata(s: &State, p: &Project) -> Option<String> {
    let when = visual::relative_day_str(&p.updated_at);
    let owner = s.label(&p.owner);
    let status = if s.route(&p.owner).is_none() {
        "Offline"
    } else {
        ""
    };
    let text = [owner, status, when.as_str()]
        .into_iter()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    (!text.is_empty()).then_some(text)
}
fn row(w: &mut World, s: &mut State, p: &Project) {
    let id = next();
    let key = p.key();
    let mut props = ButtonProps::new(projects::named(&p.title), HostIntent::Command(id));
    let secondary = metadata(s, p);
    props.description = secondary.clone().unwrap_or_default();
    let meta = NavigationMeta {
        selected: s.open.as_ref() == Some(&key),
        secondary,
        ..Default::default()
    };
    let h = NavigationRow::mount(w, s.list_body, UiId(id), props, meta).unwrap();
    w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(44.);
    w.insert(h.root, Radius(visual::CONTROL_RADIUS));
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    offers(w, h.root, key.clone());
    s.actions.insert(id, Action::Open(key));
}
fn offers(w: &mut World, e: Entity, key: ProjectKey) {
    crate::menus::attach(w, e, move |w| {
        with_state(w, |w, s| projects::menu(w, s, &key, e)).unwrap_or_default()
    });
}

fn landing(w: &mut World, s: &mut State) {
    let opening = s.open.is_some();
    let purpose = match opening {
        true => "Opening…",
        false => "Sketch, mark up and compose on a canvas you and Medousa share.",
    };
    let landing = visual::landing(w, s.empty, Icon::PenTool, "Create", purpose);
    if opening {
        return;
    }
    for starter in Starter::ALL {
        let id = next();
        let (icon, name) = (starter.icon(), starter.label());
        visual::landing_tile(w, landing.actions, id, icon, name, s.creating.is_none());
        s.actions.insert(id, Action::New(starter));
    }
    let mut recent: Vec<_> = s
        .projects
        .iter()
        .filter(|p| visible(s, p))
        .cloned()
        .collect();
    recent.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    if !recent.is_empty() {
        visual::landing_section(w, landing.list, "Recent");
    }
    for p in recent.into_iter().take(5) {
        let id = next();
        let when = metadata(s, &p);
        let h = visual::landing_row(w, landing.list, id, projects::named(&p.title), when);
        offers(w, h.root, p.key());
        s.actions.insert(id, Action::Open(p.key()));
    }
}
