//! The saved-workshop catalog is independent of the single-owner workbench.
use super::*;
use crate::{
    sidebar_sources as sidebar,
    workshops::{self, BrowseSource},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Repo {
    Id(String),
    Path(String),
    Work(String),
}
#[derive(Clone)]
pub(super) struct Row {
    pub project: Project,
    pub repo: Repo,
    pub label: String,
    pub path: Option<String>,
    pub status: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub owner: String,
    pub route: u64,
    serial: u64,
}

#[derive(Default)]
struct SourceState {
    rows: Vec<Row>,
    loaded: bool,
    pending: Option<u64>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Catalog {
    pub sources: Vec<BrowseSource>,
    pub scope: Option<String>,
    state: HashMap<String, SourceState>,
    queue: Vec<Request>,
    pub(crate) revision: u64,
}

impl Catalog {
    fn changed(&mut self) {
        self.revision = next();
    }
    fn request(&mut self, owner: String, route: u64) {
        let serial = next();
        self.state.entry(owner.clone()).or_default().pending = Some(serial);
        self.queue.push(Request {
            owner,
            route,
            serial,
        });
        self.changed();
    }
    pub fn route(&self, owner: &str) -> Option<u64> {
        self.sources
            .iter()
            .find(|s| s.owner.as_deref() == Some(owner))?
            .route
    }
    pub fn has_snapshot(&self, owner: &str) -> bool {
        self.state.get(owner).is_some_and(|s| s.loaded)
    }
    pub fn rows(&self, owner: &str) -> &[Row] {
        self.state.get(owner).map_or(&[], |s| &s.rows)
    }
    pub fn work_context(&self, owner: &str, work: &str) -> String {
        let source = self
            .sources
            .iter()
            .find(|s| s.owner.as_deref() == Some(owner));
        let row = self.rows(owner).iter().find(|r| r.project.id == work);
        let availability = match source {
            None => "Workshop no longer saved",
            Some(source) if source.route.is_none() => "Workshop offline",
            Some(_) if self.state.get(owner).is_some_and(|s| s.error.is_some()) => {
                "Catalog temporarily unavailable"
            }
            Some(_) if self.has_snapshot(owner) && row.is_none() => "Undertaking no longer listed",
            Some(_) => "",
        };
        [
            source.map_or(owner, |s| s.label.as_str()),
            row.map_or("", |r| r.status.as_str()),
            availability,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
    }
    pub fn loading(&self) -> bool {
        self.sources
            .iter()
            .filter(|s| sidebar::scope_contains(self.scope.as_deref(), s))
            .filter_map(|s| self.state.get(s.owner.as_deref()?))
            .any(|s| s.pending.is_some())
    }
    pub fn warnings(&self) -> Vec<String> {
        self.sources
            .iter()
            .filter(|s| sidebar::scope_contains(self.scope.as_deref(), s))
            .filter_map(|s| {
                if s.route.is_none() {
                    Some(format!(
                        "{} · {}",
                        s.label,
                        if s.connecting {
                            "Connecting…"
                        } else {
                            "Offline or not connected"
                        }
                    ))
                } else {
                    let error = self.state.get(s.owner.as_deref()?)?.error.as_ref()?;
                    Some(format!("{} · {error}", s.label))
                }
            })
            .collect()
    }
    fn observe(&mut self, sources: Vec<BrowseSource>) {
        if self.sources == sources {
            return;
        }
        let old = std::mem::replace(&mut self.sources, sources);
        self.state
            .retain(|owner, _| self.sources.iter().any(|s| s.owner.as_ref() == Some(owner)));
        if self
            .scope
            .as_ref()
            .is_some_and(|o| !self.sources.iter().any(|s| s.owner.as_ref() == Some(o)))
        {
            self.scope = None;
        }
        for s in self.sources.clone() {
            let Some(owner) = s.owner else { continue };
            if old
                .iter()
                .any(|p| p.owner.as_ref() == Some(&owner) && p.route == s.route)
            {
                continue;
            }
            let state = self.state.entry(owner.clone()).or_default();
            state.pending = None;
            state.error = None;
            if let Some(route) = s.route {
                self.request(owner, route);
            }
        }
        self.changed();
    }
    pub fn refresh(&mut self, retry: bool) {
        for s in self
            .sources
            .clone()
            .into_iter()
            .filter(|s| sidebar::scope_contains(self.scope.as_deref(), s))
            .collect::<Vec<_>>()
        {
            if let (Some(owner), Some(route)) = (s.owner, s.route)
                && (!retry || self.state.get(&owner).is_some_and(|s| s.error.is_some()))
            {
                self.request(owner, route);
            }
        }
    }
}

pub(super) fn observe(w: &mut World, started: bool) {
    if !started || w.resource::<workshops::Workshops>().is_none() {
        return;
    }
    let sources = workshops::browse_sources(w);
    if w.resource::<Catalog>().is_none() {
        w.insert_resource(Catalog::default());
    }
    w.resource_mut::<Catalog>().unwrap().observe(sources);
}

pub(crate) fn take_commands(w: &mut World) -> Vec<Request> {
    observe(w, w.resource::<Code>().is_some_and(|c| c.started));
    let Some(c) = w.resource_mut::<Catalog>() else {
        return Vec::new();
    };
    std::mem::take(&mut c.queue)
        .into_iter()
        .filter(|r| {
            c.route(&r.owner) == Some(r.route)
                && c.state
                    .get(&r.owner)
                    .is_some_and(|s| s.pending == Some(r.serial))
        })
        .collect()
}

pub(crate) fn apply(w: &mut World, r: Request, result: Result<Value, String>) {
    observe(w, true);
    let Some(c) = w.resource_mut::<Catalog>() else {
        return;
    };
    if c.route(&r.owner) != Some(r.route) {
        return;
    }
    let Some(s) = c
        .state
        .get_mut(&r.owner)
        .filter(|s| s.pending == Some(r.serial))
    else {
        return;
    };
    s.pending = None;
    match result.and_then(parse) {
        Ok(rows) => {
            s.rows = rows;
            s.loaded = true;
            s.error = None;
        }
        Err(e) => s.error = Some(e),
    }
    c.changed();
}

fn parse(value: Value) -> Result<Vec<Row>, String> {
    let items = value.as_array().ok_or("Missing undertaking list")?;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for item in items {
        let id = item["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing undertaking identity")?;
        if !seen.insert(id) {
            continue;
        }
        let target = &item["target"];
        let path = (target["kind"] == "git")
            .then(|| target["repo_path"].as_str())
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let title = item["title"].as_str().unwrap_or("Untitled undertaking");
        let allowed =
            |operation: &str| item["allowed_actions"][operation]["allowed"].as_bool() == Some(true);
        let repo_id = item["environment"]["repo"]["repo_id"]
            .as_str()
            .filter(|id| !id.is_empty());
        let branch = item["environment"]["branch"]
            .as_str()
            .filter(|b| !b.is_empty());
        let status = [
            branch.map(str::to_owned).or_else(|| {
                target["base_ref"].as_str().map(|base| {
                    format!("Base {}", base.strip_prefix("refs/heads/").unwrap_or(base))
                })
            }),
            item["human_phase"].as_str().map(|s| s.replace('_', " ")),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        rows.push(Row {
            project: Project {
                id: id.into(),
                title: title.into(),
                begin: allowed("begin_attempt"),
                resume: allowed("continue_editing"),
            },
            repo: repo_id.map(|id| Repo::Id(id.into())).unwrap_or_else(|| {
                path.map_or_else(|| Repo::Work(id.into()), |p| Repo::Path(p.into()))
            }),
            path: path.map(str::to_owned),
            label: path
                .map_or(title, |s| {
                    s.trim_end_matches(['/', '\\'])
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or(s)
                })
                .into(),
            status,
        });
    }
    rows.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then(a.project.id.cmp(&b.project.id))
    });
    Ok(rows)
}

pub(super) fn pick_scope(w: &mut World, scope: Option<String>) {
    let Some(c) = w.resource_mut::<Catalog>() else {
        return;
    };
    c.scope = scope.filter(|o| c.sources.iter().any(|s| s.owner.as_ref() == Some(o)));
    c.changed();
    if let Some(mut code) = w.resource_mut::<Code>().map(std::mem::take) {
        code.explorer_picker = Some(ExplorerPicker::Projects);
        capture(w, &mut code);
        w.insert_resource(code);
    }
    sync(w);
}

pub(super) fn retry(w: &mut World) {
    let Some(c) = w.resource_mut::<Catalog>() else {
        return;
    };
    c.refresh(true);
    let scope = c.scope.clone();
    workshops::retry_browse_connections(w, scope.as_deref());
    sync(w);
}

pub(super) fn render(w: &mut World, parent: Entity, code: &mut Code) {
    let Some(c) = w.resource::<Catalog>() else {
        return;
    };
    let query = code.explorer_query.trim().to_lowercase();
    let sources = c.sources.clone();
    let scope = c.scope.clone();
    let repository = match &code.explorer_picker {
        Some(ExplorerPicker::WorkshopRepo(owner, repo)) => Some((owner.clone(), repo.clone())),
        _ => None,
    };
    let mut groups = Vec::new();
    for s in sources
        .iter()
        .filter(|s| sidebar::scope_contains(scope.as_deref(), s))
    {
        let Some(owner) = &s.owner else { continue };
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for r in c.rows(owner) {
            let path = r.path.as_deref().unwrap_or("Repository path not reported");
            let matches =
                |fields: &[&str]| fields.iter().any(|s| s.to_lowercase().contains(&query));
            if let Some((o, repo)) = &repository {
                if o == owner
                    && repo == &r.repo
                    && matches(&[&r.project.title, &r.status, &s.label])
                {
                    rows.push((
                        r.project.title.clone(),
                        [s.label.as_str(), r.status.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · "),
                        Action::WorkshopWork(owner.clone(), r.project.id.clone()),
                    ));
                }
            } else if matches(&[&r.label, path, &s.label, &r.project.title]) {
                if !seen.insert(&r.repo) {
                    continue;
                }
                rows.push((
                    r.label.clone(),
                    format!("{} · {path}", s.label),
                    Action::WorkshopRepo(owner.clone(), r.repo.clone()),
                ));
            }
        }
        if !rows.is_empty() {
            groups.push((s.label.clone(), rows));
        }
    }
    let loading = c.loading();
    let warnings = !c.warnings().is_empty();
    if repository.is_some() {
        tree_row(
            w,
            parent,
            code,
            &format!("{} Repositories", Icon::ChevronLeft.scalar()),
            Action::ChooseProjects,
            false,
        );
    }
    if groups.is_empty() {
        caption(
            w,
            parent,
            if loading {
                "Loading repositories…"
            } else if warnings {
                "No results from available workshops."
            } else if !query.is_empty() {
                "No matches. Try a different search."
            } else if repository.is_some() {
                "This repository is no longer listed."
            } else {
                "No repositories with undertakings."
            },
        );
    }
    for (label, rows) in groups {
        visual::landing_section(
            w,
            parent,
            if repository.is_some() {
                "Undertakings"
            } else {
                &label
            },
        );
        for (title, context, action) in rows {
            let id = next();
            let h = controls::NavigationRow::mount(
                w,
                parent,
                UiId(id),
                {
                    let mut props = ButtonProps::new(&title, HostIntent::Command(id));
                    props.description = context.clone();
                    props
                },
                controls::NavigationMeta {
                    secondary: Some(context.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
            compact(w, h, Size::Fill);
            w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(44.);
            rndr_ui::inputs::Tooltip::attach(w, h.root, &context).unwrap();
            code.actions.insert(id, action);
        }
    }
}
