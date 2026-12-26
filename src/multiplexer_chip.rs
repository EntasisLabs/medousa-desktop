//! "Open in Workspace": what Workspace opened from a view stays out of that
//! view's own tabs. One compact chip at the end of the view's tab row counts
//! those items and lists them, to open one here or show it in Workspace.
use super::*;
use crate::menus::Menu;

/// Views whose tabs Workspace keeps its own items out of.
pub(super) fn tucks(surface: SurfaceId) -> bool {
    VIEWS.contains(&surface)
}
/// Views with a chip, in slot order.
const VIEWS: [SurfaceId; 4] = [
    SurfaceId::Chat,
    SurfaceId::Code,
    SurfaceId::Notes,
    SurfaceId::Terminal,
];
/// Views with a chip, in slot order: the tabbed views, then Create and
/// Reviews, which show one item at a time and share it with Workspace.
const CHIPPED: [SurfaceId; 6] = [
    SurfaceId::Chat,
    SurfaceId::Code,
    SurfaceId::Notes,
    SurfaceId::Terminal,
    SurfaceId::Create,
    SurfaceId::Reviews,
];
const CHIP: [u64; 6] = [
    0x5743_4800,
    0x5743_4801,
    0x5743_4802,
    0x5743_4803,
    0x5743_4804,
    0x5743_4805,
];
/// The panes `surface` keeps out of its own tabs for Workspace.
fn tucked_panes(w: &World, surface: SurfaceId) -> std::collections::HashSet<Entity> {
    match surface {
        SurfaceId::Chat => crate::ui::conversations::workspace_tucked(w),
        SurfaceId::Code => crate::code::workspace_tucked(w),
        SurfaceId::Notes => crate::notes::workspace_tucked(w),
        SurfaceId::Terminal => crate::terminal::workspace_tucked(w),
        _ => Default::default(),
    }
}
/// Items opened only for Workspace from `surface`, with the desktop holding each.
pub(crate) fn tucked(
    w: &World,
    surface: SurfaceId,
) -> Vec<(Resource, String, String, Option<Entity>)> {
    let Some(s) = w.resource::<State>() else {
        return Vec::new();
    };
    if matches!(surface, SurfaceId::Create | SurfaceId::Reviews) {
        return single(w, s, surface);
    }
    let panes = tucked_panes(w, surface);
    s.items
        .iter()
        .filter(|i| super::surface(&i.resource) == surface && panes.contains(&i.entity))
        .filter_map(|i| {
            let desktop = s.model.desktops.iter().find(|d| {
                d.groups
                    .iter()
                    .any(|g| g.tabs.iter().any(|t| t.resource == i.resource))
            })?;
            Some((
                i.resource.clone(),
                i.title.clone(),
                desktop.name.clone(),
                Some(i.entity),
            ))
        })
        .collect()
}
/// Create and Reviews show one item at a time: Workspace's are the ones on
/// its desktops other than the one the view shows now.
fn single(
    w: &World,
    s: &State,
    surface: SurfaceId,
) -> Vec<(Resource, String, String, Option<Entity>)> {
    let here = |r: &Resource| match r {
        Resource::Create {
            document_id,
            workshop_id,
        } => crate::create::place(w).flatten()
            == Some((workshop_id.clone(), document_id.clone())),
        Resource::Review { work_id, .. } => {
            crate::reviews::place(w).flatten().as_ref() == Some(work_id)
        }
        _ => true,
    };
    let mut out: Vec<(Resource, String, String, Option<Entity>)> = Vec::new();
    for d in &s.model.desktops {
        for t in d.groups.iter().flat_map(|g| &g.tabs) {
            if super::surface(&t.resource) == surface
                && !here(&t.resource)
                && !out.iter().any(|o| o.0 == t.resource)
            {
                out.push((t.resource.clone(), t.title.clone(), d.name.clone(), None));
            }
        }
    }
    out
}
/// Keep each chip's count current while its view is shown.
pub(super) fn update(w: &mut World) {
    let active = crate::surfaces::active(w);
    for (i, surface) in CHIPPED.into_iter().enumerate() {
        let count = if active == surface {
            tucked(w, surface).len()
        } else {
            0
        };
        let host = crate::ui::chrome::chip_host(w, i);
        let Some(host) = host else { continue };
        let known = w
            .resource::<State>()
            .and_then(|s| s.chips[i])
            .filter(|c| w.get::<Layout>(c.0).is_some());
        let (root, digits, shown) = match known {
            Some(chip) => chip,
            None => {
                // The same square, Lucide-drawn icon as the band's other
                // buttons, with the count beside it inside the one button.
                let mut props = ButtonProps::new("Open in Workspace", HostIntent::Command(CHIP[i]));
                props.variant = controls::ButtonVariant::Quiet;
                let Ok(h) = controls::IconButton::icon(
                    w,
                    host,
                    UiId(CHIP[i]),
                    Icon::House,
                    "Open in Workspace",
                    props,
                ) else {
                    continue;
                };
                if let Some(b) = w.get_mut::<LabelBox>(h.label) {
                    b.inset_x = 0.;
                }
                crate::native_style::action_hint(w, h.root, "Open in Workspace");
                *w.get_mut::<Layout>(h.root).unwrap() = Layout {
                    width: Size::Px(crate::native_style::ACTION_SIZE),
                    height: Size::Px(crate::native_style::ACTION_SIZE),
                    ..Layout::row()
                };
                let face = w.get::<Parent>(h.label).map_or(h.root, |p| p.entity);
                if let Some(l) = w.get_mut::<Layout>(face) {
                    l.axis = Axis::Row;
                    l.gap = 3.;
                }
                w.insert(face, Align::center());
                let digits = text(w, face, "", Typography::Secondary).unwrap();
                w.insert(digits, IgnorePointer);
                if let Some(s) = w.resource_mut::<State>() {
                    s.chips[i] = Some((h.root, digits, usize::MAX));
                }
                // In Chat's row it sits just before the row's own buttons.
                if i == 0
                    && let Some(children) = w.get_mut::<Children>(host)
                    && let Some(at) = children.list.iter().position(|e| *e == h.root)
                {
                    let root = children.list.remove(at);
                    let before = children.list.len().saturating_sub(2);
                    children.list.insert(before, root);
                }
                (h.root, digits, usize::MAX)
            }
        };
        if count != shown {
            let label = count.to_string();
            if let Some(l) = w.get_mut::<Label>(digits) {
                l.text = label.clone();
            }
            // Room for the icon, then the count.
            let width = crate::native_style::ACTION_SIZE + 8. * label.len() as f32 + 4.;
            if let Some(l) = w.get_mut::<Layout>(root) {
                l.width = Size::Px(width);
            }
            if let Some(s) = w.resource_mut::<State>() {
                s.chips[i] = Some((root, digits, count));
            }
        }
        if count == 0 {
            if !w.has::<Hidden>(root) {
                w.insert(root, Hidden);
            }
        } else {
            w.remove::<Hidden>(root);
        }
    }
}
/// The chip's click: list what Workspace holds from this view.
pub(super) fn action(w: &mut World, id: u64) -> bool {
    let Some(i) = CHIP.iter().position(|c| *c == id) else {
        return false;
    };
    let surface = CHIPPED[i];
    let Some((anchor, _, _)) = w.resource::<State>().and_then(|s| s.chips[i]) else {
        return true;
    };
    let mut menu = Menu::default().heading("Open in Workspace");
    for (resource, title, desktop, _) in tucked(w, surface) {
        let label = if desktop.is_empty() {
            title
        } else {
            format!("{title}  ·  {desktop}")
        };
        let here = resource.clone();
        menu = menu.submenu(
            label,
            Menu::default()
                .item("Open here", move |w| open_here(w, &here))
                .item("Show in Workspace", move |w| show_in_workspace(w, &resource)),
        );
    }
    crate::menus::open_below(w, anchor, menu);
    true
}
/// Make a Workspace item one of this view's own, and show it there.
pub(crate) fn open_here(w: &mut World, resource: &Resource) {
    let target = super::surface(resource);
    if let Some(s) = w.resource_mut::<State>() {
        s.places.remove(&target);
    }
    // Create and Reviews show one item: switch the view to it.
    match resource {
        Resource::Create {
            document_id,
            workshop_id,
        } => {
            crate::surfaces::select(w, target);
            crate::create::return_to(w, Some((workshop_id.clone(), document_id.clone())));
            return;
        }
        Resource::Review { work_id, .. } => {
            crate::surfaces::select(w, target);
            crate::reviews::return_to(w, Some(work_id.clone()));
            return;
        }
        _ => {}
    }
    let Some(entity) = w
        .resource::<State>()
        .and_then(|s| s.items.iter().find(|i| &i.resource == resource))
        .map(|i| i.entity)
    else {
        return;
    };
    match target {
        SurfaceId::Chat => crate::ui::conversations::workspace_adopt(w, entity),
        SurfaceId::Code => {
            let owner = match resource {
                Resource::Code { workshop_id, .. } => Some(workshop_id.clone()),
                _ => None,
            };
            crate::code::workspace_adopt(w, entity, owner)
        }
        SurfaceId::Notes => crate::notes::workspace_adopt(w, entity),
        SurfaceId::Terminal => crate::terminal::workspace_adopt(w, entity),
        _ => {}
    }
}
/// Show the pane holding `resource`, on whichever desktop has it.
pub(crate) fn show_in_workspace(w: &mut World, resource: &Resource) {
    let Some((desktop, tab)) = w.resource::<State>().and_then(|s| {
        s.model.desktops.iter().find_map(|d| {
            d.groups
                .iter()
                .flat_map(|g| &g.tabs)
                .find(|t| &t.resource == resource)
                .map(|t| (d.id, t.id))
        })
    }) else {
        return;
    };
    ask(w, Ask::Tab { desktop, tab });
}
/// Items no desktop holds any more go back to their views, which close them.
pub(super) fn release(w: &mut World) {
    let Some(s) = w.resource::<State>() else {
        return;
    };
    let referenced: std::collections::HashSet<Resource> = s
        .model
        .desktops
        .iter()
        .flat_map(|d| &d.groups)
        .flat_map(|g| &g.tabs)
        .map(|t| t.resource.clone())
        .collect();
    let mut gone = Vec::new();
    for surface in VIEWS {
        let panes = tucked_panes(w, surface);
        gone.extend(
            s.items
                .iter()
                .filter(|i| {
                    panes.contains(&i.entity)
                        && s.held.contains(&i.resource)
                        && !referenced.contains(&i.resource)
                })
                .map(|i| (surface, i.entity)),
        );
    }
    w.resource_mut::<State>().unwrap().held = referenced;
    for (surface, entity) in gone {
        match surface {
            SurfaceId::Chat => crate::ui::conversations::workspace_release(w, entity),
            SurfaceId::Code => crate::code::workspace_release(w, entity),
            SurfaceId::Notes => crate::notes::workspace_release(w, entity),
            SurfaceId::Terminal => crate::terminal::workspace_release(w, entity),
            _ => {}
        }
    }
}
/// Workspace just opened `resource` for itself in its view: keep it out of
/// that view's tabs.
pub(super) fn tuck(w: &mut World, resource: &Resource) {
    let target = super::surface(resource);
    if !tucks(target) {
        return;
    }
    // A note may still be loading: Notes keeps it out of its tabs by key.
    if let Resource::Note {
        path,
        workshop_id,
        root_id,
    } = resource
    {
        crate::notes::workspace_hide(w, workshop_id, root_id.as_deref(), path);
        return;
    }
    let Some(entity) = items(w)
        .into_iter()
        .find(|i| &i.resource == resource)
        .map(|i| i.entity)
    else {
        return;
    };
    match target {
        SurfaceId::Chat => crate::ui::conversations::workspace_hide(w, entity),
        SurfaceId::Code => crate::code::workspace_hide(w, entity),
        SurfaceId::Terminal => crate::terminal::workspace_hide(w, entity),
        _ => {}
    }
}
/// A view shown again never lands on something only Workspace has open.
pub(super) fn settle(w: &mut World, target: SurfaceId) {
    match target {
        SurfaceId::Chat => crate::ui::conversations::leave_tucked(w),
        SurfaceId::Code => crate::code::leave_tucked(w),
        SurfaceId::Notes => crate::notes::leave_tucked(w),
        SurfaceId::Terminal => crate::terminal::leave_tucked(w),
        _ => {}
    }
}
