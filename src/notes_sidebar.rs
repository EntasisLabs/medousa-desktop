use super::*;
use rndr_ui::menu::{MenuAt, MenuEntry, MenuItem, open_menu};
#[derive(Clone, Copy)]
pub(super) enum Picker {
    Vault,
    Group,
    Mode,
}
const GROUPS: &[(&str, &str)] = &[
    ("Journal", "journal/"),
    ("Projects", "projects/"),
    ("Finance", "finance/"),
    ("Inbox", "inbox/"),
];
fn mode_name(mode: Browse) -> &'static str {
    match mode {
        Browse::Recent => "Recent",
        Browse::Folders => "Folders",
        Browse::All => "Modified",
    }
}
pub(super) fn sidebar_header(w: &mut World, n: &mut Notes, header: Entity) {
    let search = n.search.unwrap();
    let row = n.search_row.unwrap();
    if n.searching {
        w.insert(header, Hidden);
        w.remove::<Hidden>(row);
        w.remove::<Hidden>(search);
        for child in children_of(w, row) {
            if child != search {
                despawn(w, child);
            }
        }
        let id = next();
        visual::icon_action(w, row, id, Icon::X, "Close search", true);
        n.actions.insert(id, Action::SearchList);
        return;
    }
    w.remove::<Hidden>(header);
    w.insert(row, Hidden);
    w.insert(search, Hidden);
    if n.sources.enabled {
        merged_header(w, n, header);
        return;
    }
    let root = n
        .roots
        .iter()
        .find(|r| r.active)
        .map_or("Vault", |r| r.label.as_str());
    let group = GROUPS
        .iter()
        .find(|(_, prefix)| Some(*prefix) == n.group)
        .map_or("All notes", |(name, _)| *name);
    for (picker, label) in [
        (Picker::Vault, root),
        (Picker::Group, group),
        (Picker::Mode, mode_name(n.browse)),
    ] {
        let id = next();
        if !matches!(picker, Picker::Vault) {
            let slash = text(w, header, "/", Typography::Label).expect("breadcrumb separator");
            w.insert(
                slash,
                UiStyle {
                    foreground: Some(rndr_ui::Token::Secondary.into()),
                    ..UiStyle::default()
                },
            );
            w.get_mut::<Layout>(slash).unwrap().width = Size::Hug;
        }
        let h = visual::document_action(w, header, id, label, true);
        // Every crumb is sized to its own label so separators stay evenly
        // spaced; a short vault name leaves room for the longer group label.
        let fit = w.get_mut::<visual::FitLabel>(h.root).unwrap();
        (fit.min, fit.max) = match picker {
            Picker::Vault => (42., 96.),
            _ => (32., 120.),
        };
        w.get_mut::<LabelBox>(h.label).unwrap().inset_x = 2.;
        // Hug the face so the focus ring is uniform on every edge.
        *w.get_mut::<Layout>(h.root).unwrap() = Layout {
            padding: 1.,
            ..Layout::column()
        };
        n.actions.insert(id, Action::Picker(picker, h.root));
    }
    let spacer = w.spawn((Layout {
        width: Size::Fill,
        ..Layout::row()
    },));
    set_parent(w, spacer, header);
    for (icon, label, action, enabled) in [
        (
            Icon::Plus,
            "New note",
            Action::Manage(management::Action::New(String::new())),
            management::idle(n),
        ),
        (Icon::Search, "Filter notes", Action::SearchList, true),
    ] {
        let id = next();
        visual::icon_action(w, header, id, icon, label, enabled);
        n.actions.insert(id, action);
    }
}
pub(super) fn open_picker(w: &mut World, n: &mut Notes, picker: Picker, anchor: Entity) {
    if !can_deactivate_views(w, n) {
        return;
    }
    use management::Action as M;
    let mut actions = HashMap::new();
    let mut entry = |label: &str, action: Action, checked: Option<bool>, enabled: bool| {
        let id = next();
        actions.insert(id, action);
        let mut item = MenuItem::new(id, label).enabled(enabled);
        item.checked = checked;
        MenuEntry::from(item)
    };
    let mut entries = vec![];
    match picker {
        Picker::Group => {
            entries.push(entry(
                "All notes",
                Action::Group(None),
                Some(n.group.is_none()),
                true,
            ));
            for &(name, prefix) in GROUPS {
                entries.push(entry(
                    name,
                    Action::Group(Some(prefix)),
                    Some(n.group == Some(prefix)),
                    true,
                ));
            }
        }
        Picker::Mode if n.sources.enabled => {
            entries.push(entry(
                "Recent notes",
                Action::Browse(Browse::Recent),
                Some(n.browse == Browse::Recent),
                true,
            ));
            for (vault, _) in n
                .sources
                .vaults()
                .filter(|(v, _)| n.sources.scope.as_ref().is_none_or(|o| o == &v.owner))
                .take(200)
            {
                let label = n.sources.label(&vault);
                let selected = n.sources.folder.as_ref() == Some(&vault);
                entries.push(entry(&label, Action::Folder(vault), Some(selected), true));
            }
            entries.push(entry("Refresh", Action::Refresh, None, true));
        }
        Picker::Mode => {
            for mode in [Browse::Recent, Browse::Folders, Browse::All] {
                entries.push(entry(
                    mode_name(mode),
                    Action::Browse(mode),
                    Some(n.browse == mode),
                    true,
                ));
            }
        }
        Picker::Vault => {
            let idle = management::idle(n);
            for root in n.roots.iter().take(200) {
                entries.push(entry(
                    &root.label,
                    Action::Manage(M::Switch(root.id.clone())),
                    Some(root.active),
                    idle && !root.active,
                ));
            }
            entries.push(entry(
                "Manage vaults…",
                Action::Manage(M::Roots),
                None,
                idle,
            ));
            let mut tools = vec![
                entry("Refresh", Action::Refresh, None, idle),
                entry("Search whole vault…", Action::Manage(M::Search), None, idle),
                entry("Trash…", Action::Manage(M::Trash), None, idle),
            ];
            if let Some(path) = &n.selected {
                for (name, a) in [
                    ("Rename / move…", M::Move(path.clone())),
                    ("Move to trash…", M::Delete(path.clone())),
                    ("Close note", M::CloseNote(path.clone())),
                ] {
                    tools.push(entry(
                        name,
                        Action::Manage(a),
                        None,
                        idle && management::clean(n, path),
                    ));
                }
            }
            entries.push(MenuEntry::submenu("Vault tools", tools));
        }
    }
    if let Ok(menu) = open_menu(w, anchor, MenuAt::Below, &entries) {
        n.menu = Some((menu, actions));
    }
}

fn merged_header(w: &mut World, n: &mut Notes, header: Entity) {
    use crate::sidebar_sources as shared;
    let scope = n
        .sources
        .scope
        .as_deref()
        .map_or("All workshops", |o| n.sources.workshop_label(o));
    let id = next();
    let anchor = shared::scope_button(w, header, id, scope);
    n.actions.insert(id, Action::ScopeMenu(anchor));
    icon_button(
        w,
        header,
        n,
        Icon::Folder,
        "Choose vault folders",
        |anchor| Action::Picker(Picker::Mode, anchor),
        true,
    );
    let id = next();
    visual::icon_action(w, header, id, Icon::Search, "Search notes", true);
    n.actions.insert(id, Action::SearchList);
    if !n.sources.details(!n.filter.trim().is_empty()).is_empty() {
        let id = next();
        let anchor = shared::warning_button(w, header, id, "Notes workshop availability");
        n.actions.insert(id, Action::Availability(anchor));
    }
}

pub(super) fn scope_menu(w: &mut World, n: &Notes, anchor: Entity) {
    let menu = crate::sidebar_sources::scope_menu(
        &n.sources.inventory,
        n.sources.scope.as_deref(),
        pick_scope,
    );
    crate::menus::open_below(w, anchor, menu);
}
fn pick_scope(w: &mut World, scope: Option<String>) {
    let Some(n) = w.resource_mut::<Notes>() else {
        return;
    };
    if scope.as_ref().is_some_and(|o| {
        !n.sources
            .inventory
            .iter()
            .any(|s| s.owner.as_ref() == Some(o))
    }) {
        return;
    }
    n.sources.scope = scope;
    if n.sources
        .folder
        .as_ref()
        .is_some_and(|v| n.sources.scope.as_ref().is_some_and(|o| o != &v.owner))
    {
        n.sources.folder = None;
        n.browse = Browse::Recent;
        n.group = None;
        n.expanded.clear();
    }
    n.redraw = true;
}
pub(super) fn availability(w: &mut World, n: &Notes, anchor: Entity) {
    let menu = crate::sidebar_sources::warning_menu(
        &n.sources.details(!n.filter.trim().is_empty()),
        retry,
    );
    crate::menus::open_below(w, anchor, menu);
}
fn retry(w: &mut World) {
    let scope = w.resource::<Notes>().and_then(|n| n.sources.scope.clone());
    crate::workshops::retry_browse_connections(w, scope.as_deref());
    if let Some(n) = w.resource_mut::<Notes>() {
        sources::refresh(n, false);
    }
}
pub(super) fn select_folder(_w: &mut World, n: &mut Notes, vault: Vault) {
    if !n.sources.vaults().any(|(v, _)| v == vault)
        || n.sources.scope.as_ref().is_some_and(|o| o != &vault.owner)
    {
        return;
    }
    n.sources.folder = Some(vault);
    n.browse = Browse::Folders;
    n.group = None;
    n.expanded.clear();
    n.redraw = true;
}
