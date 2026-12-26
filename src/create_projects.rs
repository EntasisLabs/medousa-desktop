//! Naming, pinning and deleting a project, from its row or its own title.
use super::*;
use crate::menus::{self, Menu};
use crate::native_style as visual;
use rndr_canvas::Operation;
use rndr_ui::{OverlayHandle, Popover, Typography, text};

pub(super) struct Rename {
    project: ProjectKey,
    popup: OverlayHandle,
    field: Entity,
}

pub(super) fn named(title: &str) -> &str {
    match title.trim() {
        "" => "Untitled canvas",
        title => title,
    }
}
pub(super) fn sort(projects: &mut [Project]) {
    projects.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.owner.cmp(&b.owner))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn editor<'a>(w: &'a World, s: &State, key: &ProjectKey) -> Option<&'a CanvasEditor> {
    if s.open.as_ref() != Some(key) || !s.editor_loaded(w) {
        return None;
    }
    w.resource::<CanvasView>().map(|v| &v.editor)
}

/// `anchor` is what the name field opens beside.
pub(super) fn menu(w: &World, s: &State, key: &ProjectKey, anchor: Entity) -> Menu {
    let p = s
        .projects
        .iter()
        .find(|p| p.key() == *key)
        .cloned()
        .or_else(|| {
            let d = &editor(w, s, key)?.mutation().document;
            Some(Project {
                owner: key.owner.clone(),
                summary: CreativeProjectSummary {
                    id: d.id.clone(),
                    title: d.title.clone(),
                    pinned: d.pinned,
                    revision: d.revision,
                    updated_at: d.updated_at.clone(),
                },
            })
        });
    let Some(p) = p else {
        return Menu::default();
    };
    let online = s.route(&key.owner).is_some();
    let mut menu = Menu::default();
    if s.open.as_ref() != Some(key) {
        let key = key.clone();
        menu = menu
            .item("Open", move |w| perform(w, Action::Open(key.clone())))
            .enabled(online);
    }
    let project = p.clone();
    menu = menu
        .item("Rename…", move |w| {
            with_state(w, |w, s| rename(w, s, &project, anchor));
        })
        .enabled(online);
    let pin = if p.pinned { "Unpin" } else { "Pin" };
    let (project, pinned) = (p.key(), !p.pinned);
    menu = menu
        .item(pin, move |w| {
            with_state(w, |w, s| {
                change(w, s, &project, pin, Operation::Pin { pinned })
            });
        })
        .enabled(online);
    let settled = delete_ready(w, s, key);
    let question = format!(
        "Delete {} from {} for good?",
        named(&p.title),
        destination_name(s.label(&key.owner))
    );
    menu.separator()
        .item("Delete…", move |w| {
            menus::confirm(w, question, "Delete", move |w| {
                with_state(w, |w, s| {
                    s.observe_sources(w);
                    let key = p.key();
                    if s.route(&key.owner).is_none() || !delete_ready(w, s, &key) {
                        return;
                    }
                    let revision =
                        editor(w, s, &key).map_or(p.revision, |e| e.mutation().document.revision);
                    s.enqueue_for(key.owner, None, Kind::Delete(key.id, revision));
                });
            });
        })
        .danger()
        .enabled(online && settled)
}
fn delete_ready(w: &World, s: &State, key: &ProjectKey) -> bool {
    s.open.as_ref() != Some(key)
        || (s.opening.is_none()
            && can_deactivate(w)
            && s.can_switch(w)
            && editor(w, s, key).is_some_and(|e| !e.is_saving() && !e.is_stalled()))
}

/// Through the canvas when it is open, so it keeps its place among edits.
pub(super) fn change(
    w: &mut World,
    s: &mut State,
    key: &ProjectKey,
    label: &str,
    operation: Operation,
) {
    s.observe_sources(w);
    if s.route(&key.owner).is_none() {
        s.message = format!("{} is unavailable.", s.label(&key.owner));
        s.redraw = true;
        return;
    }
    if editor(w, s, key).is_some() {
        let v = w.resource_mut::<CanvasView>().unwrap();
        v.editor.commit(label, vec![operation]);
        s.chrome.redraw();
        return;
    }
    let Some(p) = s.projects.iter().find(|p| p.key() == *key) else {
        return;
    };
    let transaction = Transaction {
        id: uuid(),
        expected_revision: p.revision,
        label: label.into(),
        operations: vec![operation],
    };
    s.enqueue_for(
        key.owner.clone(),
        None,
        Kind::Change(key.id.clone(), transaction),
    );
}

pub(super) fn rename(w: &mut World, s: &mut State, p: &Project, anchor: Entity) {
    close(w, s);
    // Its row may have been redrawn; the search above the rows has not.
    let anchor = match w.is_alive(anchor) {
        true => anchor,
        false => children_of(w, s.sidebar)[0],
    };
    let Ok(popup) = Popover::new(w, anchor, "Rename canvas") else {
        return;
    };
    let solid = rndr_ui::SurfaceAppearance::Solid(rndr_ui::Token::Overlay.into());
    let _ = popup.set_appearance(w, Some(solid));
    let layout = w.get_mut::<Layout>(popup.root).unwrap();
    (layout.padding, layout.gap) = (10., 8.);
    let title = text(w, popup.root, "Name", Typography::Secondary).unwrap();
    visual::section_heading(w, title);
    let well = Layout {
        width: Size::Fill,
        height: Size::Hug,
        ..Layout::row()
    };
    let well = visual::inset_well(w, popup.root, well, visual::CONTROL_RADIUS + 2.);
    let field = view::field(w, well, "Canvas name", 32.);
    let name = named(&p.title);
    w.insert(field, Label::new(name));
    w.insert(field, Focusable);
    // Typing replaces the name.
    let caret = Caret {
        index: name.len(),
        anchor: 0,
    };
    w.insert(field, caret);
    if popup.open(w, Some(field)).is_ok() {
        s.rename = Some(Rename {
            project: p.key(),
            popup,
            field,
        });
    }
}
fn close(w: &mut World, s: &mut State) {
    if let Some(r) = s.rename.take() {
        let _ = r.popup.destroy(w);
    }
}
/// Enter saves the name; Escape or a press elsewhere leaves it.
pub(super) fn tick(w: &mut World, s: &mut State) {
    let Some(r) = &s.rename else {
        return;
    };
    let name = events::<Submitted>(w)
        .iter()
        .find(|e| e.entity == r.field)
        .map(|e| e.text.trim().to_owned());
    if let Some(title) = name {
        let project = r.project.clone();
        close(w, s);
        if !title.is_empty() {
            change(w, s, &project, "Rename", Operation::Rename { title });
        }
    } else if !r.popup.is_open(w) {
        close(w, s);
    }
}
