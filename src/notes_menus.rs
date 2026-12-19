//! What right-clicking a note, a folder or an open note's tab offers.
use super::management::{Action as Manage, clean, idle};
use super::*;
use crate::menus::{self, Menu};

/// Through the same gates as the buttons that do this.
fn act(w: &mut World, a: Action) {
    let Some(n) = w.resource_mut::<Notes>() else {
        return;
    };
    let id = next();
    n.actions.insert(id, a);
    action(w, &HostIntent::Command(id));
}
fn manage(menu: Menu, label: &str, a: Manage) -> Menu {
    menu.item(label, move |w| act(w, Action::Manage(a)))
}
fn copy_path(menu: Menu, path: &str) -> Menu {
    let path = sources::path(path).into_owned();
    menu.item("Copy path", move |w| menus::copy(w, path))
}
/// `folder` is a path, or a folder row's key when several workshops are open.
fn new_beside(n: &Notes, menu: Menu, folder: String) -> Menu {
    manage(menu, "New note here…", Manage::New(folder)).enabled(idle(n))
}

pub(super) fn note(n: &Notes, path: &str) -> Menu {
    let mut menu = Menu::default();
    if n.selected.as_deref() != Some(path) {
        let path = path.to_owned();
        menu = menu.item("Open", move |w| act(w, Action::Open(path)));
    }
    // A draft stays where it is until it is saved.
    let free = idle(n) && clean(n, path);
    let folder = sources::parent_folder(path);
    menu = copy_path(menu, path).separator();
    if n.sources.enabled {
        let online =
            sources::reference(path).is_some_and(|(v, _)| n.sources.route(&v.owner).is_some());
        // Only a workshop's active vault takes new notes and trash.
        let writable = n.readable(path);
        if writable {
            menu = new_beside(n, menu, folder);
        }
        menu = manage(menu, "Rename or move…", Manage::Move(path.into())).enabled(free && online);
        if n.views.contains_key(path) {
            menu = manage(menu, "Close note", Manage::CloseNote(path.into())).enabled(free);
        }
        return if writable {
            trash(menu, path, free)
        } else {
            menu
        };
    }
    menu = new_beside(n, menu, folder);
    menu = manage(menu, "Rename or move…", Manage::Move(path.into())).enabled(free);
    if n.views.contains_key(path) {
        menu = manage(menu, "Close note", Manage::CloseNote(path.into())).enabled(free);
    }
    trash(menu, path, free)
}
fn trash(menu: Menu, path: &str, free: bool) -> Menu {
    let path = path.to_owned();
    let local = sources::path(&path);
    let name = local.rsplit('/').next().unwrap_or(&local);
    let question = format!("Move {name} to trash?");
    menu.separator()
        .item("Move to trash…", move |w| {
            menus::confirm(w, question, "Move to trash", move |w| {
                act(w, Action::Manage(Manage::ConfirmDelete(path)));
            });
        })
        .danger()
        .enabled(free)
}
/// A note's landing row or tab.
pub(super) fn attach(w: &mut World, e: Entity, path: String) {
    menus::attach(w, e, move |w| match w.resource::<Notes>() {
        Some(n) => note(n, &path),
        None => Menu::default(),
    });
}
/// The library tree reports its own right-clicks, by row.
pub(super) fn row(w: &mut World, n: &Notes, tree: Entity, id: NodeId, at: [f32; 2]) {
    if !can_deactivate_views(w, n) {
        return;
    }
    let menu = match n.tree_paths.get(&id) {
        Some(path) => note(n, path),
        None => {
            let folder = n.tree_ids.iter().find_map(|(key, v)| {
                (*v == id)
                    .then(|| key.strip_prefix("folder:").map(str::to_owned))
                    .flatten()
            });
            let Some(folder) = folder else { return };
            if n.sources.enabled {
                let mut menu = Menu::default();
                let writable = sources::folder_vault(&folder)
                    .is_some_and(|v| n.sources.supports_active_api(&v));
                let path = sources::folder_path(&folder);
                if !writable && path.is_empty() {
                    return;
                }
                if writable {
                    menu = new_beside(n, menu, folder);
                }
                if !path.is_empty() {
                    menu = copy_path(menu, &path);
                }
                menu
            } else {
                copy_path(new_beside(n, Menu::default(), folder.clone()), &folder)
            }
        }
    };
    menus::open_at(w, tree, at, menu);
}
