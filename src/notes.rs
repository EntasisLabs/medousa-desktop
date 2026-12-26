//! Retained daemon-backed notes. SourceDocuments owns editor history;
//! VaultBufferCore owns unsaved buffers and opaque daemon save baselines.
use crate::native_style as visual;
use medousa_app_core::{NoteBufferFact, VaultBufferCommand, VaultBufferCore};
use medousa_sdk::MedousaClient;
use medousa_types::{
    VaultNoteContentResponse, VaultNoteSummary, VaultNotesListResponse, VaultNotesQuery,
    VaultPutQuery, VaultSearchHit, VaultSearchQuery, VaultSearchResponse, VaultWriteResponse,
};
use rndr_core::{
    editing::{DocumentId, EditOrigin, Revision, SourceBatch, SourceChange, SourceDocuments},
    *,
};
use rndr_markdown_ui::{
    MarkdownCommand, MarkdownDocuments, MarkdownId, MarkdownSurface, MarkdownSurfaceHandle,
    MarkdownSurfaceProps,
};
use rndr_ui::{
    Typography, UiId, UiStyle,
    controls::HostIntent,
    editing::{EditorSurface, EditorSurfaceHandle, EditorSurfaceProps},
    tabs::{TabId, TabSpec, TabStrip, TabStripEvent, TabStripEventKind, TabStripProps},
    text,
    tree::{NodeId, TreeEvent, TreeEventKind, TreeHandle, TreeNode, TreeProps, VirtualTree},
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};
#[path = "notes_management.rs"]
mod management;
#[path = "notes_sources.rs"]
mod sources;
use sources::{Sources, Target, Vault};

static NEXT: AtomicU64 = AtomicU64::new(0x4e4f_0000);
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug)]
pub struct NoteCommand {
    serial: u64,
    operation: Operation,
    target: Option<Target>,
}
#[derive(Clone, Debug)]
enum Operation {
    Manage(management::Command),
    Catalog(String),
    LinkRoots,
    List {
        cursor: Option<String>,
        generation: Option<u64>,
    },
    Find(String),
    Load(String),
    Save {
        path: String,
        content: String,
        token: String,
    },
}
#[derive(Debug)]
pub struct NoteUpdate {
    command: NoteCommand,
    result: Result<Response, String>,
}
#[derive(Debug)]
enum Response {
    Managed(serde_json::Value),
    Catalog(sources::Catalog),
    LinkRoots(medousa_types::VaultRootsResponse),
    List(VaultNotesListResponse),
    Found(VaultSearchResponse),
    Loaded(VaultNoteContentResponse),
    Saved(VaultWriteResponse),
}
#[derive(Clone)]
enum Action {
    Manage(management::Action),
    Refresh,
    ScopeMenu(Entity),
    Availability(Entity),
    Folder(Option<Vault>),
    More,
    Open(String),
    Save,
    Check,
    Acknowledge,
    ToggleSource,
    Write,
    Read,
    Format(MarkdownCommand),
    Find,
    Browse(Browse),
    Picker(Picker, Entity),
    /// The editor's "…" menu, anchored to its button.
    Overflow(Entity),
    Group(Option<&'static str>),
    SearchList,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Browse {
    All,
    Folders,
    #[default]
    Recent,
    Tags,
    Kind,
}
#[path = "notes_menus.rs"]
mod context;
#[path = "notes_filters.rs"]
mod filters;
#[path = "notes_sidebar.rs"]
mod sidebar;
use sidebar::{Picker, open_picker, sidebar_header};
struct View {
    root: Entity,
    document: DocumentId,
    captured_revision: Option<Revision>,
    handle: EditorSurfaceHandle,
    preview: Entity,
    rich_document: MarkdownId,
    rich: MarkdownSurfaceHandle,
    rich_revision: u64,
    tab: u64,
    find: Option<rndr_ui::source_tools::FindBar>,
    find_open: bool,
}
#[derive(Default)]
struct Notes {
    sources: Sources,
    management: management::Management,
    toolbar: Option<Entity>,
    formatting: Option<Entity>,
    find_tools: Option<Entity>,
    browse: Browse,
    group: Option<&'static str>,
    roots: Vec<medousa_types::VaultRootView>,
    menu: Option<(rndr_ui::menu::MenuHandle, HashMap<u64, Action>)>,
    searching: bool,
    search_row: Option<Entity>,
    header: Option<Entity>,
    /// Vault, group and view, under the workshop picker.
    crumbs: Option<Entity>,
    recent: Vec<String>,
    status: Option<Entity>,
    live: bool,
    tabs: Option<Entity>,
    tabstrip: Option<Entity>,
    notice: Option<Entity>,
    source: bool,
    editors: Option<Entity>,
    landing: Option<Entity>,
    search: Option<Entity>,
    rows: Option<Entity>,
    library: Option<Entity>,
    tree: Option<TreeHandle>,
    tree_ids: HashMap<String, NodeId>,
    tree_paths: HashMap<NodeId, String>,
    expanded: std::collections::HashSet<String>,
    core: VaultBufferCore,
    views: HashMap<String, View>,
    workspace_visible: std::collections::HashSet<String>,
    /// Notes Workspace opened for itself, by key. They stay out of Notes' tabs
    /// until opened here; Notes' "Open in Workspace" chip lists them.
    in_workspace: std::collections::HashSet<String>,
    tab_order: Vec<String>,
    selected: Option<String>,
    actions: HashMap<u64, Action>,
    queue: Vec<NoteCommand>,
    started: bool,
    initializing: bool,
    pending_navigation: Option<String>,
    pending_link: Option<PendingLink>,
    pending_create: Option<String>,
    /// The command center's search in flight, and the last one answered.
    finding: Option<(u64, String)>,
    found: Option<(String, Vec<VaultSearchHit>)>,
    pending_heading: Option<(String, String)>,
    list: Vec<VaultNoteSummary>,
    cursor: Option<String>,
    generation: Option<u64>,
    truncated: bool,
    list_pending: Option<u64>,
    loads: HashMap<String, u64>,
    saves: HashMap<String, u64>,
    remote: HashMap<String, VaultNoteContentResponse>,
    errors: HashMap<String, String>,
    uncertain: std::collections::HashSet<String>,
    list_error: String,
    filter: String,
    redraw: bool,
}
impl Notes {
    fn enqueue(&mut self, operation: Operation) -> u64 {
        self.enqueue_target(operation, None)
    }
    fn enqueue_target(&mut self, operation: Operation, target: Option<Target>) -> u64 {
        let serial = next();
        debug_assert!(!self.sources.enabled || target.is_some());
        self.queue.push(NoteCommand {
            serial,
            operation,
            target,
        });
        serial
    }
    fn note_target(&self, key: &str) -> Option<Target> {
        let (vault, _) = sources::reference(key)?;
        Some(self.sources.target(&vault.owner, Some(vault.root)))
    }
    fn readable(&self, key: &str) -> bool {
        !self.sources.enabled
            || sources::reference(key).is_some_and(|(v, _)| self.sources.supports_active_api(&v))
    }
    fn context(&self, key: &str) -> String {
        sources::reference(key).map_or_else(String::new, |(v, _)| self.sources.label(&v))
    }
    fn list_page(&mut self, more: bool) {
        if self.sources.enabled {
            sources::refresh(self, false);
            return;
        }
        if self.list_pending.is_some() {
            return;
        }
        if !more {
            self.cursor = None;
            self.generation = None;
        }
        self.list_pending = Some(self.enqueue(Operation::List {
            cursor: if more { self.cursor.clone() } else { None },
            generation: self.generation,
        }));
        self.list_error.clear();
        self.redraw = true;
    }
    fn load(&mut self, path: String) {
        if self.loads.contains_key(&path) || self.saves.contains_key(&path) {
            return;
        }
        let target = self.note_target(&path);
        if self.sources.enabled && target.is_none() {
            return;
        }
        let id = self.enqueue_target(Operation::Load(path.clone()), target);
        self.loads.insert(path.clone(), id);
        self.errors.remove(&path);
        self.redraw = true;
    }
    fn save(&mut self) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        if !self.readable(&path)
            || self.management.pending.is_some()
            || self.saves.contains_key(&path)
            || self.loads.contains_key(&path)
            || self.uncertain.contains(&path)
            || self.remote.contains_key(&path)
        {
            return;
        }
        let Some(b) = self.core.get(&path) else {
            return;
        };
        if !b.dirty || b.conflict {
            return;
        }
        let Some(token) = b.content_hash.clone().filter(|t| !t.is_empty()) else {
            self.errors.insert(
                path,
                "Couldn't read the workshop's copy. Check the latest version before saving.".into(),
            );
            self.redraw = true;
            return;
        };
        let op = Operation::Save {
            path: path.clone(),
            content: b.content.clone(),
            token,
        };
        let target = self.note_target(&path);
        if self.sources.enabled && target.is_none() {
            return;
        }
        let id = self.enqueue_target(op, target);
        self.saves.insert(path.clone(), id);
        self.errors.remove(&path);
        self.redraw = true;
    }
}
fn column(world: &mut World, parent: Entity, width: Size, height: Size) -> Entity {
    let e = world.spawn((Layout {
        width,
        height,
        gap: 0.,
        padding: 0.,
        ..Layout::column()
    },));
    set_parent(world, e, parent);
    e
}
fn caption(world: &mut World, parent: Entity, s: &str) {
    text(world, parent, s, Typography::Secondary).expect("notes text");
}
fn button(
    world: &mut World,
    parent: Entity,
    n: &mut Notes,
    label: &str,
    action: Action,
    enabled: bool,
) {
    let id = next();
    visual::document_action(world, parent, id, label, enabled);
    n.actions.insert(id, action);
}
/// A quiet square icon action; `label` is its name and hint.
fn icon_button(
    world: &mut World,
    parent: Entity,
    n: &mut Notes,
    icon: Icon,
    label: &str,
    action: impl FnOnce(Entity) -> Action,
    enabled: bool,
) {
    let id = next();
    let h = visual::icon_action(world, parent, id, icon, label, enabled);
    n.actions.insert(id, action(h.root));
}
pub fn mount(world: &mut World, parent: Entity) {
    // A guarded source rebind tears down the old surface before remounting.
    // Do not retain resource handles to that now-despawned tree.
    if world
        .resource::<Notes>()
        .and_then(|n| n.rows)
        .is_some_and(|e| world.get::<Layout>(e).is_some())
    {
        return;
    }
    let root = world.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        gap: 0.,
        ..Layout::row()
    },));
    set_parent(world, root, parent);
    let sidebar = column(world, root, Size::Px(288.), Size::Fill);
    visual::navigation_frame(world, sidebar);
    world.insert(sidebar, visual::LibraryBreadcrumbs);
    let header = world.spawn((Layout {
        width: Size::Fill,
        height: Size::Hug,
        ..Layout::row()
    },));
    world.insert(
        header,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    set_parent(world, header, sidebar);
    let search_row = world.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(36.),
        ..Layout::row()
    },));
    set_parent(world, search_row, sidebar);
    let search = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(36.),
            ..Layout::row()
        },
        Label::new(""),
        Focusable,
        Prompt {
            submit_on_enter: false,
            ..Prompt::new()
        },
        Placeholder::new("Search notes…"),
        Semantics {
            name: Some("Filter loaded notes".into()),
            ..Default::default()
        },
    ));
    set_parent(world, search, search_row);
    visual::plane(world, search, visual::rail());
    world.get_mut::<UiStyle>(search).unwrap().typography = Some(Typography::Label);
    world.insert(search, visual::SemanticBorder(visual::stroke()));
    world.insert(search, Radius(visual::CONTROL_RADIUS));
    world.insert(
        search,
        Border {
            color: visual::color(world, visual::stroke()),
            width: 1.,
        },
    );

    let crumbs = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            ..Layout::row()
        },
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
        Hidden,
    ));
    set_parent(world, crumbs, sidebar);
    let manager = column(world, sidebar, Size::Fill, Size::Hug);
    world.insert(manager, Hidden);
    let library = column(world, sidebar, Size::Fill, Size::Fill);
    let rows = column(world, sidebar, Size::Fill, Size::Hug);
    let content = column(world, root, Size::Fill, Size::Fill);
    crate::ui::chrome::frame_body(world, content);
    world.insert(content, ResolvedColor);
    let tabs = column(world, content, Size::Fill, Size::Px(34.));
    *world.get_mut::<Layout>(tabs).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(34.),
        gap: 2.,
        ..Layout::row()
    };
    let toolbar = column(world, content, Size::Fill, Size::Px(38.));
    *world.get_mut::<Layout>(toolbar).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Hug,
        min_height: 38.,
        padding: 4.,
        gap: 4.,
        ..Layout::row()
    };
    // One row: the path takes the slack and ellipsizes; actions stay pinned
    // to the trailing edge.
    world.insert(
        toolbar,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    let formatting = column(world, content, Size::Fill, Size::Px(34.));
    *world.get_mut::<Layout>(formatting).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Px(34.),
        gap: 4.,
        padding: 4.,
        ..Layout::row()
    };
    world.insert(formatting, Hidden);
    let find_tools = column(world, content, Size::Fill, Size::Hug);
    let notice = column(world, content, Size::Fill, Size::Hug);
    let editors = column(world, content, Size::Fill, Size::Fill);
    // Shown instead of the editors while no note is open.
    let landing = column(world, content, Size::Fill, Size::Fill);
    world.insert(landing, Hidden);
    let status = column(world, content, Size::Fill, Size::Px(28.));
    world.get_mut::<Layout>(status).unwrap().padding = 6.;
    world.insert_resource(Notes {
        sources: Sources::new(world.resource::<crate::workshops::Workshops>().is_some()),
        management: management::Management::new(manager),
        toolbar: Some(toolbar),
        formatting: Some(formatting),
        find_tools: Some(find_tools),
        status: Some(status),
        tabs: Some(tabs),
        notice: Some(notice),
        editors: Some(editors),
        landing: Some(landing),
        search: Some(search),
        rows: Some(rows),
        header: Some(header),
        crumbs: Some(crumbs),
        search_row: Some(search_row),
        library: Some(library),
        core: VaultBufferCore::new("connected-workshop"),
        redraw: true,
        ..Default::default()
    });
    tick(world);
}
// Frontmatter is storage metadata, not document prose. Keep source bytes intact.
fn document_body(source: &str) -> &str {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut lines = source.split_inclusive('\n');
    if lines.next().is_some_and(|line| line.trim_end() == "---") {
        let mut offset = source.find('\n').map_or(source.len(), |i| i + 1);
        for line in lines {
            offset += line.len();
            if matches!(line.trim_end(), "---" | "...") {
                return &source[offset..];
            }
        }
    }
    source
}
fn note_statistics(source: &str) -> String {
    let body = document_body(source);
    let words = body.split_whitespace().count();
    // Match Svelte's JS string length, including supplementary Unicode pairs.
    let characters = body.encode_utf16().count();
    let minutes = words.div_ceil(200);
    if words == 0 && characters == 0 {
        "Empty note".into()
    } else {
        format!(
            "{words} {} · ~{minutes} min read · {characters} chars",
            if words == 1 { "word" } else { "words" }
        )
    }
}
fn can_deactivate_views(world: &World, n: &Notes) -> bool {
    n.views.values().all(|v| {
        world
            .resource::<SourceDocuments>()
            .and_then(|d| d.get(v.document))
            .is_none_or(|d| !d.is_composing())
            && world
                .resource::<MarkdownDocuments>()
                .and_then(|d| d.get(v.rich_document))
                .is_none_or(|d| !d.is_composing())
    })
}
/// A source change is stronger than navigation: no draft, conflict or uncertain
/// write may be discarded or rebound to a different daemon.
pub(crate) fn can_rebind(world: &mut World) -> bool {
    let Some(mut n) = world.resource_mut::<Notes>().map(std::mem::take) else {
        return true;
    };
    capture(world, &mut n);
    capture_rich(world, &mut n);
    let safe = can_deactivate_views(world, &n)
        && n.core
            .snapshot(None)
            .buffers
            .iter()
            .all(|b| !b.dirty && !b.conflict)
        && n.saves.is_empty()
        && n.remote.is_empty()
        && n.uncertain.is_empty()
        && n.management.pending.is_none();
    *world.resource_mut::<Notes>().unwrap() = n;
    safe
}
/// Surface navigation must not interrupt native IME composition.
pub fn can_deactivate(world: &World) -> bool {
    world
        .resource::<Notes>()
        .is_none_or(|n| can_deactivate_views(world, n))
}
pub(crate) fn merged(world: &World) -> bool {
    world.resource::<Notes>().is_some_and(|n| n.sources.enabled)
}
pub fn activate(world: &mut World) {
    let Some(n) = world.resource_mut::<Notes>() else {
        return;
    };
    if !n.started {
        n.started = true;
        if !n.sources.enabled {
            n.initializing = true;
            management::initialize(n);
        } else {
            n.redraw = true;
        }
    }
}
fn capture(world: &mut World, n: &mut Notes) {
    for (path, v) in &mut n.views {
        if let Some(d) = world
            .resource::<SourceDocuments>()
            .and_then(|s| s.get(v.document))
        {
            if v.captured_revision == Some(d.revision()) {
                continue;
            }
            v.captured_revision = Some(d.revision());
            if n.core.get(path).is_some_and(|b| b.content != d.text()) {
                let before = n.core.get(path).map(|b| (b.dirty, b.conflict));
                let _ = n.core.dispatch(VaultBufferCommand::ApplyEdit {
                    path: path.clone(),
                    content: d.text().into(),
                    title: None,
                });
                n.redraw |= before != n.core.get(path).map(|b| (b.dirty, b.conflict));
            }
        }
    }
}
// Rich mode edits only the body. Opaque metadata/BOM/newlines preceding it are
// retained verbatim; the shared rich engine never owns frontmatter serialization.
fn capture_rich(world: &mut World, n: &mut Notes) {
    for (path, v) in &mut n.views {
        let Some(session) = world
            .resource::<MarkdownDocuments>()
            .and_then(|d| d.get(v.rich_document))
        else {
            continue;
        };
        if session.revision() == v.rich_revision {
            continue;
        }
        v.rich_revision = session.revision();
        let body = session.bytes().to_owned();
        let Some(buffer) = n.core.get(path) else {
            continue;
        };
        let offset = buffer.content.len() - document_body(&buffer.content).len();
        let content = format!("{}{}", &buffer.content[..offset], body);
        if content == buffer.content {
            continue;
        }
        let _ = n.core.dispatch(VaultBufferCommand::ApplyEdit {
            path: path.clone(),
            content: content.clone(),
            title: None,
        });
        // A mode handoff is one explicit host edit, not a reload that erases
        // source undo. Each shared editor retains its own history and caret.
        if let Some(d) = world
            .resource_mut::<SourceDocuments>()
            .and_then(|d| d.get_mut(v.document))
        {
            let _ = d.commit(SourceBatch {
                document: v.document,
                base: d.revision(),
                origin: EditOrigin::Host(next()),
                changes: vec![SourceChange {
                    range: 0..d.text().len(),
                    replacement: content,
                }],
            });
            v.captured_revision = Some(d.revision());
        }
        n.redraw = true;
    }
}
fn sync_rich(world: &mut World, n: &mut Notes, path: &str) {
    let (Some(buffer), Some(v)) = (n.core.get(path), n.views.get_mut(path)) else {
        return;
    };
    let body = document_body(&buffer.content);
    if let Some(d) = world
        .resource_mut::<MarkdownDocuments>()
        .and_then(|d| d.get_mut(v.rich_document))
    {
        if d.bytes() != body && !d.is_composing() {
            let _ = d.edit(
                rndr_markdown::Command::Replace {
                    start: 0,
                    end: d.bytes().len(),
                    text: body.to_owned(),
                },
                next(),
            );
        }
        v.rich_revision = d.revision();
    }
}
fn sync_document(world: &mut World, n: &Notes, path: &str) {
    if let (Some(b), Some(v)) = (n.core.get(path), n.views.get(path)) {
        if let Some(d) = world
            .resource_mut::<SourceDocuments>()
            .and_then(|s| s.get_mut(v.document))
        {
            // Never interrupt IME composition. Capture preserves its local draft.
            if d.text() != b.content && !d.is_composing() {
                let _ = d.reload(d.revision(), b.content.clone());
            }
        }
    }
}
// RNDR VirtualTree owns realization, scrolling, keyboard/typeahead and a11y.
fn library_model(n: &mut Notes) -> (Vec<TreeNode>, Vec<NodeId>) {
    let query = n.filter.to_lowercase();
    // Daemon paths are identity. Defensively deduplicate before mounting the
    // shared tree, including malformed/repeated pages or fixture input.
    let mut seen = std::collections::HashSet::new();
    let items = if n.sources.enabled {
        n.sources
            .library(n.browse == Browse::Folders, n.filter.trim())
    } else {
        n.list.clone()
    };
    let mut matches: Vec<_> = items
        .into_iter()
        .filter(|item| {
            let path = sources::path(&item.path);
            filters::in_group(n.group, &path)
                && seen.insert(item.path.clone())
                && (n.sources.enabled && n.browse != Browse::Folders
                    || format!("{} {}", item.title, path)
                        .to_lowercase()
                        .contains(&query))
        })
        .collect();
    let mut nodes = Vec::new();
    let mut expanded = Vec::new();
    n.tree_paths.clear();
    if matches!(n.browse, Browse::Tags | Browse::Kind) {
        for section in filters::sections(n.browse, &matches) {
            let key = format!("group:{}", section.key);
            let id = tree_id(n, key.clone());
            if !query.is_empty() || filters::is_open(n, &key) {
                expanded.push(id);
            }
            nodes.push(
                TreeNode::new(id.0, section.label)
                    .expandable(true)
                    .badge(section.notes.len().to_string()),
            );
            for item in section.notes {
                // A note sits under each of its tags, so its row is per tag.
                let row = tree_id(n, format!("{key}:{}", item.path));
                let mut node = note_node(n, &item, row);
                node.parent = Some(id);
                n.tree_paths.insert(row, item.path);
                nodes.push(node);
            }
        }
        return (nodes, expanded);
    }
    if n.browse == Browse::Folders {
        folder_nodes(n, &matches, &mut nodes, &mut expanded);
        matches.sort_by(|a, b| sources::path(&a.path).cmp(&sources::path(&b.path)));
    } else if n.browse == Browse::Recent && n.sources.enabled {
        matches.truncate(40);
    } else if n.browse == Browse::Recent {
        // Svelte vaultBrowseController::recentNotesList: visited first, then
        // descending modification time. Only the loaded root catalog is eligible.
        matches.sort_by(|a, b| {
            let rank = |p: &str| n.recent.iter().position(|r| r == p).unwrap_or(usize::MAX);
            rank(&a.path)
                .cmp(&rank(&b.path))
                .then_with(|| b.modified_at_utc.cmp(&a.modified_at_utc))
                .then_with(|| a.path.cmp(&b.path))
        });
        matches.truncate(40);
    } else {
        matches.sort_by(|a, b| {
            b.modified_at_utc
                .cmp(&a.modified_at_utc)
                .then_with(|| a.path.cmp(&b.path))
        });
    }
    let mounted: std::collections::HashSet<_> = nodes.iter().map(|node| node.id).collect();
    for item in matches {
        let id = tree_id(n, format!("note:{}", item.path));
        let mut node = note_node(n, &item, id);
        if n.browse == Browse::Folders {
            let parent = sources::parent_folder(&item.path);
            // Only a folder mounted this time can be a parent: the vault's own
            // row is left out when there is just one vault to show.
            node.parent = n
                .tree_ids
                .get(&format!("folder:{parent}"))
                .copied()
                .filter(|id| mounted.contains(id));
        }
        n.tree_paths.insert(id, item.path);
        nodes.push(node);
    }
    (nodes, expanded)
}
fn tree_id(n: &mut Notes, key: String) -> NodeId {
    *n.tree_ids.entry(key).or_insert_with(|| NodeId(next()))
}
/// The folders holding `notes`, under a row per vault when there are several.
fn folder_nodes(
    n: &mut Notes,
    notes: &[VaultNoteSummary],
    nodes: &mut Vec<TreeNode>,
    expanded: &mut Vec<NodeId>,
) {
    let searching = !n.filter.is_empty();
    let vaults: Vec<_> = n.sources.shown_vaults().collect();
    // Vaults keep the order their workshops are listed in; folders sort by path.
    let mut folders = std::collections::BTreeSet::new();
    for note in notes {
        let vault = sources::reference(&note.path).map(|(v, _)| v);
        let order = vaults.iter().position(|v| Some(v) == vault.as_ref());
        let path = sources::path(&note.path);
        if vaults.len() > 1 {
            folders.insert((order, String::new()));
        }
        for (end, _) in path.match_indices('/') {
            folders.insert((order, path[..end].to_owned()));
        }
    }
    for (order, path) in folders {
        let vault = order.map(|i| &vaults[i]);
        let key = sources::folder_key(vault, &path);
        let id = tree_id(n, format!("folder:{key}"));
        let label = match vault {
            Some(vault) if path.is_empty() => n.sources.label(vault),
            _ => path.rsplit('/').next().unwrap_or(&path).to_owned(),
        };
        let mut node = TreeNode::new(id.0, label).expandable(true);
        let parent = match path.rsplit_once('/') {
            Some((parent, _)) => Some(parent),
            None => (vaults.len() > 1 && !path.is_empty()).then_some(""),
        };
        if let Some(parent) = parent {
            let parent = sources::folder_key(vault, parent);
            node.parent = n.tree_ids.get(&format!("folder:{parent}")).copied();
        }
        if searching || filters::is_open(n, &key) {
            expanded.push(id);
        }
        nodes.push(node);
    }
}
fn note_node(n: &Notes, item: &VaultNoteSummary, id: NodeId) -> TreeNode {
    let path = sources::path(&item.path);
    let mut node = TreeNode::new(
        id.0,
        if item.title.is_empty() {
            path.rsplit('/').next().unwrap_or(&path).to_owned()
        } else {
            item.title.clone()
        },
    );
    if n.core.get(&item.path).is_some_and(|b| b.dirty) {
        node.badge = "●".into();
    }
    if n.browse == Browse::Folders {
        node.secondary = path.into_owned();
        return node;
    }
    let age = chrono::Utc::now() - item.modified_at_utc;
    node.secondary = match age.num_minutes() {
        0 => "now".into(),
        m @ 1..=59 => format!("{m}m ago"),
        60..=1439 => format!("{}h ago", age.num_hours()),
        1440..=10079 => format!("{}d ago", age.num_days()),
        _ => item.modified_at_utc.format("%b %-d").to_string(),
    };
    // Where it lives, until one vault is picked; then what it is.
    let context = match n.sources.folder {
        Some(_) => String::new(),
        None => n.context(&item.path),
    };
    let detail = if !context.is_empty() {
        context
    } else if n.browse == Browse::Kind {
        return node;
    } else {
        filters::kind(&path, &item.kind).into()
    };
    node.secondary.push_str(" · ");
    node.secondary.push_str(&detail);
    node
}
/// No note open: write something new, or pick up where you left off.
fn landing(world: &mut World, n: &mut Notes) {
    let (Some(landing), Some(editors)) = (n.landing, n.editors) else {
        return;
    };
    for child in children_of(world, landing) {
        despawn(world, child);
    }
    let empty = n.views.is_empty();
    for (e, shown) in [(landing, empty), (editors, !empty)] {
        if shown {
            world.remove::<Hidden>(e);
        } else {
            world.insert(e, Hidden);
        }
    }
    if !empty {
        return;
    }
    let l = visual::landing(
        world,
        landing,
        Icon::Book,
        "Notes",
        "Your vault in Markdown. Write, link and search notes Medousa can read too.",
    );
    for (icon, label, action) in [
        (
            Icon::Plus,
            "New note",
            Action::Manage(management::Action::New(String::new())),
        ),
        (Icon::Search, "Search", Action::SearchList),
        (Icon::Folder, "Folders", Action::Browse(Browse::Folders)),
        (Icon::RefreshCw, "Refresh", Action::Refresh),
    ] {
        let id = next();
        let enabled = match &action {
            Action::Refresh => n.list_pending.is_none(),
            Action::Manage(_) if n.sources.enabled => !n.sources.writable().is_empty(),
            _ => true,
        };
        visual::landing_tile(world, l.actions, id, icon, label, enabled);
        n.actions.insert(id, action);
    }
    // Recently opened first, then most recently changed.
    let list = if n.sources.enabled {
        n.sources.rows(false, "")
    } else {
        n.list.clone()
    };
    let mut notes: Vec<_> = list.iter().collect();
    let rank = |p: &str| n.recent.iter().position(|r| r == p).unwrap_or(usize::MAX);
    notes.sort_by(|a, b| {
        if n.sources.enabled {
            b.modified_at_utc
                .cmp(&a.modified_at_utc)
                .then(a.path.cmp(&b.path))
        } else {
            rank(&a.path)
                .cmp(&rank(&b.path))
                .then(b.modified_at_utc.cmp(&a.modified_at_utc))
        }
    });
    let rows: Vec<_> = notes
        .into_iter()
        .take(6)
        .map(|v| {
            let title = if v.title.trim().is_empty() {
                let path = sources::path(&v.path);
                path.rsplit('/').next().unwrap_or(&path).to_owned()
            } else {
                v.title.clone()
            };
            (
                v.path.clone(),
                title,
                if n.sources.enabled {
                    format!(
                        "{} · {}",
                        n.context(&v.path),
                        visual::relative_day(v.modified_at_utc)
                    )
                } else {
                    visual::relative_day(v.modified_at_utc)
                },
            )
        })
        .collect();
    if !rows.is_empty() {
        visual::landing_section(world, l.list, "Recent");
    }
    for (path, title, when) in rows {
        let id = next();
        let h = visual::landing_row(world, l.list, id, &title, Some(when));
        context::attach(world, h.root, path.clone());
        n.actions.insert(id, Action::Open(path));
    }
}
/// What the notes library says when it has no rows to show.
fn library_empty_text(n: &Notes, loading: bool) -> &'static str {
    let filtered = !n.filter.trim().is_empty() || n.group.is_some() || n.sources.folder.is_some();
    if loading {
        "Loading notes…"
    } else if n.browse == Browse::Tags && (n.sources.enabled || !n.list.is_empty()) {
        "No tagged notes here"
    } else if n.sources.enabled {
        if filtered { "No matching notes" } else { "No notes yet" }
    } else if n.list.is_empty() && !n.list_error.is_empty() {
        "No notes loaded. Refresh to retry."
    } else if n.list.is_empty() && !n.truncated && n.cursor.is_none() && n.started {
        "No notes in this vault yet."
    } else if n.list.is_empty() {
        "No notes loaded."
    } else {
        "No matching notes"
    }
}
fn render(world: &mut World, n: &mut Notes) {
    crate::ui::chrome::clear_document_tabs(world, true);
    let (Some(rows), Some(toolbar)) = (n.rows, n.toolbar) else {
        return;
    };
    let notice = n.notice.unwrap();
    let tabs = n.tabs.unwrap();
    let formatting = n.formatting.unwrap();
    let status = n.status.unwrap();
    let header = n.header.unwrap();
    let crumbs = n.crumbs.unwrap();
    for parent in [header, crumbs, rows, toolbar, notice, formatting, status] {
        for c in children_of(world, parent) {
            despawn(world, c);
        }
    }
    n.actions.clear();
    landing(world, n);
    sidebar_header(world, n, header);
    if !n.list_error.is_empty() {
        caption(world, rows, &n.list_error);
    }
    let (nodes, expanded) = library_model(n);
    let matches = n.tree_paths.len();
    // One message for an empty library, shown in the tree itself: while any
    // source is still loading, nothing may claim there are no notes.
    let loading = n.list_pending.is_some() || n.sources.enabled && n.sources.pending();
    let empty = library_empty_text(n, loading);
    if loading && matches > 0 {
        caption(world, rows, "Loading more notes…");
    }
    if let Some(parent) = n.library {
        let handle = VirtualTree::mount(
            world,
            parent,
            UiId(0x4e4f_5452),
            TreeProps {
                name: "Notes library".into(),
                empty: empty.into(),
                row_height: 34.,
                // The library sits on the sidebar's navigation plane: clear
                // rows with a wash for hover and selection, not a content
                // card inset in the sidebar.
                ..TreeProps::new("Notes library").translucent()
            },
            &nodes,
            &expanded,
        )
        .expect("notes tree model has unique daemon paths");
        if let Some(layout) = world.get_mut::<Layout>(handle.root) {
            layout.width = Size::Fill;
            layout.height = Size::Fill;
        }
        // Selecting a row opens the headings above it, so a note under a closed
        // tag or kind stays unmarked rather than forcing that heading open.
        let closed: std::collections::HashSet<_> = nodes
            .iter()
            .filter(|node| {
                matches!(n.browse, Browse::Tags | Browse::Kind)
                    && node.parent.is_some_and(|p| !expanded.contains(&p))
            })
            .map(|node| node.id)
            .collect();
        // A note listed under several tags has several rows; keep the one picked.
        let shown = handle.selected(world);
        let selected = n.selected.as_ref().and_then(|path| {
            let marks = |id: &NodeId| n.tree_paths.get(id) == Some(path) && !closed.contains(id);
            shown.filter(marks).or_else(|| {
                n.tree_paths
                    .keys()
                    .copied()
                    .filter(marks)
                    .min_by_key(|id| id.0)
            })
        });
        if shown != selected {
            let _ = handle.select(world, selected);
        }
        n.tree = Some(handle);
    }
    if n.cursor.is_some() {
        button(
            world,
            rows,
            n,
            "Load more notes",
            Action::More,
            n.list_pending.is_none(),
        );
    }
    if n.truncated {
        caption(world, rows, "Showing loaded notes only.");
    }
    if let Some(vault) = &n.sources.folder
        && n.sources.route(&vault.owner).is_some()
        && !n.sources.supports_active_api(vault)
    {
        caption(
            world,
            rows,
            "Read-only: this isn't its workshop's active vault.",
        );
    }
    if n.sources.enabled && (n.browse != Browse::Recent || n.group.is_some()) && n.sources.bounded()
    {
        caption(world, rows, "Covers the 100 newest notes in each vault.");
    }
    if n.live && n.selected.is_some() {
        world.remove::<Hidden>(formatting);
    } else {
        world.insert(formatting, Hidden);
    }
    // Nothing open: the landing names the place; the toolbar stays empty.
    let Some(path) = n.selected.clone() else {
        return;
    };
    sync_rich(world, n, &path);
    for visible in n.workspace_visible.clone() {
        if visible != path {
            sync_rich(world, n, &visible);
        }
    }
    // Writing gets a compact row of format glyphs; quote, undo and redo sit
    // in the "…" menu, and the editor keeps its own undo keys.
    if n.live {
        let enabled = can_deactivate_views(world, n);
        for (icon, label, command) in [
            (Icon::Bold, "Bold", MarkdownCommand::Strong),
            (Icon::Italic, "Italic", MarkdownCommand::Emphasis),
            (Icon::Type, "Heading", MarkdownCommand::Heading(1)),
            (Icon::List, "List", MarkdownCommand::Bullet),
        ] {
            icon_button(
                world,
                formatting,
                n,
                icon,
                label,
                |_| Action::Format(command),
                enabled,
            );
        }
    }
    // Retained open documents are navigation, not a pile of form controls.
    let open: Vec<String> = n
        .tab_order
        .iter()
        .filter(|p| !n.in_workspace.contains(*p))
        .cloned()
        .collect();
    if let Some(selected) = n.views.get(&path).filter(|_| !n.in_workspace.contains(&path)) {
        let specs: Vec<_> = open
            .iter()
            .map(|p| {
                let visible_path = sources::path(p);
                let title = n
                    .core
                    .get(p)
                    .map(|b| b.title.as_str())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| visible_path.rsplit('/').next().unwrap_or(&visible_path));
                TabSpec::new(n.views[p].tab, title)
                    .closable(false)
                    .icon(Icon::Book)
                    .dirty(n.core.get(p).is_some_and(|b| b.dirty))
            })
            .collect();
        let strip = TabStrip::mount(
            world,
            tabs,
            UiId(0x4e54_0001),
            TabStripProps::new("Open notes").translucent(true),
            &specs,
            TabId(selected.tab),
        )
        .unwrap();
        world.get_mut::<Layout>(strip.root).unwrap().height = Size::Px(34.);
        world.insert(strip.body, Hidden);
        crate::ui::chrome::document_tabs(world, strip, true);
        for path in &open {
            if let Some(tab) = strip.tab(world, TabId(n.views[path].tab)) {
                context::attach(world, tab, path.clone());
            }
        }
        n.tabstrip = Some(strip.root);
    }
    let location = sources::path(&path).replace('/', "  ›  ");
    let context = n.context(&path);
    let location = if context.is_empty() {
        location
    } else {
        format!("{context} · {location}")
    };
    let crumb = text(world, toolbar, &location, Typography::Secondary).unwrap();
    world.get_mut::<Layout>(crumb).unwrap().width = Size::Fill;
    world.get_mut::<Label>(crumb).unwrap().overflow = TextOverflow::Ellipsis;
    // One header row, as in medousa-home: the path, Save only while there is
    // something to save, find, and everything else behind "…".
    if n.sources.enabled && !n.readable(&path) {
        let reason = if n.note_target(&path).and_then(|t| t.route).is_none() {
            "Owning workshop disconnected"
        } else {
            "This vault can't be edited on this workshop yet"
        };
        caption(world, notice, reason);
    }
    if n.loads.contains_key(&path) {
        caption(world, notice, "Checking latest version…");
    }
    if let Some(b) = n.core.get(&path).cloned() {
        caption(world, status, &note_statistics(&b.content));
        if b.conflict || n.remote.contains_key(&path) {
            caption(
                world,
                notice,
                "Changed on workshop · your edits are preserved",
            );
        } else if b.dirty {
            caption(
                world,
                notice,
                "Unsaved changes · retained in this app window",
            );
        }
        let saving = n.saves.contains_key(&path);
        if b.dirty || saving {
            button(
                world,
                toolbar,
                n,
                if saving { "Saving…" } else { "Save" },
                Action::Save,
                b.dirty
                    && !b.conflict
                    && !saving
                    && !n.loads.contains_key(&path)
                    && !n.uncertain.contains(&path)
                    && !n.remote.contains_key(&path)
                    && n.readable(&path)
                    && b.content_hash.as_ref().is_some_and(|s| !s.is_empty()),
            );
        }
        let viewing = n.views.contains_key(&path);
        icon_button(
            world,
            toolbar,
            n,
            Icon::Search,
            "Find / Replace",
            |_| Action::Find,
            viewing,
        );
        icon_button(
            world,
            toolbar,
            n,
            Icon::Ellipsis,
            "More note actions",
            Action::Overflow,
            true,
        );
        if let Some(remote) = n.remote.get(&path) {
            caption(
                world,
                notice,
                "This note changed on the workshop. Compare it with the version below, merge your changes, then save. Nothing is overwritten until you save.",
            );
            // Bounded preview; the local editor is never replaced by conflict bytes.
            let preview: String = remote.content.chars().take(1200).collect();
            caption(
                world,
                notice,
                &format!(
                    "Latest version on the workshop:\n{}{}",
                    preview,
                    if remote.content.chars().count() > 1200 {
                        "\n[preview truncated]"
                    } else {
                        ""
                    }
                ),
            );
            button(
                world,
                notice,
                n,
                "Keep my edits · acknowledge latest baseline",
                Action::Acknowledge,
                true,
            );
        }
    }
    if let Some(error) = n.errors.get(&path) {
        caption(world, notice, error);
    }
    sync_visibility(world, n);
}

fn sync_visibility(world: &mut World, n: &Notes) {
    for (p, v) in &n.views {
        let visible = n.workspace_visible.contains(p) || n.selected.as_ref() == Some(p);
        if visible {
            world.remove::<Hidden>(v.root);
        } else {
            world.insert(v.root, Hidden);
        }
        if let Some(bar) = v.find {
            if visible && n.source && v.find_open {
                world.remove::<Hidden>(bar.root);
            } else {
                world.insert(bar.root, Hidden);
            }
        }
        if visible && n.source {
            world.remove::<Hidden>(v.handle.root);
        } else {
            world.insert(v.handle.root, Hidden);
        }
        if visible && n.live {
            world.remove::<Hidden>(v.rich.root);
        } else {
            world.insert(v.rich.root, Hidden);
        }
        if visible && !n.source && !n.live {
            world.remove::<Hidden>(v.preview);
            if let Some(b) = n.core.get(p) {
                let source = document_body(&b.content);
                let view = world.get_mut::<MarkdownView>(v.preview).unwrap();
                if view.source() != source {
                    view.set_markdown(source);
                }
            }
        } else {
            world.insert(v.preview, Hidden);
        }
    }
}

/// A retained note pane. Reparent `entity`, never recreate its editors.
#[derive(Clone, Debug)]
pub struct WorkspaceItem {
    pub path: String,
    pub title: String,
    pub entity: Entity,
    pub dirty: bool,
}
/// Listed vault notes for the Workspace picker: (path, title).
pub fn workspace_catalog(world: &World) -> Vec<(String, String)> {
    recent_notes(world)
        .into_iter()
        .map(|n| (n.path, n.title))
        .collect()
}
/// Known notes, recently opened first, then most recently changed.
pub(crate) fn recent_notes(world: &World) -> Vec<VaultNoteSummary> {
    let Some(n) = world.resource::<Notes>() else {
        return Vec::new();
    };
    let rank = |p: &str| n.recent.iter().position(|r| r == p).unwrap_or(usize::MAX);
    if n.sources.enabled {
        return n.sources.rows(false, "");
    }
    let mut notes = n.list.clone();
    notes.sort_by(|a, b| {
        rank(&a.path)
            .cmp(&rank(&b.path))
            .then(b.modified_at_utc.cmp(&a.modified_at_utc))
    });
    notes
}
/// Text of a note that is already open; nothing is fetched.
pub(crate) fn open_text(world: &World, path: &str) -> Option<String> {
    Some(world.resource::<Notes>()?.core.get(path)?.content.clone())
}
pub fn workspace_items(world: &World) -> Vec<WorkspaceItem> {
    let Some(n) = world.resource::<Notes>() else {
        return Vec::new();
    };
    n.tab_order
        .iter()
        .filter_map(|path| {
            let view = n.views.get(path)?;
            let buffer = n.core.get(path)?;
            Some(WorkspaceItem {
                path: path.clone(),
                title: buffer.title.clone(),
                entity: view.root,
                dirty: buffer.dirty,
            })
        })
        .collect()
}
/// Empty placement restores dedicated Notes visibility. The host owns reparenting.
pub fn workspace_show(world: &mut World, paths: &[String]) {
    let Some(state) = world.resource_mut::<Notes>() else {
        return;
    };
    let mut n = std::mem::take(state);
    n.workspace_visible = paths
        .iter()
        .filter(|p| n.views.contains_key(*p))
        .cloned()
        .collect();
    sync_visibility(world, &n);
    *world.resource_mut::<Notes>().unwrap() = n;
}
/// Change command context without changing navigation or replacing a document.
pub fn workspace_focus(world: &mut World, path: &str) -> bool {
    if world
        .resource::<Notes>()
        .is_some_and(|n| !can_deactivate_views(world, n))
    {
        return false;
    }
    let Some(n) = world.resource_mut::<Notes>() else {
        return false;
    };
    if !n.views.contains_key(path) {
        return false;
    }
    if n.selected.as_deref() != Some(path) {
        n.selected = Some(path.into());
        n.redraw = true;
    }
    true
}

/// The note Notes shows, if any, so Workspace can give it back.
pub(crate) fn place(world: &World) -> Option<Option<String>> {
    world.resource::<Notes>().map(|n| n.selected.clone())
}
/// Put Notes back on the note it showed. A note that has since closed, or an
/// edit still composing, leaves Notes where it is.
pub(crate) fn return_to(world: &mut World, selected: Option<String>) -> bool {
    if world
        .resource::<Notes>()
        .is_none_or(|n| !can_deactivate_views(world, n))
    {
        return false;
    }
    let n = world.resource_mut::<Notes>().unwrap();
    if selected.as_ref().is_some_and(|p| !n.views.contains_key(p)) {
        return false;
    }
    if n.selected != selected {
        n.selected = selected;
        n.redraw = true;
    }
    true
}

pub(crate) fn link_notice(world: &mut World, path: &str, message: &str) {
    if let Some(n) = world.resource_mut::<Notes>() {
        n.errors.insert(path.into(), message.into());
        n.redraw = true;
    }
}
/// Context is the actual emitting note, not whichever tab is selected later.
pub(crate) fn link_context(world: &World, view: Entity) -> Option<String> {
    let n = world.resource::<Notes>()?;
    n.views
        .iter()
        .find_map(|(path, v)| (v.preview == view || v.rich.root == view).then(|| path.clone()))
}
#[cfg(test)]
pub(crate) fn complete_identity_fixture(world: &mut World) {
    let serial = world
        .resource::<Notes>()
        .unwrap()
        .management
        .pending
        .unwrap();
    apply(
        world,
        NoteUpdate {
            command: NoteCommand {
                serial,
                target: None,
                operation: Operation::Manage(management::Command::Identity),
            },
            result: Ok(Response::Managed(
                serde_json::json!({"activeRootId":"fixture-root", "roots":[]}),
            )),
        },
    );
}
#[cfg(test)]
pub(crate) fn set_list(world: &mut World, list: Vec<VaultNoteSummary>) {
    world.resource_mut::<Notes>().unwrap().list = list;
}
pub(crate) fn selected_path(world: &World) -> Option<String> {
    world.resource::<Notes>()?.selected.clone()
}
pub(crate) fn local_path(key: &str) -> std::borrow::Cow<'_, str> {
    sources::path(key)
}
pub(crate) fn location(world: &World, key: &str) -> String {
    world
        .resource::<Notes>()
        .map_or_else(String::new, |n| n.context(key))
}
pub(crate) fn workspace_resource(
    key: &str,
    legacy_owner: Option<&str>,
) -> Option<crate::multiplexer_model::Resource> {
    let (path, workshop_id, root_id) = if let Some((vault, path)) = sources::reference(key) {
        (path, vault.owner, Some(vault.root))
    } else {
        (key.into(), legacy_owner?.into(), None)
    };
    Some(crate::multiplexer_model::Resource::Note {
        path,
        workshop_id,
        root_id,
    })
}
/// The key Notes knows a Workspace note by, as `workspace_open_owned` opens it.
fn owned_key(world: &World, owner: &str, root: Option<&str>, path: &str) -> Option<String> {
    if world.resource::<Notes>().is_some_and(|n| n.sources.enabled) {
        Some(
            Vault {
                owner: owner.into(),
                root: root?.into(),
            }
            .key(path),
        )
    } else {
        Some(path.into())
    }
}
/// Workspace opened this note for itself: keep it out of Notes' tabs, even
/// while it is still loading.
pub(crate) fn workspace_hide(world: &mut World, owner: &str, root: Option<&str>, path: &str) {
    let Some(key) = owned_key(world, owner, root, path) else {
        return;
    };
    if let Some(n) = world.resource_mut::<Notes>() {
        n.in_workspace.insert(key);
        n.redraw = true;
    }
}
fn path_of(n: &Notes, entity: Entity) -> Option<String> {
    n.views
        .iter()
        .find(|(_, v)| v.root == entity)
        .map(|(p, _)| p.clone())
}
/// The panes of notes Workspace keeps out of Notes' tabs.
pub(crate) fn workspace_tucked(world: &World) -> std::collections::HashSet<Entity> {
    let Some(n) = world.resource::<Notes>() else {
        return Default::default();
    };
    n.in_workspace
        .iter()
        .filter_map(|p| n.views.get(p))
        .map(|v| v.root)
        .collect()
}
/// "Open here": the note becomes one of Notes' tabs, shown.
pub(crate) fn workspace_adopt(world: &mut World, entity: Entity) {
    let Some(path) = world.resource::<Notes>().and_then(|n| path_of(n, entity)) else {
        return;
    };
    world.resource_mut::<Notes>().unwrap().in_workspace.remove(&path);
    crate::surfaces::select(world, crate::surfaces::SurfaceId::Notes);
    if crate::surfaces::active(world) == crate::surfaces::SurfaceId::Notes {
        return_to(world, Some(path));
    }
}
/// Workspace closed its last tab for this note: Notes closes it too, unless
/// it holds unsaved text, which then shows as one of Notes' own tabs.
pub(crate) fn workspace_release(world: &mut World, entity: Entity) {
    let Some(mut n) = world.resource_mut::<Notes>().map(std::mem::take) else {
        return;
    };
    if let Some(path) = path_of(&n, entity)
        && n.in_workspace.remove(&path)
        && management::clean(&n, &path)
    {
        management::forget(world, &mut n, &path);
        n.redraw = true;
    }
    *world.resource_mut::<Notes>().unwrap() = n;
}
/// Notes never shows a note that only Workspace has open.
pub(crate) fn leave_tucked(world: &mut World) {
    if world
        .resource::<Notes>()
        .is_none_or(|n| !can_deactivate_views(world, n))
    {
        return;
    }
    let n = world.resource_mut::<Notes>().unwrap();
    if !n.selected.as_ref().is_some_and(|p| n.in_workspace.contains(p)) {
        return;
    }
    n.selected = n
        .tab_order
        .iter()
        .find(|p| !n.in_workspace.contains(*p))
        .cloned();
    n.redraw = true;
}
pub(crate) fn workspace_open_owned(
    world: &mut World,
    owner: &str,
    root: Option<&str>,
    path: &str,
) -> bool {
    if world.resource::<Notes>().is_some_and(|n| n.sources.enabled) {
        // Persisted legacy pins have no vault identity, even if one vault is
        // configured today. Keep their references, but never reinterpret them.
        let Some(root) = root else { return false };
        workspace_open(
            world,
            &Vault {
                owner: owner.into(),
                root: root.into(),
            }
            .key(path),
        )
    } else if root.is_none()
        && crate::workshops::binding(world, crate::surfaces::SurfaceId::Notes)
            .is_some_and(|b| b.authority == owner)
    {
        workspace_open(world, path)
    } else {
        false
    }
}
pub(crate) fn link_owner(key: &str) -> Option<String> {
    Some(sources::reference(key)?.0.owner)
}
struct PendingLink {
    serial: u64,
    path: String,
    heading: Option<String>,
    origin: LinkOrigin,
}

pub(crate) enum LinkOrigin {
    Note(String),
    Chat(String),
    Other,
}

impl LinkOrigin {
    fn notice(&self, world: &mut World, message: &str) {
        match self {
            Self::Note(key) => link_notice(world, key, message),
            Self::Chat(session) => crate::ui::link_notice(world, session, message),
            Self::Other => {}
        }
    }
}

impl Notes {
    fn cancel_link(&mut self) {
        if let Some(link) = self.pending_link.take() {
            self.queue.retain(|c| c.serial != link.serial);
            self.sources.inflight.remove(&link.serial);
        }
    }
}

pub(crate) fn cancel_link(world: &mut World) {
    if let Some(n) = world.resource_mut::<Notes>() {
        n.cancel_link();
    }
}

const LINK_UNAVAILABLE: &str =
    "This link's workshop isn't connected.";
const LINK_BLOCKED: &str = "Cannot open the note while Notes navigation is blocked.";

pub(crate) fn open_link(
    world: &mut World,
    owner: &str,
    origin: LinkOrigin,
    path: String,
    heading: Option<String>,
) {
    use crate::surfaces::{self, SurfaceId};
    cancel_link(world);
    if !merged(world) {
        if crate::workshops::navigate_binding(world, SurfaceId::Notes, owner) {
            open_path(world, path, heading);
        } else {
            origin.notice(world, LINK_UNAVAILABLE);
        }
        return;
    }
    surfaces::select(world, SurfaceId::Notes);
    if surfaces::effective(world) != SurfaceId::Notes {
        origin.notice(world, LINK_BLOCKED);
        return;
    }
    sources::sync(world);
    let n = world.resource_mut::<Notes>().unwrap();
    let target = n.sources.target(owner, None);
    if target.route.is_none() {
        origin.notice(world, LINK_UNAVAILABLE);
        return;
    }
    if !management::valid_path(&path) {
        origin.notice(world, "This note link does not contain a valid note path.");
        return;
    }
    // Use a fresh roots-only read from the emitting workshop. Sidebar recents
    // and search may be missing, stale, or scoped to another workshop.
    let serial = n.enqueue_target(Operation::LinkRoots, Some(target));
    n.pending_link = Some(PendingLink {
        serial,
        path,
        heading,
        origin,
    });
}

fn resolve_link(
    link: &PendingLink,
    owner: &str,
    roots: medousa_types::VaultRootsResponse,
) -> Result<String, &'static str> {
    let root = if let LinkOrigin::Note(key) = &link.origin {
        let (vault, _) = sources::reference(key)
            .filter(|(v, _)| v.owner == owner)
            .ok_or("This note link does not have a known vault identity.")?;
        roots.roots.iter().find(|root| root.id == vault.root)
    } else if let [root] = roots.roots.as_slice() {
        Some(root)
    } else if roots.roots.is_empty() {
        return Err("This link's workshop has no vault set up.");
    } else {
        return Err(
            "This note link is ambiguous. Open the note from the emitting workshop’s vault catalog.",
        );
    };
    let root = root
        .filter(|r| !r.id.is_empty())
        .ok_or("This link's vault isn't set up on its workshop.")?;
    Ok(Vault {
        owner: owner.into(),
        root: root.id.clone(),
    }
    .key(&link.path))
}

pub(crate) fn open_path(world: &mut World, path: String, heading: Option<String>) {
    crate::surfaces::select(world, crate::surfaces::SurfaceId::Notes);
    if crate::surfaces::effective(world) != crate::surfaces::SurfaceId::Notes {
        return;
    }
    let _ = open_path_retained(world, path, heading);
}
/// A name a new note could take.
pub(crate) fn valid_title(title: &str) -> bool {
    management::path_for(title).is_some()
}
/// Show Notes and start a note called `title` there.
pub(crate) fn create_titled(world: &mut World, title: &str) {
    crate::surfaces::select(world, crate::surfaces::SurfaceId::Notes);
    if crate::surfaces::effective(world) == crate::surfaces::SurfaceId::Notes
        && let Some(n) = world.resource_mut::<Notes>()
    {
        n.pending_create = if n.sources.enabled {
            Some(title.trim().to_owned()).filter(|t| !t.is_empty())
        } else {
            management::path_for(title)
        };
    }
}
/// What the vault's own search finds for `query`, or `None` while it looks.
/// One search runs at a time, so typing asks no faster than it answers.
pub(crate) fn find(world: &mut World, query: &str) -> Option<Vec<VaultSearchHit>> {
    let n = world.resource_mut::<Notes>()?;
    if n.sources.enabled {
        let needle = query.to_lowercase();
        return Some(
            n.sources
                .rows(false, "")
                .into_iter()
                .filter(|note| {
                    format!("{} {}", note.title, sources::path(&note.path))
                        .to_lowercase()
                        .contains(&needle)
                })
                .map(|note| VaultSearchHit {
                    note,
                    score: 1.,
                    matched_terms: vec![],
                    snippet: None,
                })
                .collect(),
        );
    }
    if let Some((_, hits)) = n.found.as_ref().filter(|f| f.0 == query) {
        return Some(hits.clone());
    }
    if n.finding.is_none() {
        let serial = n.enqueue(Operation::Find(query.to_owned()));
        n.finding = Some((serial, query.to_owned()));
    }
    None
}
/// Answer the search in `command` with (path, title, snippet) hits.
#[cfg(test)]
pub(crate) fn answer_find(world: &mut World, command: NoteCommand, hits: &[(&str, &str, &str)]) {
    let hits: Vec<_> = hits
        .iter()
        .map(|(path, title, snippet)| {
            serde_json::json!({"note": {"path": path, "title": title, "tags": [], "modified_at_utc": chrono::Utc::now(), "size_bytes": 1, "content_hash": ""}, "score": 1., "matched_terms": [], "snippet": snippet})
        })
        .collect();
    let found = serde_json::json!({"query": "", "hits": hits});
    let found = serde_json::from_value(found).expect("search response");
    apply(
        world,
        NoteUpdate {
            command,
            result: Ok(Response::Found(found)),
        },
    );
}
/// Whether the list of notes is still on its way.
pub(crate) fn listing(world: &World) -> bool {
    world
        .resource::<Notes>()
        .is_some_and(|n| n.initializing || n.list_pending.is_some() || n.sources.pending())
}
/// Let searches be asked again, so edits made since are found and one that
/// was never answered isn't waited for.
pub(crate) fn forget_found(world: &mut World) {
    if let Some(n) = world.resource_mut::<Notes>() {
        n.found = None;
        n.finding = None;
    }
}
/// Request an exact existing note without selecting the dedicated Notes view.
/// The caller must verify the workshop binding before entering this loader.
pub(crate) fn workspace_open(world: &mut World, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let tucked = world
        .resource::<Notes>()
        .is_some_and(|n| n.in_workspace.contains(path));
    let opened = open_path_retained(world, path.to_owned(), None);
    if tucked && let Some(n) = world.resource_mut::<Notes>() {
        n.in_workspace.insert(path.to_owned());
    }
    opened
}
fn open_path_retained(world: &mut World, path: String, heading: Option<String>) -> bool {
    let Some(mut n) = world.resource_mut::<Notes>().map(std::mem::take) else {
        return false;
    };
    n.cancel_link();
    capture(world, &mut n);
    capture_rich(world, &mut n);
    if n.sources.enabled && sources::reference(&path).is_none() {
        *world.resource_mut::<Notes>().unwrap() = n;
        return false;
    }
    if !can_deactivate_views(world, &n) || n.management.pending.is_some() && !n.initializing {
        *world.resource_mut::<Notes>().unwrap() = n;
        return false;
    }
    n.pending_heading = heading.filter(|h| !h.is_empty()).map(|h| (path.clone(), h));
    if n.pending_heading.is_some() {
        // A heading link is a reading action. Retain rich/source drafts, but
        // reveal its destination in the read preview's virtualized scrollport.
        n.live = false;
        n.source = false;
    }
    if n.initializing {
        n.pending_navigation = Some(path);
    } else {
        open_note(world, &mut n, path);
    }
    *world.resource_mut::<Notes>().unwrap() = n;
    true
}
fn open_note(world: &mut World, n: &mut Notes, path: String) {
    // Opening a note from Notes makes it one of Notes' own tabs.
    n.in_workspace.remove(&path);
    n.cancel_link();
    if n.management.pending.is_some() || n.sources.enabled && sources::reference(&path).is_none() {
        return;
    }
    let composing = !can_deactivate_views(world, n);
    if composing && n.selected.as_ref() != Some(&path) {
        if let Some(p) = n.selected.clone() {
            n.errors
                .insert(p, "Finish text composition before switching notes.".into());
        }
        n.redraw = true;
    } else {
        if n.selected.as_ref() != Some(&path) {
            // Match VaultTreeNode's one-shot reveal: explicit note navigation
            // opens ancestors, but later user collapse stays authoritative.
            let vault = sources::reference(&path).map(|(v, _)| v);
            let local = sources::path(&path);
            for (end, _) in local.match_indices('/') {
                filters::set_open(n, sources::folder_key(vault.as_ref(), &local[..end]), true);
            }
            if vault.is_some() {
                filters::set_open(n, sources::folder_key(vault.as_ref(), ""), true);
            }
            let old_editors: Vec<_> = n
                .views
                .values()
                .flat_map(|v| [v.handle.editor, v.rich.root])
                .collect();
            if let Some(focus) = world.resource_mut::<Focus>() {
                if focus.entity.is_some_and(|e| old_editors.contains(&e)) {
                    focus.entity = None;
                }
            }
        }
        if n.selected.as_ref() != Some(&path) {
            n.recent.retain(|p| p != &path);
            n.recent.insert(0, path.clone());
            n.recent.truncate(60);
        }
        n.selected = Some(path.clone());
        if !n.views.contains_key(&path) {
            n.load(path);
        }
        n.redraw = true;
    }
}
/// The editor's "…" menu: modes, find, refresh, and the format commands
/// that have no glyph in the compact row.
fn open_overflow(world: &mut World, n: &mut Notes, anchor: Entity) {
    use rndr_ui::menu::{MenuAt, MenuEntry, MenuItem, open_menu};
    let Some(path) = n.selected.clone() else {
        return;
    };
    let idle = can_deactivate_views(world, n);
    let busy = n.saves.contains_key(&path) || n.loads.contains_key(&path);
    let mut actions = HashMap::new();
    let mut entry = |label: &str, action: Action, enabled: bool| {
        let id = next();
        actions.insert(id, action);
        MenuEntry::from(MenuItem::new(id, label).enabled(enabled))
    };
    let mut entries = vec![
        if n.live {
            entry("Read", Action::Read, true)
        } else {
            entry("Write", Action::Write, true)
        },
        entry(
            if n.source {
                "Back to rich editing"
            } else {
                "Edit source"
            },
            Action::ToggleSource,
            true,
        ),
        entry("Find / Replace", Action::Find, n.views.contains_key(&path)),
        entry("Check for changes", Action::Check, !busy),
    ];
    if n.live {
        for (label, command) in [
            ("Quote", MarkdownCommand::Quote),
            ("Undo", MarkdownCommand::Undo),
            ("Redo", MarkdownCommand::Redo),
        ] {
            entries.push(entry(label, Action::Format(command), idle));
        }
    }
    if let Ok(menu) = open_menu(world, anchor, MenuAt::Below, &entries) {
        n.menu = Some((menu, actions));
    }
}
/// Readable Unicode text with GitHub-style
/// punctuation removal/hyphens, and numeric suffixes for duplicate headings.
fn heading_slug(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            if c.is_whitespace() {
                Some('-')
            } else if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c)
            } else {
                None
            }
        })
        .collect()
}
fn reveal_heading(world: &mut World, n: &mut Notes) {
    let Some((path, heading)) = n.pending_heading.as_ref() else {
        return;
    };
    if n.selected.as_ref() != Some(path) || n.source || n.live {
        return;
    }
    let Some(view) = n.views.get(path) else {
        return;
    };
    let Some(markdown) = world.get_mut::<MarkdownView>(view.preview) else {
        return;
    };
    let wanted = heading_slug(heading);
    let mut counts = HashMap::<String, usize>::new();
    let target = markdown
        .blocks()
        .iter()
        .enumerate()
        .find_map(|(index, block)| {
            if !matches!(block.kind, MarkdownKind::Heading(_)) {
                return None;
            }
            let base = heading_slug(&block.text);
            let count = counts.entry(base.clone()).or_default();
            let slug = if *count == 0 {
                base
            } else {
                format!("{base}-{count}")
            };
            *count += 1;
            (slug == wanted).then_some(index)
        });
    // scroll_to_block rejects an unsynced source: keep the request until the
    // plugin's next parse/measure pass instead of jumping using stale geometry.
    if let Some(index) = target {
        if markdown.scroll_to_block(index) {
            n.pending_heading = None;
            frame_wake(world).wake();
        }
    } else {
        let parsed = parse_markdown(markdown.source());
        if parsed.len() == markdown.blocks().len()
            && parsed
                .iter()
                .zip(markdown.blocks())
                .all(|(a, b)| a.kind == b.kind && a.text == b.text)
        {
            n.errors
                .insert(path.clone(), format!("Heading not found: {heading}"));
            n.pending_heading = None;
            n.redraw = true;
        }
    }
}
pub fn tick(world: &mut World) {
    if world.resource::<Notes>().is_none() {
        return;
    }
    sources::sync(world);
    for ev in events::<rndr_ui::menu::MenuPicked>(world).to_vec() {
        let n = world.resource_mut::<Notes>().unwrap();
        if n.menu.as_ref().is_some_and(|(m, _)| m.root == ev.menu) {
            let (_, mut actions) = n.menu.take().unwrap();
            if let Some(choice) = actions.remove(&ev.item) {
                n.actions.insert(ev.item, choice);
                action(world, &HostIntent::Command(ev.item));
                return;
            }
        }
    }
    let mut n = std::mem::take(world.resource_mut::<Notes>().unwrap());
    capture(world, &mut n);
    capture_rich(world, &mut n);
    let tree_events: Vec<_> = events::<TreeEvent>(world)
        .iter()
        .filter(|event| n.tree.is_some_and(|tree| tree.root == event.tree))
        .copied()
        .collect();
    let asked = tree_events.iter().find_map(|event| match event.kind {
        TreeEventKind::ContextMenu(request) => Some(request),
        _ => None,
    });
    for event in tree_events {
        match event.kind {
            // A right-click marks its row while the menu is up; it opens nothing.
            TreeEventKind::Selected(id) if asked.is_some_and(|a| Some(a.id) == id) => {
                n.redraw = true;
            }
            TreeEventKind::ContextMenu(request) => {
                context::row(world, &n, event.tree, request.id, request.at);
            }
            TreeEventKind::Selected(Some(id)) | TreeEventKind::Activated(id) => {
                if let Some(path) = n.tree_paths.get(&id).cloned() {
                    n.cancel_link();
                    if n.selected.as_ref() != Some(&path) {
                        open_note(world, &mut n, path);
                        // Restore authoritative selection after a composition or
                        // management gate rejects the tree's local selection.
                        n.redraw = true;
                    }
                }
            }
            TreeEventKind::Expanded(id, open) if n.filter.is_empty() => {
                if let Some(key) = n.tree_ids.iter().find_map(|(key, v)| {
                    (*v == id).then(|| key.strip_prefix("folder:").unwrap_or(key).to_owned())
                }) {
                    let changed = filters::set_open(&mut n, key, open);
                    n.redraw |= changed;
                }
            }
            _ => {}
        }
    }
    for event in events::<TabStripEvent>(world).to_vec() {
        if n.tabstrip == Some(event.strip) {
            match event.kind {
                TabStripEventKind::Activated(id) => {
                    if let Some(path) = n
                        .views
                        .iter()
                        .find_map(|(p, v)| (v.tab == id.0).then(|| p.clone()))
                    {
                        open_note(world, &mut n, path);
                    }
                }
                TabStripEventKind::Reordered(moved) if can_deactivate_views(world, &n) => {
                    let specs: Vec<_> = n
                        .tab_order
                        .iter()
                        .filter_map(|path| {
                            n.views
                                .get(path)
                                .map(|v| TabSpec::new(v.tab, path).closable(false))
                        })
                        .collect();
                    if let Some(order) =
                        rndr_ui::tabs::reorder_tabs(&specs, moved.id, moved.target, moved.place)
                    {
                        n.tab_order = order
                            .iter()
                            .filter_map(|tab| {
                                n.views
                                    .iter()
                                    .find_map(|(path, v)| (v.tab == tab.id.0).then(|| path.clone()))
                            })
                            .collect();
                        n.redraw = true;
                    }
                }
                _ => {}
            }
        }
    }
    capture(world, &mut n);
    capture_rich(world, &mut n);
    if n.pending_create.is_some() && can_deactivate_views(world, &n) {
        if n.sources.enabled
            && crate::surfaces::effective(world) != crate::surfaces::SurfaceId::Notes
        {
            // Left before its vault was known; don't create it behind their back.
            n.pending_create = None;
        } else {
            management::create_pending(world, &mut n);
        }
    }
    if let Some(s) = n
        .search
        .and_then(|s| world.get::<Label>(s))
        .map(|l| l.text.clone())
    {
        if s != n.filter {
            n.filter = s;
            if n.sources.enabled {
                sources::query_changed(&mut n);
            }
            n.redraw = true;
        }
    }
    // Keep statistics current without remounting the library on every keystroke.
    if let Some(parent) = n.status {
        if let Some(buffer) = n.selected.as_ref().and_then(|p| n.core.get(p)) {
            let statistics = note_statistics(&buffer.content);
            for child in children_of(world, parent) {
                if let Some(label) = world.get_mut::<Label>(child) {
                    label.text.clone_from(&statistics);
                }
            }
        }
    }
    // A redraw would take the row or tab an open menu hangs from.
    if n.redraw && !crate::menus::is_open(world) {
        n.redraw = false;
        render(world, &mut n);
    }
    reveal_heading(world, &mut n);
    *world.resource_mut::<Notes>().unwrap() = n;
}
/// Consume only Notes primary-F presses. Keep arrival order for other widgets.
pub fn keyboard(world: &mut World) {
    if crate::surfaces::effective(world) != crate::surfaces::SurfaceId::Notes
        || !can_deactivate(world)
        || world
            .resource::<Input>()
            .is_some_and(|i| !i.ime_preedit.is_empty() || !i.ime_commit.is_empty())
    {
        return;
    }
    let platform = world
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let keys = world
        .resource_mut::<Input>()
        .map(|i| std::mem::take(&mut i.keys))
        .unwrap_or_default();
    let mut kept = Vec::with_capacity(keys.len());
    let mut consumed = false;
    for event in keys {
        if !event.released
            && !event.repeat
            && !event.synthetic
            && Keystroke::character('f')
                .primary()
                .matches(&event, platform)
            && shortcut(world, "find")
        {
            consumed = true;
        } else {
            kept.push(event);
        }
    }
    if let Some(input) = world.resource_mut::<Input>() {
        // rndr_render::Runner and Input::push_key use the FIRST press, not
        // the first mappable press. Reconstruct only after actual consumption;
        // legacy-only input and rejected events must remain untouched.
        if consumed {
            input.key = kept
                .iter()
                .find(|e| !e.released)
                .and_then(|e| rndr_core::legacy_key(e, platform));
        }
        input.keys = kept;
    }
}

/// Queue a host-routed Notes shortcut without crossing an active IME session.
/// The shared shell owns active-surface and key-event consumption policy.
pub fn shortcut(world: &mut World, command: &str) -> bool {
    let Some(n) = world.resource::<Notes>() else {
        return false;
    };
    if !matches!(command, "find" | "save" | "write" | "read" | "source")
        || !can_deactivate_views(world, n)
        || !n.selected.as_ref().is_some_and(|p| n.views.contains_key(p))
    {
        return false;
    }
    let requested = match command {
        "save" => Action::Save,
        "write" => Action::Write,
        "read" => Action::Read,
        "source" => Action::ToggleSource,
        _ => Action::Find,
    };
    let id = next();
    world
        .resource_mut::<Notes>()
        .unwrap()
        .actions
        .insert(id, requested);
    action(world, &HostIntent::Command(id))
}

pub fn action(world: &mut World, host: &HostIntent) -> bool {
    let HostIntent::Command(id) = host else {
        return false;
    };
    let Some(a) = world
        .resource::<Notes>()
        .and_then(|n| n.actions.get(id).or_else(|| n.management.actions.get(id)))
        .cloned()
    else {
        return false;
    };
    let mut n = std::mem::take(world.resource_mut::<Notes>().unwrap());
    capture(world, &mut n);
    capture_rich(world, &mut n);
    if n.management.pending.is_some() && !matches!(a, Action::Manage(_)) {
        *world.resource_mut::<Notes>().unwrap() = n;
        return true;
    }
    match a {
        Action::Manage(a) => {
            management::action(world, &mut n, a);
            n.redraw = true;
        }
        Action::Picker(which, anchor) => open_picker(world, &mut n, which, anchor),
        Action::ScopeMenu(anchor) => sidebar::scope_menu(world, &n, anchor),
        Action::Availability(anchor) => sidebar::availability(world, &n, anchor),
        Action::Folder(vault) => sidebar::select_folder(&mut n, vault),
        Action::Overflow(anchor) => open_overflow(world, &mut n, anchor),
        Action::Group(group) => {
            n.group = group;
            n.redraw = true;
        }
        Action::SearchList if can_deactivate_views(world, &n) => {
            n.searching = !n.searching;
            if !n.searching {
                world
                    .get_mut::<Label>(n.search.unwrap())
                    .unwrap()
                    .text
                    .clear();
            }
            if let Some(f) = world.resource_mut::<Focus>() {
                f.entity = if n.searching { n.search } else { None };
            }
            n.redraw = true;
        }
        Action::SearchList => (),
        Action::Browse(mode) => {
            n.browse = mode;
            n.redraw = true;
        }
        Action::Find => {
            if can_deactivate_views(world, &n) {
                if let Some(v) = n.selected.as_ref().and_then(|p| n.views.get_mut(p)) {
                    if n.find_tools.is_some() {
                        let parent = v.root;
                        if v.find.is_none() {
                            v.find = rndr_ui::source_tools::FindBar::mount(
                                world,
                                parent,
                                v.handle.editor,
                            )
                            .ok();
                        }
                        if let Some(bar) = v.find {
                            // Rich was captured above. The source is now the single
                            // visible writer, using its existing retained history.
                            v.find_open = !v.find_open || !n.source;
                            n.source = true;
                            n.live = false;
                            if let Some(focus) = world.resource_mut::<Focus>() {
                                focus.entity = if v.find_open {
                                    Some(bar.query)
                                } else {
                                    Some(v.handle.editor)
                                };
                            }
                            n.redraw = true;
                        }
                    }
                }
            }
        }
        Action::Refresh => n.list_page(false),
        Action::More => {
            if n.cursor.is_some() {
                n.list_page(true);
            }
        }
        Action::Open(path) => open_note(world, &mut n, path),
        Action::ToggleSource => {
            // Never hide the platform's active marked-text owner.
            let composing = !can_deactivate_views(world, &n);
            if !composing {
                n.source = !n.source;
                n.live = false;
                if let Some(focus) = world.resource_mut::<Focus>() {
                    focus.entity = None;
                }
                n.redraw = true;
            }
        }
        Action::Write | Action::Read => {
            if can_deactivate_views(world, &n) {
                n.live = matches!(a, Action::Write);
                n.source = false;
                if let Some(focus) = world.resource_mut::<Focus>() {
                    focus.entity = None;
                }
                n.redraw = true;
            }
        }
        Action::Format(command) => {
            if n.live && can_deactivate_views(world, &n) {
                if let Some(path) = n.selected.clone() {
                    if let Some(v) = n.views.get(&path) {
                        if let Err(error) = v.rich.command(world, command) {
                            n.errors
                                .insert(path, format!("Formatting was not applied: {error:?}"));
                        }
                    }
                    capture_rich(world, &mut n);
                    n.redraw = true;
                }
            }
        }
        Action::Save => n.save(),
        Action::Check => {
            if let Some(p) = n.selected.clone() {
                n.load(p);
            }
        }
        Action::Acknowledge => {
            if let Some(path) = n.selected.clone() {
                if let (Some(remote), Some(local)) =
                    (n.remote.remove(&path), n.core.get(&path).cloned())
                {
                    let token = version(remote.note_version, remote.note.content_hash);
                    let _ = n.core.dispatch(VaultBufferCommand::SeedBuffer {
                        buffer: NoteBufferFact {
                            baseline_content: remote.content,
                            content_hash: token,
                            conflict: false,
                            ..local
                        },
                    });
                    n.uncertain.remove(&path);
                    n.errors.remove(&path);
                    n.redraw = true;
                }
            }
        }
    }
    *world.resource_mut::<Notes>().unwrap() = n;
    tick(world);
    true
}
pub(crate) fn dispatch(world: &mut World) -> Vec<NoteCommand> {
    sources::sync(world);
    drain_commands(world)
}
impl NoteCommand {
    pub(crate) fn target(&self) -> Option<(&str, Option<u64>)> {
        self.target.as_ref().map(|t| (t.owner.as_str(), t.route))
    }
}
pub(crate) fn dispatched(w: &mut World, c: NoteCommand) {
    if let Some(n) = w.resource_mut::<Notes>() {
        n.sources.inflight.insert(c.serial, c);
    }
}
pub(crate) use sources::disconnected;
pub fn drain_commands(world: &mut World) -> Vec<NoteCommand> {
    world
        .resource_mut::<Notes>()
        .map(|n| std::mem::take(&mut n.queue))
        .unwrap_or_default()
}
fn version(opaque: Option<String>, hash: String) -> Option<String> {
    opaque
        .filter(|s| !s.is_empty())
        .or_else(|| (!hash.is_empty()).then_some(hash))
}
pub async fn execute(client: &MedousaClient, c: NoteCommand) -> NoteUpdate {
    let result = execute_operation(client, &c).await;
    NoteUpdate { command: c, result }
}
async fn execute_operation(client: &MedousaClient, c: &NoteCommand) -> Result<Response, String> {
    if matches!(c.operation, Operation::LinkRoots) {
        return client
            .vault()
            .list_roots()
            .await
            .map(Response::LinkRoots)
            .map_err(|e| e.to_string());
    }
    if let Operation::Catalog(query) = &c.operation {
        return sources::catalog(client, query).await.map(Response::Catalog);
    }
    let root = c.target.as_ref().and_then(|t| t.root.as_deref());
    if let Operation::Manage(command) = &c.operation {
        return management::execute_target(client, command, root)
            .await
            .map(Response::Managed);
    }
    let root_path = match root {
        Some(root) => Some(sources::active_path(client, root).await?),
        None => None,
    };
    if let (Some(expected), Operation::Save { token, .. }) = (&root_path, &c.operation) {
        if !sources::version_matches(Some(token), expected) {
            return Err("Missing owner-qualified note version; reload before saving".into());
        }
    }
    let result = match &c.operation {
        Operation::Manage(_) | Operation::Catalog(_) | Operation::LinkRoots => unreachable!(),
        Operation::List { cursor, generation } => client
            .vault()
            .list_notes(&VaultNotesQuery {
                limit: Some(100),
                cursor: cursor.clone(),
                generation: *generation,
                ..Default::default()
            })
            .await
            .map(Response::List),
        Operation::Find(query) => client
            .vault()
            .search(&VaultSearchQuery {
                root_id: root.map(str::to_owned),
                q: Some(query.clone()),
                limit: Some(24),
                ..Default::default()
            })
            .await
            .map(Response::Found),
        Operation::Load(path) => client
            .vault()
            .get_note(&sources::path(path))
            .await
            .map(Response::Loaded),
        Operation::Save {
            path,
            content,
            token,
        } => client
            .vault()
            .update_note(
                &sources::path(path),
                content,
                &VaultPutQuery {
                    auto_workshop_tags: Some(false),
                    ..Default::default()
                },
                Some(token),
            )
            .await
            .map(Response::Saved),
    }
    .map_err(|e| e.to_string())?;
    if let Some(expected) = &root_path {
        // Reads must not attach a result after an active-root change. Rooted
        // search responses are verified as well; no active-root fallback.
        if let (Operation::Load(key), Response::Loaded(r)) = (&c.operation, &result) {
            if !sources::version_matches(r.note_version.as_deref(), expected)
                || r.note.path != sources::path(key)
            {
                return Err("Daemon did not confirm the requested vault and note".into());
            }
        }
        if let (Operation::Save { path, .. }, Response::Saved(r)) = (&c.operation, &result) {
            if r.note.path != sources::path(path)
                || r.created
                || !sources::version_matches(r.note_version.as_deref(), expected)
            {
                return Err("Daemon did not confirm the requested note update".into());
            }
        }
    }
    Ok(result)
}
fn saved(n: &mut Notes, path: &str, sent: &str, r: VaultWriteResponse) {
    // MarkSaved overwrites content. Capture the live buffer first, then restore
    // any edits made while the request was in flight against the new baseline.
    let live = n.core.get(path).map(|b| b.content.clone());
    let canonical = r.content.unwrap_or_else(|| sent.into());
    let _ = n.core.dispatch(VaultBufferCommand::MarkSaved {
        path: path.into(),
        content: canonical,
        content_hash: version(r.note_version, r.note.content_hash),
        title: Some(r.note.title),
    });
    if let Some(live) = live.filter(|live| live != sent) {
        let _ = n.core.dispatch(VaultBufferCommand::ApplyEdit {
            path: path.into(),
            content: live,
            title: None,
        });
    }
}
pub fn apply(world: &mut World, u: NoteUpdate) {
    sources::sync(world);
    apply_inner(world, u, false);
}
fn apply_inner(world: &mut World, u: NoteUpdate, disconnected: bool) {
    let Some(resource) = world.resource_mut::<Notes>() else {
        return;
    };
    let mut n = std::mem::take(resource);
    capture(world, &mut n);
    capture_rich(world, &mut n);
    let NoteUpdate { command: c, result } = u;
    let issued = n.sources.inflight.remove(&c.serial).is_some();
    if !disconnected && c.target.is_some() && !issued {
        *world.resource_mut::<Notes>().unwrap() = n;
        return;
    }
    if !disconnected
        && c.target
            .as_ref()
            .is_some_and(|t| t.route.is_none() || n.sources.route(&t.owner) != t.route)
    {
        *world.resource_mut::<Notes>().unwrap() = n;
        return;
    }
    if matches!(c.operation, Operation::LinkRoots) {
        let link = n.pending_link.take_if(|link| link.serial == c.serial);
        *world.resource_mut::<Notes>().unwrap() = n;
        if let Some(link) = link
            && crate::surfaces::effective(world) == crate::surfaces::SurfaceId::Notes
        {
            let target = c.target.as_ref().unwrap();
            let resolved = match result {
                _ if disconnected => Err(LINK_UNAVAILABLE),
                Ok(Response::LinkRoots(roots)) => resolve_link(&link, &target.owner, roots),
                _ => Err("Couldn't load vaults from this link's workshop."),
            };
            match resolved {
                Ok(key) => {
                    if !open_path_retained(world, key, link.heading) {
                        link.origin.notice(world, LINK_BLOCKED);
                    }
                    tick(world);
                }
                Err(message) => link.origin.notice(world, message),
            }
        }
        return;
    }
    if let Operation::Catalog(query) = &c.operation {
        sources::apply_catalog(&mut n, &c, query, result);
        *world.resource_mut::<Notes>().unwrap() = n;
        tick(world);
        return;
    }
    if let Operation::Manage(command) = &c.operation {
        let identity = matches!(command, management::Command::Identity)
            && n.management.pending == Some(c.serial);
        management::apply(world, &mut n, c.serial, command, result);
        if identity {
            n.initializing = false;
            // Invalid/failed identity must not replay navigation against an unknown vault.
            n.pending_navigation = None;
            if n.core.workshop_scope_id() == "connected-workshop" {
                n.pending_create = None;
            }
            if n.selected.is_none() {
                n.pending_heading = None;
            }
        }
        n.redraw = true;
        *world.resource_mut::<Notes>().unwrap() = n;
        tick(world);
        return;
    }
    let valid = match &c.operation {
        Operation::Manage(_) | Operation::Catalog(_) | Operation::LinkRoots => false,
        Operation::List { .. } => n.list_pending == Some(c.serial),
        Operation::Find(_) => n.finding.as_ref().is_some_and(|f| f.0 == c.serial),
        Operation::Load(path) => n.loads.get(path) == Some(&c.serial),
        Operation::Save { path, .. } => n.saves.get(path) == Some(&c.serial),
    };
    if !valid {
        *world.resource_mut::<Notes>().unwrap() = n;
        return;
    }
    match c.operation {
        Operation::Manage(_) | Operation::Catalog(_) | Operation::LinkRoots => unreachable!(),
        Operation::List { cursor, .. } => {
            n.list_pending = None;
            match result {
                Ok(Response::List(r)) => {
                    if r.reset_required {
                        n.list.clear();
                        n.cursor = None;
                        n.generation = None;
                        n.list_error =
                            "Vault changed during pagination. Refresh to restart the listing."
                                .into();
                    } else {
                        if cursor.is_none() {
                            n.list.clear();
                        }
                        for item in r.notes {
                            if let Some(old) = n.list.iter_mut().find(|i| i.path == item.path) {
                                *old = item;
                            } else {
                                n.list.push(item);
                            }
                        }
                        n.cursor = r.next_cursor;
                        n.generation = r.vault_generation;
                        n.truncated = r.truncated;
                    }
                }
                Err(e) => n.list_error = format!("Could not list notes: {e}"),
                _ => {}
            }
        }
        Operation::Find(query) => {
            n.finding = None;
            let hits = match result {
                Ok(Response::Found(r)) => r.hits,
                _ => vec![],
            };
            let hits = if let Some(t) = c.target.as_ref() {
                let v = Vault {
                    owner: t.owner.clone(),
                    root: t.root.clone().unwrap_or_default(),
                };
                hits.into_iter()
                    .filter_map(|mut h| {
                        if !management::valid_path(&h.note.path) {
                            return None;
                        }
                        h.note.path = v.key(&h.note.path);
                        Some(h)
                    })
                    .collect()
            } else {
                hits
            };
            n.found = Some((query, hits));
        }
        Operation::Load(path) => {
            n.loads.remove(&path);
            match result {
                Ok(Response::Loaded(r)) => {
                    let token = version(r.note_version.clone(), r.note.content_hash.clone());
                    if n.core.get(&path).is_some() {
                        if let Some(local) =
                            n.core.get(&path).cloned().filter(|b| {
                                b.dirty && !b.conflict && b.baseline_content == r.content
                            })
                        {
                            let _ = n.core.dispatch(VaultBufferCommand::SeedBuffer {
                                buffer: NoteBufferFact {
                                    content_hash: token,
                                    title: r.note.title.clone(),
                                    ..local
                                },
                            });
                        } else {
                            let _ = n.core.dispatch(VaultBufferCommand::ReconcileFromDisk {
                                path: path.clone(),
                                content: r.content.clone(),
                                content_hash: token,
                                title: Some(r.note.title.clone()),
                            });
                        }
                        if n.core.get(&path).is_some_and(|b| b.conflict) {
                            n.remote.insert(path.clone(), r);
                        } else {
                            n.remote.remove(&path);
                            n.uncertain.remove(&path);
                        }
                    } else {
                        let _ = n.core.dispatch(VaultBufferCommand::SeedBuffer {
                            buffer: NoteBufferFact {
                                path: path.clone(),
                                content: r.content.clone(),
                                baseline_content: r.content,
                                content_hash: token,
                                title: r.note.title,
                                dirty: false,
                                content_revision: 0,
                                conflict: false,
                            },
                        });
                        if world.resource::<SourceDocuments>().is_none() {
                            world.insert_resource(SourceDocuments::default());
                        }
                        let document = world
                            .resource_mut::<SourceDocuments>()
                            .unwrap()
                            .open(n.core.get(&path).map_or("", |b| b.content.as_str()));
                        let parent = n.editors.expect("notes mounted");
                        if n.views.is_empty() {
                            for child in children_of(world, parent) {
                                despawn(world, child);
                            }
                        }
                        let root = column(world, parent, Size::Fill, Size::Fill);
                        let handle = EditorSurface::mount(
                            world,
                            root,
                            UiId(next()),
                            EditorSurfaceProps::new(
                                document,
                                format!("Edit note {}", sources::path(&path)),
                            ),
                        )
                        .expect("notes source document");
                        world.insert(
                            handle.root,
                            Layout {
                                width: Size::Fill,
                                height: Size::Fill,
                                ..Layout::row()
                            },
                        );
                        world.insert(
                            handle.editor,
                            UiStyle {
                                background: Some(rndr_ui::UiColor::Explicit(Color::TRANSPARENT)),
                                foreground: Some(visual::text().into()),
                                typography: Some(rndr_ui::Typography::Code),
                                ..Default::default()
                            },
                        );
                        world.insert(handle.editor, ResolvedColor);
                        // UiStyle owns the background across appearance changes.
                        visual::transparent_plane(world, handle.root);
                        let preview = markdown_view(
                            world,
                            document_body(&n.core.get(&path).unwrap().content),
                        );
                        set_parent(world, preview, root);
                        world.insert(preview, visual::ReadingDocument);
                        world.insert(
                            preview,
                            UiStyle {
                                typography: Some(Typography::Reading),
                                ..Default::default()
                            },
                        );
                        world.get_mut::<Layout>(preview).unwrap().padding = 16.;
                        world
                            .get_mut::<MarkdownView>(preview)
                            .unwrap()
                            .set_follow(false);
                        if world.resource::<MarkdownDocuments>().is_none() {
                            world.insert_resource(MarkdownDocuments::default());
                        }
                        let rich_document = world
                            .resource_mut::<MarkdownDocuments>()
                            .unwrap()
                            .open(document_body(&n.core.get(&path).unwrap().content));
                        let rich = MarkdownSurface::mount(
                            world,
                            root,
                            UiId(next()),
                            MarkdownSurfaceProps::new(
                                rich_document,
                                format!("Write note {}", sources::path(&path)),
                            ),
                        )
                        .expect("notes shared rich document");
                        n.tab_order.push(path.clone());
                        n.views.insert(
                            path.clone(),
                            View {
                                root,
                                document,
                                captured_revision: None,
                                handle,
                                preview,
                                rich_document,
                                rich,
                                rich_revision: 0,
                                tab: next(),
                                find: None,
                                find_open: false,
                            },
                        );
                    }
                    sync_document(world, &n, &path);
                }
                Err(e) => {
                    n.errors.insert(
                        path,
                        format!("Could not load note: {e}. Your edits are unchanged."),
                    );
                }
                _ => {}
            }
        }
        Operation::Save { path, content, .. } => {
            n.saves.remove(&path);
            match result {
                Ok(Response::Saved(r)) => {
                    saved(&mut n, &path, &content, r);
                    sync_document(world, &n, &path);
                    n.errors.remove(&path);
                    n.remote.remove(&path);
                }
                Err(e) => {
                    n.uncertain.insert(path.clone());
                    n.errors.insert(path,format!("Save not confirmed: {e}. Your edits are preserved. Check latest before another save; no automatic retry."));
                }
                _ => {}
            }
        }
    }
    n.redraw = true;
    *world.resource_mut::<Notes>().unwrap() = n;
    tick(world);
}

#[cfg(test)]
#[path = "notes_tests.rs"]
mod tests;

#[cfg(test)]
mod workspace_open_tests {
    use super::*;
    #[test]
    fn workspace_open_exact_note_without_navigation() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        let before = crate::surfaces::active(w);
        // Bypass the asynchronous identity handshake for this loader unit test.
        let n = w.resource_mut::<Notes>().unwrap();
        n.initializing = false;
        n.management.pending = None;
        assert!(workspace_open(w, "folder/exact.md"));
        assert_eq!(crate::surfaces::active(w), before);
        let n = w.resource::<Notes>().unwrap();
        assert_eq!(n.selected.as_deref(), Some("folder/exact.md"));
        assert!(
            n.queue
                .iter()
                .any(|c| matches!(&c.operation, Operation::Load(p) if p == "folder/exact.md"))
        );
        assert!(!workspace_open(w, ""));
    }
}
