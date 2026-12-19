//! Native vault operations. Forms live outside the rebuilt note list so typing
//! never destroys a prompt. Mutations are explicit, single-flight, and not retried.
use super::*;
use medousa_sdk::operations as ops;
use medousa_types::{
    VaultAddRootRequest, VaultRootsResponse, VaultSearchResponse, VaultSetActiveRootRequest,
    VaultTrashListResponse, VaultWriteRequest,
};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub(super) enum Command {
    Identity,
    Move {
        root: String,
        from: String,
        to: String,
    },
    Create(String),
    Delete(String),
    Search(String),
    /// The vault to list, when several workshops are open.
    Trash(Option<Vault>),
    Restore(String),
    Roots,
    Switch(String),
    AddRoot {
        label: String,
        path: String,
    },
}
#[derive(Clone)]
pub(super) enum Action {
    Move(String),
    SubmitMove(String),
    /// A new note, starting in this folder (a path, or a folder row's key).
    New(String),
    Create,
    CreateIn(Vault),
    Delete(String),
    ConfirmDelete(String),
    Search,
    Trash,
    TrashOf(Vault),
    Restore(String),
    Roots,
    Switch(String),
    AddRoot,
    SubmitRoot,
    Close,
    CloseNote(String),
}
#[derive(Default)]
pub(super) struct Management {
    panel: Option<Entity>,
    pub(super) input: Option<Entity>,
    search_form: bool,
    second: Option<Entity>,
    pub pending: Option<u64>,
    pub actions: HashMap<u64, super::Action>,
}
impl Management {
    pub fn new(panel: Entity) -> Self {
        Self {
            panel: Some(panel),
            ..Default::default()
        }
    }
}
fn control(w: &mut World, p: Entity, n: &mut Notes, label: &str, a: Action, enabled: bool) {
    let id = next();
    visual::document_action(w, p, id, label, enabled);
    n.management.actions.insert(id, super::Action::Manage(a));
}
fn prompt(w: &mut World, p: Entity, name: &str) -> Entity {
    let e = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(34.),
            ..Layout::row()
        },
        Label::new(""),
        Focusable,
        Prompt {
            submit_on_enter: false,
            ..Prompt::new()
        },
        Placeholder::new(name),
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    ));
    set_parent(w, e, p);
    visual::plane(w, e, visual::rail());
    e
}
/// Start a path for the person to finish, with the keyboard already in it.
fn prefill(w: &mut World, input: Entity, path: &str) {
    w.get_mut::<Label>(input).unwrap().text = path.into();
    request_focus(w, input);
}
fn panel(w: &mut World, n: &mut Notes, title: &str) -> Option<Entity> {
    let p = n.management.panel?;
    // Release focus before removing a focused form control.
    if let Some(f) = w.resource_mut::<Focus>() {
        f.entity = None;
    }
    for e in children_of(w, p) {
        despawn(w, e);
    }
    w.remove::<Hidden>(p);
    n.management.actions.clear();
    n.management.search_form = false;
    n.management.input = None;
    n.management.second = None;
    caption(w, p, title);
    control(
        w,
        p,
        n,
        "Close",
        Action::Close,
        n.management.pending.is_none(),
    );
    Some(p)
}
fn message(w: &mut World, n: &mut Notes, text: &str) {
    let _ = panel(w, n, text);
}
fn text_input(w: &World, e: Option<Entity>) -> String {
    e.and_then(|e| w.get::<Label>(e))
        .map(|l| l.text.trim().to_owned())
        .unwrap_or_default()
}
pub(super) fn initialize(n: &mut Notes) {
    enqueue(n, Command::Identity);
}
fn enqueue(n: &mut Notes, command: Command) {
    if n.management.pending.is_none() {
        let target = if n.sources.enabled {
            let target = match &command {
                Command::Move { from: key, .. }
                | Command::Create(key)
                | Command::Delete(key)
                | Command::Restore(key) => n.note_target(key),
                Command::Trash(Some(v)) => Some(n.sources.target(&v.owner, Some(v.root.clone()))),
                _ => None,
            };
            let Some(target) = target else {
                return;
            };
            Some(target)
        } else {
            None
        };
        n.management.pending = Some(n.enqueue_target(Operation::Manage(command), target));
        n.redraw = true;
    }
}
pub(super) fn idle(n: &Notes) -> bool {
    n.management.pending.is_none()
        && n.loads.is_empty()
        && n.saves.is_empty()
        && n.list_pending.is_none()
}
/// Show a confirmed change, then read the workshop's own list.
fn settle(n: &mut Notes, removed: Option<&str>, added: Option<(&str, &medousa_types::VaultNote)>) {
    if !n.sources.enabled {
        n.list_page(false);
        return;
    }
    let added = added.and_then(|(key, note)| {
        let (vault, path) = sources::reference(key)?;
        Some((
            vault,
            VaultNoteSummary {
                path,
                title: note.title.clone(),
                modified_at_utc: note.modified_at_utc,
                kind: note.kind.clone(),
                tags: note.tags.clone(),
            },
        ))
    });
    n.sources
        .changed(removed, added.as_ref().map(|(v, s)| (v, s.clone())));
    n.redraw = true;
}
/// Nothing typed here would be lost; true of a note that isn't open.
pub(super) fn clean(n: &Notes, path: &str) -> bool {
    n.core.get(path).is_none_or(|b| !b.dirty && !b.conflict)
        && !n.uncertain.contains(path)
        && !n.remote.contains_key(path)
}
pub(super) fn forget(w: &mut World, n: &mut Notes, path: &str) {
    n.tab_order.retain(|p| p != path);
    if let Some(v) = n.views.remove(path) {
        // All three retained views belong to this wrapper (possibly parked by Workspace).
        despawn(w, v.root);
        if let Some(bar) = v.find {
            despawn(w, bar.root);
        }
        // Its views are gone; give back the text, undo history and rich
        // session too, or every note ever opened stays in memory.
        if let Some(docs) = w.resource_mut::<SourceDocuments>() {
            docs.close(v.document);
        }
        if let Some(docs) = w.resource_mut::<MarkdownDocuments>() {
            docs.close(v.rich_document);
        }
    }
    let _ = n
        .core
        .dispatch(VaultBufferCommand::DisposeBuffer { path: path.into() });
    n.errors.remove(path);
    n.remote.remove(path);
    n.uncertain.remove(path);
    if n.selected.as_deref() == Some(path) {
        n.selected = n.tab_order.first().cloned();
    }
}
/// Whether the owning workshop can do this while several are open.
fn supported(n: &Notes, a: &Action) -> bool {
    match a {
        Action::Move(_)
        | Action::SubmitMove(_)
        | Action::Close
        | Action::CloseNote(_)
        | Action::New(_) => true,
        Action::CreateIn(v) | Action::TrashOf(v) => n.sources.supports_active_api(v),
        Action::Delete(key) | Action::ConfirmDelete(key) | Action::Restore(key) => {
            sources::reference(key).is_some() && n.readable(key)
        }
        _ => false,
    }
}
/// The form for a new note: where it goes and, with several vaults to choose
/// from, a button for each.
fn new_form(w: &mut World, n: &mut Notes, folder: &str, path: &str) {
    if !n.sources.enabled {
        if let Some(p) = panel(w, n, "New Markdown note · path on workshop") {
            let input = prompt(w, p, "Folder/name.md");
            prefill(w, input, path);
            n.management.input = Some(input);
            control(w, p, n, "Create note", Action::Create, true);
        }
        return;
    }
    let vaults = match sources::folder_vault(folder) {
        Some(v) => vec![v],
        None => n.sources.writable(),
    };
    if !vaults.iter().any(|v| n.sources.supports_active_api(v)) {
        message(
            w,
            n,
            "New notes go in a workshop's active vault, and none is available here. Show all vaults or connect a workshop.",
        );
        return;
    }
    let title = match vaults.as_slice() {
        [one] => format!("New note in {}", n.sources.label(one)),
        _ => "New note · choose its vault".into(),
    };
    if let Some(p) = panel(w, n, &title) {
        let input = prompt(w, p, "Folder/name.md");
        prefill(w, input, path);
        n.management.input = Some(input);
        let single = vaults.len() == 1;
        for vault in vaults {
            let label = if single {
                "Create note".into()
            } else {
                format!("Create in {}", n.sources.label(&vault))
            };
            control(w, p, n, &label, Action::CreateIn(vault), true);
        }
    }
}
pub(super) fn action(w: &mut World, n: &mut Notes, a: Action) {
    if !can_deactivate_views(w, n) || !idle(n) {
        return;
    }
    if n.sources.enabled && !supported(n, &a) {
        message(
            w,
            n,
            "This workshop can only do that in its active vault, and this isn't it.",
        );
        return;
    }
    match a {
        Action::Move(path) => {
            if clean(n, &path) {
                let location = sources::path(&path);
                let context = n.context(&path);
                if let Some(p) = panel(w, n, &format!("Rename or move {location} · {context}")) {
                    let input = prompt(w, p, "New folder/name.md");
                    prefill(w, input, &location);
                    n.management.input = Some(input);
                    control(w, p, n, "Move note", Action::SubmitMove(path), true);
                }
            }
        }
        Action::SubmitMove(from) => {
            let to = text_input(w, n.management.input);
            if !clean(n, &from) || !valid_path(&to) || sources::path(&from) == to {
                return;
            }
            let (root, to) = if let Some((vault, _)) = sources::reference(&from) {
                (vault.root.clone(), vault.key(&to))
            } else {
                (n.core.workshop_scope_id().to_owned(), to)
            };
            if root == "connected-workshop" {
                message(
                    w,
                    n,
                    "Vault identity unavailable. Reopen Notes before moving.",
                );
                return;
            }
            enqueue(n, Command::Move { root, from, to });
        }
        Action::Close => {
            if let Some(p) = n.management.panel {
                w.insert(p, Hidden);
            }
            n.management.actions.clear();
        }
        Action::New(folder) => {
            let mut path = sources::folder_path(&folder);
            if !path.is_empty() && !path.ends_with('/') {
                path.push('/');
            }
            new_form(w, n, &folder, &path);
        }
        Action::Create | Action::CreateIn(_) => {
            let path = text_input(w, n.management.input);
            if !valid_path(&path) {
                message(
                    w,
                    n,
                    "Use a relative .md path without empty, . or .. segments.",
                );
                return;
            }
            let path = match a {
                Action::CreateIn(vault) => vault.key(&path),
                _ => path,
            };
            enqueue(n, Command::Create(path));
        }
        Action::Delete(path) => {
            if clean(n, &path) {
                if let Some(p) = panel(
                    w,
                    n,
                    &format!("Move {} to workshop trash?", sources::path(&path)),
                ) {
                    control(
                        w,
                        p,
                        n,
                        "Confirm move to trash",
                        Action::ConfirmDelete(path),
                        true,
                    );
                }
            }
        }
        Action::ConfirmDelete(path) => {
            if clean(n, &path) {
                enqueue(n, Command::Delete(path));
            }
        }
        Action::CloseNote(path) => {
            if clean(n, &path) {
                forget(w, n, &path);
            }
        }
        Action::Search => {
            // Search is explicit, never triggered by every keystroke.
            let query = text_input(w, n.management.input);
            let is_search = n.management.search_form;
            if is_search && !query.is_empty() {
                enqueue(n, Command::Search(query));
            } else if let Some(p) = panel(w, n, "Search the workshop vault") {
                n.management.search_form = true;
                n.management.input = Some(prompt(w, p, "Search note contents and titles"));
                control(w, p, n, "Search", Action::Search, true);
            }
        }
        Action::Trash => enqueue(n, Command::Trash(None)),
        Action::TrashOf(vault) => enqueue(n, Command::Trash(Some(vault))),
        Action::Restore(path) => enqueue(n, Command::Restore(path)),
        Action::Roots => enqueue(n, Command::Roots),
        Action::Switch(id) => {
            // Root APIs address the active daemon root. Never rebind an open
            // document's relative path to another vault, even if it is clean.
            if n.views.is_empty() {
                enqueue(n, Command::Switch(id));
            } else {
                message(
                    w,
                    n,
                    "Save and close all notes before switching vaults. Drafts are never rebound to another vault.",
                );
            }
        }
        Action::AddRoot => {
            if let Some(p) = panel(w, n, "Link an existing folder on the workshop") {
                n.management.input = Some(prompt(w, p, "Vault label"));
                n.management.second = Some(prompt(w, p, "Absolute directory path on workshop"));
                control(w, p, n, "Link vault", Action::SubmitRoot, true);
            }
        }
        Action::SubmitRoot => {
            let label = text_input(w, n.management.input);
            let path = text_input(w, n.management.second);
            if label.is_empty() || path.is_empty() {
                return;
            }
            enqueue(n, Command::AddRoot { label, path });
        }
    }
    n.redraw = true;
}
/// Where a note called `title` goes, in the folders it names if any.
pub(super) fn path_for(title: &str) -> Option<String> {
    let path = format!("{}.md", title.trim().trim_end_matches(".md").trim_end());
    valid_path(&path).then_some(path)
}
/// Start the note asked for elsewhere, once nothing else is being asked of
/// the vault.
pub(super) fn create_pending(w: &mut World, n: &mut Notes) {
    if n.sources.enabled {
        // Wait for every workshop to say which vaults it has, so the note
        // isn't put in the first one that happens to answer.
        if !idle(n)
            || n.sources.pending()
            || n.sources.writable().is_empty() && n.sources.inventory.iter().any(|s| s.connecting)
        {
            return;
        }
        let Some(title) = n.pending_create.take() else {
            return;
        };
        match (n.sources.writable().as_slice(), path_for(&title)) {
            ([only], Some(path)) => enqueue(n, Command::Create(only.key(&path))),
            (_, path) => new_form(w, n, "", &path.unwrap_or(title)),
        }
    } else if n.management.pending.is_none()
        && let Some(path) = n.pending_create.take()
    {
        enqueue(n, Command::Create(path));
    }
}
pub(super) fn valid_path(path: &str) -> bool {
    path.ends_with(".md")
        && !path.contains(['\\', '\0', ':'])
        && path
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}
pub(super) async fn execute_target(
    client: &MedousaClient,
    c: &Command,
    target_root: Option<&str>,
) -> Result<Value, String> {
    if let Some(root) = target_root {
        match c {
            Command::Move {
                root: requested,
                from,
                to,
            } if requested == root
                && matches!((sources::reference(from), sources::reference(to)), (Some((a, _)), Some((b, _))) if a == b && a.root == root) =>
                {}
            Command::Create(key) | Command::Delete(key) | Command::Restore(key)
                if sources::reference(key).is_some_and(|(v, _)| v.root == root) =>
            {
                return in_active_root(client, c, root).await;
            }
            Command::Trash(Some(v)) if v.root == root => {
                return in_active_root(client, c, root).await;
            }
            _ => return Err("This workshop can't manage this vault yet.".into()),
        }
    }
    execute(client, c).await
}
/// These routes name no vault, so make sure the workshop's active one is the
/// one meant, before asking and again before believing the answer.
async fn in_active_root(client: &MedousaClient, c: &Command, root: &str) -> Result<Value, String> {
    let expected = sources::active_path(client, root).await?;
    let value = execute(client, c).await?;
    let confirmed = match c {
        Command::Create(_) => sources::version_matches(value["note_version"].as_str(), &expected),
        _ => sources::active_path(client, root).await? == expected,
    };
    if !confirmed {
        return Err("The workshop changed its active vault meanwhile".into());
    }
    Ok(value)
}
pub(super) async fn execute(client: &MedousaClient, c: &Command) -> Result<Value, String> {
    async fn run(client: &MedousaClient, c: &Command) -> Result<Value, medousa_sdk::SdkError> {
        let http = client.http();
        match c {
            Command::Create(key) => {
                let path = sources::path(key);
                let name = path.rsplit('/').next().unwrap_or(&path);
                client
                    .vault()
                    .create_note(&VaultWriteRequest {
                        content: format!("# {}\n", name.trim_end_matches(".md")),
                        path: Some(path.clone().into_owned()),
                        auto_workshop_tags: false,
                        ..Default::default()
                    })
                    .await
                    .and_then(|v| {
                        serde_json::to_value(v)
                            .map_err(|e| medousa_sdk::SdkError::Serde(e.to_string()))
                    })
            }
            Command::Delete(key) => client
                .vault()
                .delete_note(&sources::path(key))
                .await
                .and_then(|v| {
                    serde_json::to_value(v).map_err(|e| medousa_sdk::SdkError::Serde(e.to_string()))
                }),
            Command::Search(q) => {
                http.get_query(
                    ops::VAULT_SEARCH_GET.path,
                    &[("q", q.clone()), ("limit", "100".into())],
                )
                .await
            }
            Command::Trash(_) => {
                http.get_query(ops::VAULT_TRASH_GET.path, &[("limit", "100".into())])
                    .await
            }
            Command::Restore(path) => {
                http.post(
                    ops::VAULT_TRASH_RESTORE_POST.path,
                    &json!({"path": sources::path(path)}),
                )
                .await
            }
            Command::Identity | Command::Roots => http.get(ops::VAULT_ROOTS_GET.path).await,
            Command::Move { root, from, to } => client
                .vault()
                .move_note(&medousa_types::VaultMoveRequest {
                    root_id: root.clone(),
                    from_path: sources::path(from).into_owned(),
                    to_path: sources::path(to).into_owned(),
                })
                .await
                .and_then(|v| {
                    serde_json::to_value(v).map_err(|e| medousa_sdk::SdkError::Serde(e.to_string()))
                }),
            Command::Switch(id) => client
                .vault()
                .set_active_root(&VaultSetActiveRootRequest {
                    root_id: id.clone(),
                })
                .await
                .and_then(|v| {
                    serde_json::to_value(v).map_err(|e| medousa_sdk::SdkError::Serde(e.to_string()))
                }),
            Command::AddRoot { label, path } => client
                .vault()
                .add_root(&VaultAddRootRequest {
                    label: label.clone(),
                    path: path.clone(),
                    id: None,
                })
                .await
                .and_then(|v| {
                    serde_json::to_value(v).map_err(|e| medousa_sdk::SdkError::Serde(e.to_string()))
                }),
        }
    }
    run(client, c).await.map_err(|e| e.to_string())
}
pub(super) fn apply(
    w: &mut World,
    n: &mut Notes,
    serial: u64,
    c: &Command,
    result: Result<Response, String>,
) {
    if n.management.pending != Some(serial) {
        return;
    }
    n.management.pending = None;
    let value = match result {
        Ok(Response::Managed(v)) => v,
        Err(e) => {
            message(
                w,
                n,
                &format!(
                    "Operation not confirmed: {e}. No automatic retry. Refresh to check workshop state."
                ),
            );
            return;
        }
        _ => {
            message(w, n, "Unexpected vault response; no automatic retry.");
            return;
        }
    };
    match c {
        Command::Identity => match serde_json::from_value::<VaultRootsResponse>(value) {
            Ok(r) if n.views.is_empty() => {
                n.roots = r.roots;
                n.core = VaultBufferCore::new(r.active_root_id);
                n.list_page(false);
                if let Some(path) = n.pending_navigation.take() {
                    open_note(w, n, path);
                }
            }
            _ => message(
                w,
                n,
                "Vault identity could not be confirmed. Reopen Notes to retry.",
            ),
        },
        Command::Move { from, to, .. } => match serde_json::from_value::<VaultWriteResponse>(value)
        {
            Ok(r) if r.note.path == sources::path(to) && !r.created => {
                let open = n.views.contains_key(from) || n.selected.as_ref() == Some(from);
                if clean(n, from) {
                    forget(w, n, from);
                } else {
                    n.uncertain.insert(from.clone());
                    n.errors.insert(from.clone(), format!("Note moved to {to}. This newer local draft is retained at the old path; copy it before closing."));
                }
                message(
                    w,
                    n,
                    "Note moved on the workshop. Links and vault identity preserved.",
                );
                // Renaming from the list leaves what you're reading alone.
                if open {
                    n.source = true;
                    n.live = false;
                    open_note(w, n, to.clone());
                }
                settle(n, Some(from), Some((to, &r.note)));
            }
            _ => message(
                w,
                n,
                "Move not confirmed. Refresh vault contents before another attempt.",
            ),
        },
        Command::Create(key) => match serde_json::from_value::<VaultWriteResponse>(value) {
            Ok(r) if r.created && (!n.sources.enabled || r.note.path == sources::path(key)) => {
                message(w, n, "Note created on workshop.");
                n.source = true;
                n.live = false;
                let opened = if n.sources.enabled {
                    key.clone()
                } else {
                    r.note.path.clone()
                };
                settle(n, None, Some((key, &r.note)));
                open_note(w, n, opened);
            }
            _ => message(
                w,
                n,
                "Create response did not confirm creation. Refresh before retrying.",
            ),
        },
        Command::Delete(path) => {
            if value["deleted"].as_bool() == Some(true)
                && value["path"].as_str() == Some(&*sources::path(path))
            {
                // Keep any draft typed after confirmation in its retained view.
                if clean(n, path) {
                    forget(w, n, path);
                }
                message(w, n, "Moved to trash. Restore is available in Trash.");
                settle(n, Some(path), None);
            } else {
                message(
                    w,
                    n,
                    "Deletion not confirmed. Refresh before another attempt.",
                );
            }
        }
        Command::Restore(_) => {
            if value["restored"].as_bool() == Some(true) {
                message(w, n, "Restored on workshop.");
                settle(n, None, None);
            } else {
                message(
                    w,
                    n,
                    "Restore not confirmed. Refresh Trash before retrying.",
                );
            }
        }
        Command::Search(_) => match serde_json::from_value::<VaultSearchResponse>(value) {
            Ok(r) => {
                if let Some(p) = panel(
                    w,
                    n,
                    if r.indexing == Some(true) {
                        "Search index warming · results may be incomplete"
                    } else {
                        "Search results · at most 100"
                    },
                ) {
                    for hit in r.hits {
                        let id = next();
                        visual::document_action(w, p, id, &hit.note.path, true);
                        n.management
                            .actions
                            .insert(id, super::Action::Open(hit.note.path));
                        if let Some(s) = hit.snippet {
                            caption(w, p, &s.chars().take(180).collect::<String>());
                        }
                    }
                }
            }
            Err(e) => message(w, n, &format!("Invalid search response: {e}")),
        },
        Command::Trash(vault) => match serde_json::from_value::<VaultTrashListResponse>(value) {
            Ok(r) => {
                let title = match vault {
                    Some(v) => format!("Trash · {} · latest 100", n.sources.label(v)),
                    None => "Workshop trash · latest 100".into(),
                };
                if let Some(p) = panel(w, n, &title) {
                    if r.entries.is_empty() {
                        caption(w, p, "Trash is empty.");
                    }
                    for entry in r.entries {
                        let key = match vault {
                            Some(v) => v.key(&entry.path),
                            None => entry.path.clone(),
                        };
                        control(
                            w,
                            p,
                            n,
                            &format!("Restore {}", entry.path),
                            Action::Restore(key),
                            true,
                        );
                    }
                }
            }
            Err(e) => message(w, n, &format!("Invalid trash response: {e}")),
        },
        Command::Roots | Command::Switch(_) | Command::AddRoot { .. } => {
            match serde_json::from_value::<VaultRootsResponse>(value) {
                Ok(r) => {
                    n.roots = r.roots.clone();
                    if matches!(c, Command::Switch(_)) {
                        n.group = None;
                        n.searching = false;
                        n.core = VaultBufferCore::new(r.active_root_id.clone());
                        n.list.clear();
                        n.tree_ids.clear();
                        n.recent.clear();
                        n.filter.clear();
                        if let Some(label) = n.search.and_then(|e| w.get_mut::<Label>(e)) {
                            label.text.clear();
                        }
                        n.tree_paths.clear();
                        n.expanded.clear();
                        n.cursor = None;
                        n.generation = None;
                        n.list_page(false);
                        if let Some(p) = n.management.panel {
                            w.insert(p, Hidden);
                        }
                        return;
                    }
                    if let Some(p) = panel(w, n, "Vault directories on the workshop") {
                        for root in r.roots {
                            control(
                                w,
                                p,
                                n,
                                &format!("{}{}", if root.active { "✓ " } else { "" }, root.label),
                                Action::Switch(root.id),
                                !root.active,
                            );
                            caption(w, p, &root.path);
                        }
                        control(
                            w,
                            p,
                            n,
                            "Link existing workshop directory",
                            Action::AddRoot,
                            true,
                        );
                    }
                }
                Err(e) => message(w, n, &format!("Invalid roots response: {e}")),
            }
        }
    }
}
