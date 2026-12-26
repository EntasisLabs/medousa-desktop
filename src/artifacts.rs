//! Workshop-owned HTML library. Only metadata lives in this retained surface;
//! guest HTML goes through the isolated preview and bounded fetch contract.
use crate::{
    menus::Menu,
    native_style as visual, sidebar_sources as sidebar,
    surfaces::SurfaceId,
    workshops::{self, BrowseSource},
};
use medousa_sdk::MedousaClient;
use medousa_types::{ArtifactListUiResponse, ArtifactSummary};
use rndr_core::*;
use rndr_ui::{
    Typography, UiId,
    controls::{self, ButtonProps, HostIntent},
    text,
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

const LIMIT: usize = 500;
static NEXT: AtomicU64 = AtomicU64::new(0x4152_0000);
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[derive(Clone, Debug)]
pub struct Command {
    serial: u64,
    owner: String,
    route: u64,
    kind: Kind,
}
impl Command {
    pub(crate) fn owner(&self) -> &str {
        &self.owner
    }
    pub(crate) fn route(&self) -> u64 {
        self.route
    }
}
#[derive(Clone)]
struct OwnedArtifact {
    owner: String,
    summary: ArtifactSummary,
}
impl OwnedArtifact {
    fn session(&self) -> String {
        crate::routing::qualify(&self.owner, &self.summary.session_id)
    }
    fn key(&self) -> (String, String) {
        (self.session(), self.summary.artifact_id.clone())
    }
    fn action(&self) -> Action {
        let (session, id) = self.key();
        Action::Select(session, id)
    }
}
#[derive(Clone, Default)]
struct Library {
    route: Option<u64>,
    loading: Option<u64>,
    searching: Option<u64>,
    search_error: Option<(String, String)>,
    // Search never replaces the ordinary recent snapshot.
    recent: Vec<ArtifactSummary>,
    recent_serial: u64,
    results: Option<SearchSnapshot>,
    error: Option<String>,
}
#[derive(Clone)]
struct SearchSnapshot {
    query: String,
    serial: u64,
    rows: Vec<ArtifactSummary>,
}
#[derive(Clone, Debug)]
enum Kind {
    List(String),
    Export(ArtifactSummary),
}
pub struct Update {
    command: Command,
    result: Result<Response, String>,
}
enum Response {
    Listed(Vec<ArtifactSummary>),
    Exported(bool),
}
#[derive(Clone)]
enum Action {
    Refresh,
    Scope,
    Warning,
    Search,
    Select(String, String),
    Preview,
    Source,
    Export,
}
#[derive(Clone)]
struct ActionTarget(Action);
impl Component for ActionTarget {}
fn same_action(a: &Action, b: &Action) -> bool {
    match (a, b) {
        (Action::Select(sa, ia), Action::Select(sb, ib)) => sa == sb && ia == ib,
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}
#[derive(Clone)]
struct State {
    list: Entity,
    detail: Entity,
    viewport: Option<Entity>,
    header: Entity,
    scope: Option<String>,
    sources: Vec<BrowseSource>,
    titles: HashMap<String, String>,
    search: Entity,
    narrow: bool,
    libraries: HashMap<String, Library>,
    selected: Option<OwnedArtifact>,
    query: String,
    started: bool,
    exporting: Option<Command>,
    preview_route: Option<u64>,
    notice: String,
    dirty: bool,
    actions: HashMap<u64, Action>,
    commands: Vec<Command>,
}
fn panel(w: &mut World, p: Entity, l: Layout) -> Entity {
    let e = w.spawn((l,));
    set_parent(w, e, p);
    e
}
fn column(w: &mut World, p: Entity, fill: bool) -> Entity {
    panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: if fill { Size::Fill } else { Size::Hug },
            min_width: 0.,
            min_height: 0.,
            gap: 12.,
            ..Layout::column()
        },
    )
}
fn caption(w: &mut World, p: Entity, value: &str, style: Typography) -> Entity {
    let e = text(w, p, value, style).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    e
}
fn paragraph(w: &mut World, p: Entity, value: &str, style: Typography) -> Entity {
    let e = caption(w, p, value, style);
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    e
}
fn button(
    w: &mut World,
    s: &mut State,
    p: Entity,
    label: &str,
    action: Action,
    enabled: bool,
) -> Entity {
    let id = next();
    let mut props = ButtonProps::new(label, HostIntent::Command(id));
    props.enabled = enabled;
    props.variant = controls::ButtonVariant::Quiet;
    let h = controls::Button::mount(w, p, UiId(id), props).unwrap();
    w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(36.);
    w.insert(
        h.root,
        visual::FitLabel {
            label: h.label,
            extra: 8.,
            min: 64.,
            max: 220.,
        },
    );
    w.insert(h.root, ActionTarget(action.clone()));
    s.actions.insert(id, action);
    h.root
}
fn icon_button(
    w: &mut World,
    s: &mut State,
    parent: Entity,
    icon: Icon,
    label: &str,
    action: Action,
    enabled: bool,
) -> Entity {
    let id = next();
    let h = visual::icon_action(w, parent, id, icon, label, enabled);
    w.insert(h.root, ActionTarget(action.clone()));
    s.actions.insert(id, action);
    h.root
}
pub fn mount(w: &mut World, root: Entity) {
    let sidebar = panel(
        w,
        root,
        Layout {
            width: Size::Px(288.),
            height: Size::Fill,
            gap: 6.,
            ..Layout::column()
        },
    );
    visual::navigation_frame(w, sidebar);
    let header = panel(
        w,
        sidebar,
        Layout {
            width: Size::Fill,
            height: Size::Px(36.),
            gap: 2.,
            ..Layout::row()
        },
    );
    let search = sidebar::search_field(
        w,
        sidebar,
        "Search artifacts…",
        "Search artifacts; Enter to include older saved artifacts",
    );
    w.insert(search, Hidden);
    let list = column(w, sidebar, true);
    w.insert(list, Scroll::default());
    let main = column(w, root, true);
    crate::ui::chrome::frame_body(w, main);
    // The shared window chrome already identifies this destination. Keep one
    // compact document toolbar instead of stacking another surface heading.
    w.get_mut::<Layout>(main).unwrap().gap = 0.;
    let detail = column(w, main, true);
    w.insert(
        detail,
        Padding {
            left: 12.,
            right: 12.,
            top: 4.,
            bottom: 0.,
        },
    );
    w.get_mut::<Layout>(detail).unwrap().gap = 8.;

    let s = State {
        list,
        detail,
        viewport: None,
        header,
        scope: None,
        sources: vec![],
        titles: HashMap::new(),
        search,
        narrow: false,
        libraries: HashMap::new(),
        selected: None,
        query: String::new(),
        started: false,
        exporting: None,
        preview_route: None,
        notice: String::new(),
        dirty: true,
        actions: HashMap::new(),
        commands: vec![],
    };
    w.insert_resource(s);
}
pub fn composing(w: &World) -> bool {
    w.resource::<State>().is_some_and(|s| {
        w.has::<ImePreview>(s.search)
            || (w
                .resource::<Focus>()
                .is_some_and(|f| f.entity == Some(s.search))
                && w.resource::<Input>()
                    .is_some_and(|i| !i.ime_preedit.is_empty() || !i.ime_commit.is_empty()))
    })
}
fn queue(s: &mut State, owner: String, query: String) {
    let lib = s.libraries.entry(owner.clone()).or_default();
    let Some(route) = lib.route else { return };
    let serial = next();
    if query.is_empty() {
        lib.loading = Some(serial);
    } else {
        lib.searching = Some(serial);
    }
    s.commands.push(Command {
        serial,
        owner,
        route,
        kind: Kind::List(query),
    });
    s.dirty = true;
}
fn update_sources(w: &mut World) {
    let sources = workshops::browse_sources(w);
    let search = w.resource::<State>().unwrap().search;
    let query = w
        .get::<Label>(search)
        .map(|field| field.text.clone())
        .unwrap_or_default();
    let s = w.resource_mut::<State>().unwrap();
    if s.query != query {
        s.query = query;
        s.dirty = true;
    }
    if s.sources == sources {
        return;
    }
    // Scope follows saved authority membership, not label or connectivity.
    // The open artifact has its own owner and must not follow browse scope.
    let scope_lost = s.scope.as_ref().is_some_and(|owner| {
        !sources
            .iter()
            .any(|source| source.owner.as_ref() == Some(owner))
    });
    if scope_lost {
        s.scope = None;
    }
    let query = s.query.trim().to_owned();
    s.libraries.retain(|owner, _| {
        sources
            .iter()
            .any(|source| source.owner.as_ref() == Some(owner))
    });
    for source in &sources {
        let Some(owner) = &source.owner else { continue };
        let lib = s.libraries.entry(owner.clone()).or_default();
        if lib.route != source.route {
            lib.route = source.route;
            // Fence replies from a retired connection.
            lib.loading = None;
            lib.searching = None;
            if s.started && source.route.is_some() {
                queue(s, owner.clone(), String::new());
                if !scope_lost
                    && !query.is_empty()
                    && sidebar::scope_contains(s.scope.as_deref(), source)
                {
                    queue(s, owner.clone(), query.clone());
                }
            }
        }
    }
    if let Some(export) = &s.exporting
        && !sources.iter().any(|source| {
            source.owner.as_ref() == Some(&export.owner)
                && (source.route == Some(export.route) || source.route.is_none())
        })
    {
        s.exporting = None;
        s.notice = "The workshop connection changed. Check whether the copy was saved.".into();
    }
    s.sources = sources;
    if scope_lost && s.started && !query.is_empty() {
        request(s, &query);
    }
    s.dirty = true;
}
fn request(s: &mut State, query: &str) {
    let owners: Vec<_> = s
        .sources
        .iter()
        .filter(|source| sidebar::scope_contains(s.scope.as_deref(), source))
        .filter_map(|source| source.owner.clone())
        .collect();
    for owner in owners {
        queue(s, owner, query.into());
    }
}
pub fn activate(w: &mut World) {
    update_sources(w);
    let s = w.resource_mut::<State>().unwrap();
    if !s.started {
        s.started = true;
        request(s, "");
    }
}
pub fn take_commands(w: &mut World) -> Vec<Command> {
    w.resource_mut::<State>()
        .map(|s| std::mem::take(&mut s.commands))
        .unwrap_or_default()
}
fn set_scope(w: &mut World, owner: Option<String>) {
    update_sources(w);
    let s = w.resource_mut::<State>().unwrap();
    // A menu opened before an inventory change can still offer a removed source.
    if owner.as_ref().is_some_and(|owner| {
        !s.sources
            .iter()
            .any(|source| source.owner.as_ref() == Some(owner))
    }) {
        return;
    }
    s.scope = owner;
    let q = s.query.trim().to_owned();
    if !q.is_empty() {
        request(s, &q);
    }
    s.dirty = true;
}
fn missing(s: &State) -> Vec<String> {
    s.sources
        .iter()
        .filter(|source| sidebar::scope_contains(s.scope.as_deref(), source))
        .filter_map(|source| {
            if source.route.is_none() {
                return Some(format!(
                    "{} · {}",
                    source.label,
                    if source.connecting {
                        "Connecting…"
                    } else {
                        "Offline"
                    }
                ));
            }
            let lib = s.libraries.get(source.owner.as_ref()?)?;
            let search = lib
                .search_error
                .as_ref()
                .filter(|(q, _)| q == s.query.trim());
            let (error, pending) = if let Some(error) = &lib.error {
                (error, lib.loading.is_some())
            } else {
                (&search?.1, lib.searching.is_some())
            };
            Some(format!(
                "{} · {}",
                source.label,
                if pending { "Retrying…" } else { error }
            ))
        })
        .collect()
}
fn retry(w: &mut World) {
    refresh(w, true);
}
fn refresh_all(w: &mut World) {
    refresh(w, false);
}
fn refresh(w: &mut World, failed_only: bool) {
    update_sources(w);
    let s = w.resource_mut::<State>().unwrap();
    let scope = s.scope.clone();
    if failed_only {
        // Each failed source retries the actual failed request, not the current filter text.
        let failed: Vec<_> = s
            .sources
            .iter()
            .filter(|source| sidebar::scope_contains(scope.as_deref(), source))
            .filter_map(|source| source.owner.as_ref())
            .flat_map(|owner| {
                let lib = &s.libraries[owner];
                let recent = (lib.loading.is_none() && lib.error.is_some())
                    .then(|| (owner.clone(), String::new()));
                let search = lib
                    .search_error
                    .as_ref()
                    .filter(|(q, _)| q == s.query.trim() && lib.searching.is_none())
                    .map(|(q, _)| (owner.clone(), q.clone()));
                recent.into_iter().chain(search)
            })
            .collect();
        for (owner, query) in failed {
            queue(s, owner, query);
        }
    } else {
        request(s, "");
        let query = s.query.trim().to_owned();
        if !query.is_empty() {
            request(s, &query);
        }
    }
    workshops::retry_browse_connections(w, scope.as_deref());
}
fn at(w: &World, action: &Action) -> Option<Entity> {
    w.query::<ActionTarget>()
        .iter()
        .find(|(_, a)| same_action(&a.0, action))
        .map(|(e, _)| *e)
}
fn toggle_search(w: &mut World) {
    let search = w.resource::<State>().unwrap().search;
    if w.has::<Hidden>(search) {
        w.remove::<Hidden>(search);
        request_focus(w, search);
    } else if !composing(w) {
        replace_field_text(w, search, "");
        w.insert(search, Hidden);
        if let Some(button) = at(w, &Action::Search) {
            request_focus(w, button);
        }
    }
    w.resource_mut::<State>().unwrap().dirty = true;
}
pub fn action(w: &mut World, intent: &HostIntent) -> bool {
    let HostIntent::Command(id) = intent else {
        return false;
    };
    let Some(a) = w
        .resource::<State>()
        .and_then(|s| s.actions.get(id))
        .cloned()
    else {
        return false;
    };
    let s = w.resource::<State>().unwrap();
    let row = s.selected.clone();
    match a {
        Action::Scope => {
            if let Some(anchor) = at(w, &a) {
                let menu = sidebar::scope_menu(&s.sources, s.scope.as_deref(), set_scope)
                    .separator()
                    .item("Refresh artifacts", refresh_all);
                crate::menus::open_below(w, anchor, menu);
            }
        }
        Action::Warning => {
            if let Some(anchor) = at(w, &a) {
                let menu = sidebar::warning_menu(&missing(s), retry);
                crate::menus::open_below(w, anchor, menu);
            }
        }
        Action::Refresh => refresh_all(w),
        Action::Search => toggle_search(w),
        Action::Select(sid, id) => {
            if let Some(row) = visible_rows(s)
                .into_iter()
                .find(|r| r.key() == (sid.clone(), id.clone()))
            {
                select(w, row);
            }
        }
        Action::Preview => {
            crate::artifact_preview::close_inline(w);
            w.resource_mut::<State>().unwrap().dirty = true;
        }
        Action::Source => {
            if let Some(row) = row {
                open_source(w, &row);
            }
        }
        Action::Export => {
            if let Some(row) = row {
                save_copy(w, row);
            }
        }
    }
    true
}
fn select(w: &mut World, row: OwnedArtifact) {
    let s = w.resource_mut::<State>().unwrap();
    s.selected = Some(row);
    s.notice.clear();
    s.dirty = true;
}
fn open_source(w: &mut World, row: &OwnedArtifact) {
    crate::ui::open_conversation(w, row.session());
}
fn route(s: &State, row: &OwnedArtifact) -> Option<u64> {
    s.libraries.get(&row.owner)?.route
}
fn save_copy(w: &mut World, row: OwnedArtifact) {
    let s = w.resource_mut::<State>().unwrap();
    if s.exporting.is_none()
        && let Some(route) = route(s, &row)
    {
        let command = Command {
            serial: next(),
            owner: row.owner,
            route,
            kind: Kind::Export(row.summary),
        };
        s.notice = "Preparing HTML for Save As…".into();
        s.exporting = Some(command.clone());
        s.commands.push(command);
        s.dirty = true;
    }
}
fn attach_menu(w: &mut World, e: Entity, row: &OwnedArtifact) {
    let row = row.clone();
    crate::menus::attach(w, e, move |w| {
        let s = w.resource::<State>().unwrap();
        let enabled = route(s, &row).is_some() && s.exporting.is_none();
        let (open, source, copy) = (row.clone(), row.clone(), row.clone());
        Menu::default()
            .item("Open", move |w| select(w, open))
            .item("Open source chat", move |w| open_source(w, &source))
            .separator()
            .item("Save a copy…", move |w| save_copy(w, copy))
            .enabled(enabled)
    });
}
fn context(s: &State, row: &OwnedArtifact) -> String {
    let title = s
        .titles
        .get(&row.session())
        .filter(|t| !t.trim().is_empty());
    let workshop = s
        .sources
        .iter()
        .find(|source| source.owner.as_ref() == Some(&row.owner))
        .map(|source| source.label.as_str())
        .unwrap_or(&row.owner);
    match title {
        Some(title) if !workshop.is_empty() => format!("{title} · {workshop}"),
        Some(title) => title.clone(),
        None => workshop.into(),
    }
}
fn visible_rows(s: &State) -> Vec<OwnedArtifact> {
    let query = s.query.trim().to_lowercase();
    let mut visible = vec![];
    for source in s
        .sources
        .iter()
        .filter(|source| sidebar::scope_contains(s.scope.as_deref(), source))
    {
        let Some(owner) = &source.owner else { continue };
        let Some(lib) = s.libraries.get(owner) else {
            continue;
        };
        let results = lib
            .results
            .as_ref()
            .filter(|result| result.query.to_lowercase() == query);
        let mut snapshots = [
            &lib.recent[..],
            results.map_or(&[], |result| &result.rows[..]),
        ];
        // Prefer the newer requested snapshot for duplicate metadata, regardless
        // of reply order. A cached snapshot can still supply non-overlapping rows.
        if results.is_some_and(|result| result.serial > lib.recent_serial) {
            snapshots.swap(0, 1);
        }
        let mut seen = std::collections::HashSet::new();
        for row in snapshots.into_iter().flatten() {
            if !seen.insert((&row.session_id, &row.artifact_id)) {
                continue;
            }
            let r = OwnedArtifact {
                owner: owner.clone(),
                summary: row.clone(),
            };
            if query.is_empty()
                || title(row).to_lowercase().contains(&query)
                || row.artifact_id.to_lowercase().contains(&query)
                || context(s, &r).to_lowercase().contains(&query)
            {
                visible.push(r);
            }
        }
    }
    visible.sort_by(|a, b| {
        b.summary
            .stored_at_utc
            .cmp(&a.summary.stored_at_utc)
            .then_with(|| a.owner.cmp(&b.owner))
            .then_with(|| a.summary.session_id.cmp(&b.summary.session_id))
            .then_with(|| a.summary.artifact_id.cmp(&b.summary.artifact_id))
    });
    visible
}
fn size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.)
    }
}
pub fn sync(w: &mut World) {
    if !w.has_resource::<State>() {
        return;
    }
    update_sources(w);
    let active = crate::surfaces::active(w) == SurfaceId::Artifacts;
    let titles = if active {
        Some(workshops::browse_chat_titles(w))
    } else {
        None
    };
    let s = w.resource::<State>().unwrap();
    let search = s.search;
    let submitted =
        active && !composing(w) && events::<Submitted>(w).iter().any(|s| s.entity == search);
    let narrow = w.get::<Rect>(s.detail).is_some_and(|r| r.w < 540.);
    let s = w.resource_mut::<State>().unwrap();
    if s.narrow != narrow || titles.as_ref().is_some_and(|t| t != &s.titles) {
        s.narrow = narrow;
        if let Some(titles) = titles {
            s.titles = titles;
        }
        s.dirty = true;
    }
    if submitted {
        let q = s.query.trim().to_owned();
        request(s, &q);
    }
    let s = w.resource::<State>().unwrap();
    let preview_route = s
        .selected
        .as_ref()
        .and_then(|row| route(s, row))
        .filter(|_| active);
    if preview_route != s.preview_route {
        crate::artifact_preview::close_inline(w);
        w.resource_mut::<State>().unwrap().preview_route = preview_route;
    }
    if !active {
        crate::artifact_preview::close_inline(w);
    }
    // A toolbar retry clears the guest and marks the document dirty. Let the
    // normal rebuild remount it; do not issue requests against a stale card.

    let s = w.resource::<State>().unwrap();
    if !s.dirty || !w.entities_with::<Modal>().is_empty() || crate::menus::is_open(w) {
        if let (Some(viewport), Some(row), Some(_)) =
            (s.viewport, s.selected.clone(), preview_route)
            && !s.dirty
        {
            crate::artifact_preview::inline(
                w,
                viewport,
                &row.session(),
                &row.summary.artifact_id,
                title(&row.summary),
            );
        }
        return;
    }
    let mut s = w.resource::<State>().unwrap().clone();
    s.dirty = false;
    let focus_action = w
        .resource::<Focus>()
        .and_then(|f| f.entity)
        .and_then(|focused| {
            w.query::<ActionTarget>()
                .iter()
                .find(|(e, _)| crate::surfaces::descendant(w, focused, *e))
                .map(|(_, a)| a.0.clone())
        });
    // Park the live guest outside the rebuilt subtree to preserve its DOM/scroll.
    let parking = crate::surfaces::root(w, SurfaceId::Artifacts).unwrap();
    crate::artifact_preview::park_inline(w, parking);
    s.viewport = None;
    // Search remains retained, so filtering cannot steal input focus.
    let toolbar_host = crate::ui::chrome::artifact_toolbar_host(w);
    if let Some(host) = toolbar_host {
        for child in children_of(w, host) {
            despawn(w, child);
        }
    }
    for root in [s.header, s.list, s.detail] {
        for c in children_of(w, root) {
            despawn(w, c);
        }
    }
    s.actions.clear();
    let list = s.list;
    let header = s.header;
    let scope = s.scope.as_ref().and_then(|owner| {
        s.sources
            .iter()
            .find(|source| source.owner.as_ref() == Some(owner))
    });
    let label = scope.map_or("All workshops", |source| source.label.as_str());
    let id = next();
    let scope_button = sidebar::scope_button(w, header, id, label);
    w.insert(scope_button, ActionTarget(Action::Scope));
    s.actions.insert(id, Action::Scope);
    panel(
        w,
        header,
        Layout {
            width: Size::Fill,
            ..Layout::row()
        },
    );
    let search_label = if w.has::<Hidden>(s.search) {
        "Search artifacts"
    } else {
        "Close artifact search"
    };
    icon_button(
        w,
        &mut s,
        header,
        Icon::Search,
        search_label,
        Action::Search,
        true,
    );
    let missing = missing(&s);
    if !missing.is_empty() {
        let id = next();
        let button = sidebar::warning_button(
            w,
            header,
            id,
            "Artifact availability: show workshops and retry",
        );
        w.insert(button, ActionTarget(Action::Warning));
        s.actions.insert(id, Action::Warning);
    }
    let visible = visible_rows(&s);
    w.get_mut::<Layout>(list).unwrap().gap = 2.;
    if visible.is_empty() {
        let loading = s
            .sources
            .iter()
            .filter(|source| sidebar::scope_contains(s.scope.as_deref(), source))
            .filter_map(|source| s.libraries.get(source.owner.as_ref()?))
            .any(|lib| {
                lib.loading.is_some() || (!s.query.trim().is_empty() && lib.searching.is_some())
            });
        let message = if !missing.is_empty()
            || !s
                .sources
                .iter()
                .any(|source| sidebar::scope_contains(s.scope.as_deref(), source))
        {
            "Artifact results unavailable"
        } else if loading || !s.started {
            "Loading artifacts…"
        } else if !s.query.trim().is_empty() {
            "No matching artifacts"
        } else {
            "No saved artifacts yet"
        };
        caption(w, list, message, Typography::Secondary);
    }
    let selected_key = s.selected.as_ref().map(OwnedArtifact::key);
    for r in &visible {
        let id = next();
        let label = title(&r.summary);
        let meta = context(&s, r);
        let mut props = ButtonProps::new(label, HostIntent::Command(id));
        props.description = meta.clone();
        let h = controls::NavigationRow::mount(
            w,
            list,
            UiId(id),
            props,
            controls::NavigationMeta {
                selected: selected_key.as_ref().is_some_and(|key| *key == r.key()),
                secondary: (!meta.is_empty()).then_some(meta),
                ..Default::default()
            },
        )
        .unwrap();
        w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(44.);
        w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
        let action = r.action();
        w.insert(h.root, ActionTarget(action.clone()));
        attach_menu(w, h.root, r);
        s.actions.insert(id, action);
    }
    let detail = s.detail;
    if let Some(item) = s.selected.clone() {
        let row = &item.summary;
        let toolbar = panel(
            w,
            toolbar_host.unwrap_or(detail),
            Layout {
                width: Size::Fill,
                height: if toolbar_host.is_some() {
                    Size::Fill
                } else {
                    Size::Px(40.)
                },
                gap: 12.,
                ..Layout::row()
            },
        );
        w.insert(
            toolbar,
            Align {
                items: Items::Center,
                ..Default::default()
            },
        );
        w.insert(toolbar, WindowDrag);
        let identity = column(w, toolbar, false);
        w.get_mut::<Layout>(identity).unwrap().gap = 2.;
        let title = caption(w, identity, title(row), Typography::Emphasis);
        visual::action_hint(w, title, &row.label);
        let workshop = s.sources.iter().find_map(|source| {
            (source.owner.as_ref() == Some(&item.owner)).then(|| source.label.as_str())
        });
        let retained_label;
        let workshop = match workshop {
            Some(label) => label,
            None => {
                retained_label = workshops::source_label(w, &item.owner);
                &retained_label
            }
        };
        caption(
            w,
            identity,
            &format!(
                "{}  ·  {}  ·  {}",
                if workshop.is_empty() {
                    "HTML"
                } else {
                    workshop
                },
                size(row.byte_size),
                row.stored_at_utc.format("%b %-d, %Y")
            ),
            Typography::Caption,
        );
        let actions = panel(
            w,
            toolbar,
            Layout {
                width: Size::Hug,
                height: Size::Px(36.),
                gap: 4.,
                ..Layout::row()
            },
        );
        let connected = route(&s, &item).is_some();
        icon_button(
            w,
            &mut s,
            actions,
            Icon::RefreshCw,
            "Reload preview",
            Action::Preview,
            connected,
        );
        if s.narrow {
            icon_button(
                w,
                &mut s,
                actions,
                Icon::MessageCircle,
                "Open source chat",
                Action::Source,
                true,
            );
        } else {
            button(w, &mut s, actions, "Open source chat", Action::Source, true);
        }
        let enabled = s.exporting.is_none() && connected;
        if s.narrow {
            icon_button(
                w,
                &mut s,
                actions,
                Icon::Download,
                "Save a copy to this device…",
                Action::Export,
                enabled,
            );
        } else {
            let export = button(w, &mut s, actions, "Save a copy…", Action::Export, enabled);
            visual::action_hint(
                w,
                export,
                "Save a copy to this device; the workshop original stays unchanged",
            );
        }
        let card = column(w, detail, true);
        s.viewport = Some(card);
        if connected && active {
            crate::artifact_preview::inline(w, card, &item.session(), &row.artifact_id, &row.label);
        } else {
            crate::artifact_preview::close_inline(w);
            if !connected {
                paragraph(
                    w,
                    card,
                    "Connect this workshop to load the artifact preview.",
                    Typography::Secondary,
                );
            }
        }
    } else {
        crate::artifact_preview::close_inline(w);
        let l = visual::landing(
            w,
            detail,
            Icon::Layers,
            "Artifacts",
            "Browse saved HTML from your workshops and preview it here.",
        );
        let id = next();
        visual::landing_tile(w, l.actions, id, Icon::RefreshCw, "Refresh", true);
        s.actions.insert(id, Action::Refresh);
        if s.query.trim().is_empty() && !visible.is_empty() {
            visual::landing_section(w, l.list, "Recent");
            for r in visible.iter().take(6) {
                let id = next();
                let when = visual::relative_day(r.summary.stored_at_utc);
                let h = visual::landing_row(w, l.list, id, title(&r.summary), Some(when));
                attach_menu(w, h.root, r);
                s.actions.insert(id, r.action());
            }
        }
    }
    if !s.notice.is_empty() {
        paragraph(w, detail, &s.notice, Typography::Secondary);
    }
    if let Some(action) = focus_action {
        let target = w
            .query::<ActionTarget>()
            .iter()
            .find(|(_, a)| same_action(&a.0, &action))
            .map(|(e, _)| *e);
        if let Some(target) = target {
            let _ = request_focus(w, target);
        } else {
            let fallback = if w.has::<Hidden>(s.search) {
                scope_button
            } else {
                s.search
            };
            let _ = request_focus(w, fallback);
        }
    }
    w.insert_resource(s);
}
fn title(row: &ArtifactSummary) -> &str {
    if row.label.trim().is_empty() {
        "Untitled artifact"
    } else {
        &row.label
    }
}
pub(crate) fn undelivered(w: &mut World, command: Command) {
    apply(
        w,
        Update {
            command,
            result: Err("Workshop connection unavailable".into()),
        },
    );
}
pub fn apply(w: &mut World, u: Update) {
    if !w.has_resource::<State>() {
        return;
    }
    update_sources(w);
    let s = w.resource_mut::<State>().unwrap();
    let Command {
        serial,
        owner,
        route,
        kind,
    } = u.command;
    match kind {
        Kind::List(query) => {
            let Some(lib) = s.libraries.get_mut(&owner) else {
                return;
            };
            let pending = if query.is_empty() {
                &mut lib.loading
            } else {
                &mut lib.searching
            };
            if lib.route != Some(route) || *pending != Some(serial) {
                return;
            }
            *pending = None;
            match u.result {
                Ok(Response::Listed(rows)) if query.is_empty() => {
                    if let Some(item) = &mut s.selected
                        && item.owner == owner
                        && let Some(row) = rows.iter().find(|r| {
                            r.session_id == item.summary.session_id
                                && r.artifact_id == item.summary.artifact_id
                        })
                    {
                        item.summary = row.clone();
                    }
                    lib.recent = rows;
                    lib.recent_serial = serial;
                    lib.error = None;
                }
                Ok(Response::Listed(rows)) => {
                    lib.results = Some(SearchSnapshot {
                        query,
                        serial,
                        rows,
                    });
                    lib.search_error = None;
                }
                Err(e) if query.is_empty() => lib.error = Some(e),
                Err(e) => lib.search_error = Some((query, e)),
                _ => return,
            }
        }
        Kind::Export(_) if s.exporting.as_ref().is_some_and(|c| c.serial == serial) => {
            s.exporting = None;
            s.notice = match u.result {
                Ok(Response::Exported(true)) => "HTML saved to this device.".into(),
                Ok(Response::Exported(false)) => "Export cancelled. No file was saved.".into(),
                Err(e) => format!("Couldn’t export HTML: {e}"),
                _ => return,
            };
        }
        _ => return,
    }
    s.dirty = true;
}
fn filename(label: &str) -> String {
    let stem: String = label
        .chars()
        .take(48)
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim();
    format!("{}.html", if stem.is_empty() { "artifact" } else { stem })
}
pub async fn execute(client: &MedousaClient, command: Command) -> Update {
    let result = match &command.kind {
        Kind::List(query) => {
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                client.transport().post_json_bounded(
                    client.base_url(),
                    "/v1/runtime/artifact/list-ui",
                    serde_json::json!({"limit": LIMIT, "query": query}),
                    2 * 1024 * 1024,
                ),
            )
            .await;
            match result {
                Ok(Ok(v)) => serde_json::from_value::<ArtifactListUiResponse>(v)
                    .map(|r| Response::Listed(r.artifacts))
                    .map_err(|_| "Invalid artifact library response".into()),
                Ok(Err(_)) => {
                    Err("Could not reach the workshop. Check its connection and try again.".into())
                }
                Err(_) => Err("The workshop request timed out. Try again.".into()),
            }
        }
        Kind::Export(row) => export(client, row).await,
    };
    Update { command, result }
}
async fn export(client: &MedousaClient, row: &ArtifactSummary) -> Result<Response, String> {
    let html =
        crate::artifact_preview::fetch_html(client, &row.session_id, &row.artifact_id).await?;
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Export HTML to this device")
        .set_file_name(filename(&row.label))
        .add_filter("HTML", &["html"])
        .save_file()
        .await
    else {
        return Ok(Response::Exported(false));
    };
    write_device_html(file.path().to_path_buf(), html).await?;
    Ok(Response::Exported(true))
}
async fn write_device_html(path: std::path::PathBuf, html: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || std::fs::write(path, html))
        .await
        .map_err(|_| "The device save task failed".to_owned())?
        .map_err(|_| {
            "The selected file could not be written. Choose a writable location.".to_owned()
        })?;
    Ok(())
}

#[cfg(test)]
#[path = "artifacts_tests.rs"]
mod tests;
