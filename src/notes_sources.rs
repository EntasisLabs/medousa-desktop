//! Browse inventory and wire routing are independent of retained editor state.
use super::*;
use crate::workshops::BrowseSource;
use medousa_types::{VaultRootView, VaultRootsResponse};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) struct Vault {
    pub owner: String,
    pub root: String,
}

// VaultBufferCore and Workspace both accept string keys. Keep the encoding at
// that boundary; it is never sent as a daemon path or shown to the user.
const PREFIX: &str = "note-ref:v1:";
impl Vault {
    pub fn key(&self, path: &str) -> String {
        format!(
            "{PREFIX}{}",
            serde_json::to_string(&(&self.owner, &self.root, path)).unwrap()
        )
    }
}
pub(super) fn reference(key: &str) -> Option<(Vault, String)> {
    let (owner, root, path): (String, String, String) =
        serde_json::from_str(key.strip_prefix(PREFIX)?).ok()?;
    (!owner.is_empty() && !root.is_empty() && management::valid_path(&path))
        .then_some((Vault { owner, root }, path))
}
pub(super) fn path(key: &str) -> std::borrow::Cow<'_, str> {
    reference(key).map_or_else(|| key.into(), |(_, path)| path.into())
}

// Folder rows span vaults, so their disclosure is keyed by vault too.
const FOLDER: &str = "note-folder:v1:";
pub(super) fn folder_key(vault: Option<&Vault>, path: &str) -> String {
    vault.map_or_else(
        || path.into(),
        |v| {
            let key = serde_json::to_string(&(&v.owner, &v.root, path)).unwrap();
            format!("{FOLDER}{key}")
        },
    )
}
/// The folder's path inside its vault; empty for the vault's own row.
pub(super) fn folder_path(key: &str) -> String {
    key.strip_prefix(FOLDER)
        .and_then(|k| serde_json::from_str::<(String, String, String)>(k).ok())
        .map_or_else(|| key.into(), |(_, _, path)| path)
}
pub(super) fn folder_vault(key: &str) -> Option<Vault> {
    let (owner, root, _): (String, String, String) =
        serde_json::from_str(key.strip_prefix(FOLDER)?).ok()?;
    Some(Vault { owner, root })
}
pub(super) fn vault_folder(key: &str) -> bool {
    key.starts_with(FOLDER) && folder_path(key).is_empty()
}
/// The folder row a note hangs from, by key.
pub(super) fn parent_folder(note: &str) -> String {
    let vault = reference(note).map(|(v, _)| v);
    let path = path(note);
    folder_key(
        vault.as_ref(),
        path.rsplit_once('/').map_or("", |(parent, _)| parent),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub owner: String,
    pub route: Option<u64>,
    pub root: Option<String>,
}

#[derive(Debug)]
pub(super) struct Catalog {
    pub roots: VaultRootsResponse,
    pub notes: HashMap<String, Vec<VaultNoteSummary>>,
    pub errors: HashMap<String, String>,
}

/// The most notes a workshop returns for one vault.
const LIMIT: usize = 100;

#[derive(Clone, Copy)]
struct RefreshWake;
impl Event for RefreshWake {}
#[derive(Default)]
pub(super) struct Sources {
    pub enabled: bool,
    pub scope: Option<String>,
    /// The one vault to show, in every view.
    pub folder: Option<Vault>,
    pub inventory: Vec<BrowseSource>,
    catalogs: HashMap<String, Catalog>,
    searches: HashMap<String, Catalog>,
    errors: HashMap<(String, bool), String>,
    browse_pending: HashMap<(String, bool), u64>,
    /// When to read the lists again after a change; see [`Sources::changed`].
    refresh_at: Option<(Instant, Option<TimerHandle>)>,
    pub inflight: HashMap<u64, NoteCommand>,
}
impl Sources {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }
    /// Whether a shown vault may hold more notes than its workshop returned.
    pub fn bounded(&self) -> bool {
        self.shown_vaults().any(|v| {
            self.catalogs
                .get(&v.owner)
                .and_then(|c| c.notes.get(&v.root))
                .is_some_and(|n| n.len() >= LIMIT)
        })
    }
    /// Vaults the workshop scope allows, whether or not one is picked.
    pub fn scoped_vaults(&self) -> impl Iterator<Item = (Vault, &VaultRootView)> {
        self.vaults()
            .filter(|(v, _)| self.scope.as_ref().is_none_or(|o| o == &v.owner))
    }
    pub fn shown_vaults(&self) -> impl Iterator<Item = Vault> {
        self.scoped_vaults()
            .map(|(v, _)| v)
            .filter(|v| self.folder.as_ref().is_none_or(|f| f == v))
    }
    /// Shown vaults that take new notes, trash and restores: those routes act
    /// on whichever vault a workshop has active.
    pub fn writable(&self) -> Vec<Vault> {
        self.shown_vaults()
            .filter(|v| self.supports_active_api(v))
            .collect()
    }
    /// Show a confirmed change at once. Workshops serve a vault's list from a
    /// cache for three seconds, so reading it straight back could undo it.
    pub fn changed(&mut self, removed: Option<&str>, added: Option<(&Vault, VaultNoteSummary)>) {
        if let Some((vault, path)) = removed.and_then(reference) {
            for catalogs in [&mut self.catalogs, &mut self.searches] {
                if let Some(notes) = catalogs
                    .get_mut(&vault.owner)
                    .and_then(|c| c.notes.get_mut(&vault.root))
                {
                    notes.retain(|n| n.path != path);
                }
            }
        }
        if let Some((vault, note)) = added
            && let Some(c) = self.catalogs.get_mut(&vault.owner)
        {
            let notes = c.notes.entry(vault.root.clone()).or_default();
            notes.retain(|n| n.path != note.path);
            notes.push(note);
        }
        self.refresh_at = Some((Instant::now() + Duration::from_millis(3500), None));
    }
    /// Make a waiting refresh due now.
    #[cfg(test)]
    pub fn refresh_due(&mut self) -> bool {
        let waiting = self.refresh_at.is_some();
        self.refresh_at = waiting.then(|| (Instant::now(), None));
        waiting
    }
    /// The sidebar's notes: `rows`, narrowed to the picked vault.
    pub fn library(&self, folders: bool, query: &str) -> Vec<VaultNoteSummary> {
        let mut rows = self.rows(folders, query);
        if let Some(vault) = &self.folder {
            rows.retain(|r| reference(&r.path).is_some_and(|(v, _)| &v == vault));
        }
        rows
    }

    pub fn target(&self, owner: &str, root: Option<String>) -> Target {
        Target {
            owner: owner.into(),
            route: self.route(owner),
            root,
        }
    }
    pub fn route(&self, owner: &str) -> Option<u64> {
        self.inventory
            .iter()
            .find(|s| s.owner.as_deref() == Some(owner))?
            .route
    }
    pub fn roots(&self, owner: &str) -> Option<&VaultRootsResponse> {
        Some(&self.catalogs.get(owner)?.roots)
    }
    pub fn vaults(&self) -> impl Iterator<Item = (Vault, &VaultRootView)> {
        self.inventory
            .iter()
            .filter_map(|s| s.owner.as_ref())
            .flat_map(|owner| {
                self.roots(owner).into_iter().flat_map(move |r| {
                    r.roots.iter().map(move |root| {
                        (
                            Vault {
                                owner: owner.clone(),
                                root: root.id.clone(),
                            },
                            root,
                        )
                    })
                })
            })
    }
    pub fn workshop_label<'a>(&'a self, owner: &'a str) -> &'a str {
        self.inventory
            .iter()
            .find(|s| s.owner.as_deref() == Some(owner))
            .map_or(owner, |s| s.label.as_str())
    }
    pub fn vault_label<'a>(&'a self, vault: &'a Vault) -> &'a str {
        self.roots(&vault.owner)
            .and_then(|r| r.roots.iter().find(|r| r.id == vault.root))
            .map_or(vault.root.as_str(), |r| r.label.as_str())
    }
    pub fn label(&self, vault: &Vault) -> String {
        format!(
            "{} · {}",
            self.workshop_label(&vault.owner),
            self.vault_label(vault)
        )
    }
    pub fn supports_active_api(&self, vault: &Vault) -> bool {
        self.route(&vault.owner).is_some()
            && self
                .roots(&vault.owner)
                .is_some_and(|r| r.active_root_id == vault.root)
    }
    pub fn pending(&self) -> bool {
        !self.browse_pending.is_empty()
    }
    pub fn details(&self, searching: bool) -> Vec<String> {
        let mut out = vec![];
        for s in &self.inventory {
            if !crate::sidebar_sources::scope_contains(self.scope.as_deref(), s) {
                continue;
            }
            if s.route.is_none() {
                out.push(format!(
                    "{} — {}",
                    s.label,
                    if s.connecting {
                        "Connecting"
                    } else {
                        "Disconnected"
                    }
                ));
                continue;
            }
            let Some(owner) = &s.owner else {
                continue;
            };
            for search in [false, true] {
                if search && !searching {
                    continue;
                }
                if let Some(error) = self.errors.get(&(owner.clone(), search)) {
                    out.push(format!("{} — {error}", s.label));
                }
                if let Some(c) = (if search {
                    &self.searches
                } else {
                    &self.catalogs
                })
                .get(owner)
                {
                    for root in &c.roots.roots {
                        if let Some(error) = c.errors.get(&root.id) {
                            out.push(format!("{} · {} — {error}", s.label, root.label));
                        }
                    }
                }
            }
        }
        out
    }
    pub fn rows(&self, folders: bool, query: &str) -> Vec<VaultNoteSummary> {
        let mut out = vec![];
        let mut seen = std::collections::HashSet::new();
        for s in &self.inventory {
            if !crate::sidebar_sources::scope_contains(self.scope.as_deref(), s) {
                continue;
            }
            let Some(owner) = &s.owner else {
                continue;
            };
            let catalog = if query.is_empty() || folders {
                &self.catalogs
            } else {
                &self.searches
            };
            let Some(c) = catalog.get(owner) else {
                continue;
            };
            for (root, notes) in &c.notes {
                let vault = Vault {
                    owner: owner.clone(),
                    root: root.clone(),
                };
                if folders && self.folder.as_ref().is_some_and(|f| f != &vault) {
                    continue;
                }
                for note in notes {
                    if !management::valid_path(&note.path) {
                        continue;
                    }
                    let mut note = note.clone();
                    note.path = vault.key(&note.path);
                    if seen.insert(note.path.clone()) {
                        out.push(note);
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            b.modified_at_utc
                .cmp(&a.modified_at_utc)
                .then(a.path.cmp(&b.path))
        });
        out
    }
}

pub(super) async fn active_path(client: &MedousaClient, expected: &str) -> Result<String, String> {
    let roots = client
        .vault()
        .list_roots()
        .await
        .map_err(|e| e.to_string())?;
    roots.roots.into_iter().find(|r| r.id == expected && r.active && roots.active_root_id == expected)
        .map(|r| r.path).ok_or_else(|| "This vault isn't the workshop's active vault, and this workshop can't edit other vaults yet.".into())
}

// The pinned daemon's version encodes the physical root, source and generation.
// Never use a content hash as a qualified If-Match or trust an unbound read.
pub(super) fn version_matches(token: Option<&str>, expected: &str) -> bool {
    use base64::Engine;
    let Some(raw) = token.and_then(|t| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(t)
            .ok()
    }) else {
        return false;
    };
    let Ok(raw) = std::str::from_utf8(&raw) else {
        return false;
    };
    let mut parts = raw.split('\n');
    parts.next() == Some("v1")
        && parts.next() == Some(expected)
        && matches!(parts.next(), Some("user" | "overlay"))
        && parts.next().is_some_and(|n| n.parse::<u64>().is_ok())
        && parts.next().is_some_and(|d| !d.is_empty())
        && parts.next().is_none()
}

pub(super) async fn catalog(client: &MedousaClient, query: &str) -> Result<Catalog, String> {
    let roots = client
        .vault()
        .list_roots()
        .await
        .map_err(|e| e.to_string())?;
    let mut notes = HashMap::new();
    let mut errors = HashMap::new();
    let requests = futures_util::stream::iter(
        roots
            .roots
            .iter()
            .map(|root| root.id.clone())
            .collect::<Vec<_>>(),
    )
    .map(|root| async move {
        let result = client
            .vault()
            .search(&VaultSearchQuery {
                root_id: Some(root.clone()),
                q: (!query.is_empty()).then(|| query.to_owned()),
                limit: Some(LIMIT),
                ..Default::default()
            })
            .await;
        (root, result)
    });
    use futures_util::StreamExt;
    let mut requests = requests.buffer_unordered(4);
    while let Some((root, result)) = requests.next().await {
        match result {
            Ok(r) if r.root_id.as_deref() == Some(root.as_str()) => {
                notes.insert(root, r.hits.into_iter().map(|hit| hit.note).collect());
            }
            Ok(_) => {
                errors.insert(root, "Vault identity missing or mismatched".into());
            }
            Err(e) => {
                errors.insert(root, e.to_string());
            }
        }
    }
    drop(requests);
    Ok(Catalog {
        roots,
        notes,
        errors,
    })
}

pub(super) fn query_changed(n: &mut Notes) {
    n.sources.searches.clear();
    n.sources.errors.retain(|(_, search), _| !search);
    n.sources.browse_pending.retain(|(_, search), _| !search);
    n.queue
        .retain(|c| !matches!(&c.operation, Operation::Catalog(q) if !q.is_empty()));
    if !n.filter.trim().is_empty() {
        refresh(n, true);
    }
}

pub(super) fn refresh(n: &mut Notes, search_only: bool) {
    let query = n.filter.trim().to_owned();
    let targets: Vec<_> = n
        .sources
        .inventory
        .iter()
        .filter_map(|s| {
            let owner = s.owner.as_ref()?;
            Some((owner.clone(), s.route?))
        })
        .collect();
    n.queue.retain(
        |c| !matches!(&c.operation, Operation::Catalog(q) if !search_only || !q.is_empty()),
    );
    for (owner, route) in targets {
        for search in [false, true] {
            if (!search && search_only) || (search && query.is_empty()) {
                continue;
            }
            let target = Target {
                owner: owner.clone(),
                root: None,
                route: Some(route),
            };
            let serial = n.enqueue_target(
                Operation::Catalog(if search { query.clone() } else { String::new() }),
                Some(target),
            );
            n.sources
                .browse_pending
                .insert((owner.clone(), search), serial);
        }
    }
    n.redraw = true;
}

fn clear_folder(n: &mut Notes) {
    n.sources.folder = None;
    n.browse = Browse::Recent;
    n.group = None;
    n.expanded.clear();
}

pub(super) fn apply_catalog(
    n: &mut Notes,
    c: &NoteCommand,
    query: &str,
    result: Result<Response, String>,
) {
    let Some(target) = &c.target else {
        return;
    };
    let search = !query.is_empty();
    let key = (target.owner.clone(), search);
    if n.sources.browse_pending.get(&key) != Some(&c.serial) {
        return;
    }
    n.sources.browse_pending.remove(&key);
    if n.sources.route(&target.owner) != target.route || search && query != n.filter.trim() {
        return;
    }
    match result {
        Ok(Response::Catalog(mut catalog)) => {
            // Only the canonical (non-search) catalog owns Folders. A failed
            // request or failed per-root note search is not evidence of removal.
            if !search
                && n.sources.folder.as_ref().is_some_and(|v| {
                    v.owner == target.owner && !catalog.roots.roots.iter().any(|r| r.id == v.root)
                })
            {
                clear_folder(n);
            }
            n.sources.errors.remove(&key);
            let results = if search {
                &mut n.sources.searches
            } else {
                &mut n.sources.catalogs
            };
            if let Some(old) = results.get(&target.owner) {
                for root in &catalog.roots.roots {
                    if catalog.errors.contains_key(&root.id)
                        && let Some(notes) = old.notes.get(&root.id)
                    {
                        catalog.notes.insert(root.id.clone(), notes.clone());
                    }
                }
            }
            results.insert(target.owner.clone(), catalog);
        }
        Err(error) => {
            n.sources.errors.insert(key, error);
        }
        _ => {}
    }
    n.redraw = true;
}

pub(super) fn sync(w: &mut World) {
    if !w
        .resource::<Notes>()
        .is_some_and(|n| n.sources.enabled && n.started)
    {
        return;
    }
    let inventory = crate::workshops::browse_sources(w);
    let n = w.resource_mut::<Notes>().unwrap();
    let now = Instant::now();
    if n.sources.refresh_at.take_if(|(at, _)| *at <= now).is_some() {
        refresh(n, false);
    }
    if let Some((at, None)) = n.sources.refresh_at {
        // An idle window doesn't tick; have a timer do it.
        let timer = after(w, at - now, RefreshWake);
        let n = w.resource_mut::<Notes>().unwrap();
        n.sources.refresh_at = Some((at, Some(timer)));
    }
    let n = w.resource_mut::<Notes>().unwrap();
    if inventory == n.sources.inventory {
        return;
    }
    let old = std::mem::replace(&mut n.sources.inventory, inventory);
    let exists = |owner: &str| {
        n.sources
            .inventory
            .iter()
            .any(|s| s.owner.as_deref() == Some(owner))
    };
    if n.sources
        .scope
        .as_deref()
        .is_some_and(|owner| !exists(owner))
    {
        n.sources.scope = None;
        clear_folder(n);
    } else if n.sources.folder.as_ref().is_some_and(|v| !exists(&v.owner)) {
        clear_folder(n);
    }
    // Never transfer an in-flight operation (or its eventual reply) to a new
    // transport. A lost mutation is uncertain and only the original note may
    // reconcile it. Cache remains keyed to the original owner.
    let stale: Vec<_> = n
        .sources
        .inflight
        .values()
        .filter(|c| {
            let t = c.target.as_ref().unwrap();
            n.sources.route(&t.owner) != t.route
        })
        .cloned()
        .collect();
    let changed_route = n.sources.inventory.iter().any(|s| {
        s.route.is_some() && !old.iter().any(|o| o.owner == s.owner && o.route == s.route)
    });
    if changed_route {
        refresh(n, false);
    }
    n.redraw = true;
    for c in stale {
        disconnected(w, c);
    }
}

pub(crate) fn disconnected(w: &mut World, command: NoteCommand) {
    apply_inner(
        w,
        NoteUpdate {
            command,
            result: Err("Owning workshop connection is unavailable or changed".into()),
        },
        true,
    );
}
