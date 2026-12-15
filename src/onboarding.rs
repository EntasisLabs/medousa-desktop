//! First run, after medousa-home's Home onboarding: where Medousa works, what
//! you'll use it for, the shape of your first desktop, its look, and (when
//! you'll work with Medousa) its brain, then the optional packages those
//! choices need. It covers the window until finished and never waits on a
//! workshop: what needs one is kept and applied once one is connected.
//!
//! Whether it shows is medousa-home's `wizard.json` in the data directory,
//! so finishing in either app counts for both. A choice in progress is kept
//! in `native-onboarding.json` beside the other native preferences.
use crate::native_style as visual;
use crate::settings::kit;
use crate::surfaces::SurfaceId;
use rndr_core::*;
use rndr_ui::controls::{ButtonVariant, HostIntent};
use rndr_ui::{Token, Typography, UiColor, UiStyle, text};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const BASE: u64 = 0x4f4e_1000;
const PAGE: f32 = 640.;
const CARD_W: f32 = 312.;
const CARD_H: f32 = 64.;
const TILE_W: f32 = 150.;
const TILE_H: f32 = 76.;
const BAR: f32 = 220.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Connect,
    Area,
    Shape,
    Look,
    Brain,
    Ready,
}
impl Stage {
    const ALL: [Stage; 6] = [
        Stage::Connect,
        Stage::Area,
        Stage::Shape,
        Stage::Look,
        Stage::Brain,
        Stage::Ready,
    ];
    fn key(self) -> &'static str {
        match self {
            Stage::Connect => "connect",
            Stage::Area => "focus",
            Stage::Shape => "layout",
            Stage::Look => "style",
            Stage::Brain => "brain",
            Stage::Ready => "ready",
        }
    }
    fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }
}

/// medousa-home's focus areas, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Area {
    Code,
    Messaging,
    Notes,
    Plan,
    Ai,
}
impl Area {
    const ALL: [Area; 5] = [
        Area::Code,
        Area::Messaging,
        Area::Notes,
        Area::Plan,
        Area::Ai,
    ];
    fn key(self) -> &'static str {
        match self {
            Area::Code => "code",
            Area::Messaging => "messaging",
            Area::Notes => "notes",
            Area::Plan => "plan",
            Area::Ai => "ai",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Area::Code => "Build & code",
            Area::Messaging => "Messages",
            Area::Notes => "Notes & research",
            Area::Plan => "Plan & organize",
            Area::Ai => "Work with Medousa",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Area::Code => "Editor, terminal, and language tools",
            Area::Messaging => "Bring conversations into one place",
            Area::Notes => "Library, browser, and daily notes",
            Area::Plan => "Calendar, tasks, and automations",
            Area::Ai => "Private local brain or your model provider",
        }
    }
    fn icon(self) -> Icon {
        match self {
            Area::Code => Icon::Code,
            Area::Messaging => Icon::MessageCircle,
            Area::Notes => Icon::Book,
            Area::Plan => Icon::Calendar,
            Area::Ai => Icon::Sparkles,
        }
    }
    /// The destinations it brings, by the shared environment's ids. Native's
    /// own Terminal, Reviews, Data and Create follow the closest area.
    fn surfaces(self) -> &'static [&'static str] {
        match self {
            Area::Code => &["code", "terminal", "reviews", "data"],
            Area::Messaging => &["messaging", "chat"],
            Area::Notes => &["notes", "files", "artifacts", "web"],
            Area::Plan => &["calendar", "automations", "create"],
            Area::Ai => &["chat", "map"],
        }
    }
    /// Where it lands when the first desktop is a single pane.
    fn landing(self) -> SurfaceId {
        match self {
            Area::Code => SurfaceId::Code,
            Area::Notes => SurfaceId::Notes,
            Area::Plan => SurfaceId::Calendar,
            Area::Messaging | Area::Ai => SurfaceId::Chat,
        }
    }
}

const CHANNELS: [(&str, &str); 4] = [
    ("discord", "Discord"),
    ("slack", "Slack"),
    ("telegram", "Telegram"),
    ("whatsapp", "WhatsApp"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Focused,
    Split,
    Dashboard,
}
impl Shape {
    const ALL: [Shape; 3] = [Shape::Focused, Shape::Split, Shape::Dashboard];
    fn key(self) -> &'static str {
        match self {
            Shape::Focused => "focused",
            Shape::Split => "split",
            Shape::Dashboard => "dashboard",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Shape::Focused => "Focused",
            Shape::Split => "Side by side",
            Shape::Dashboard => "Dashboard",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Shape::Focused => "One generous pane",
            Shape::Split => "Two equal panes",
            Shape::Dashboard => "One plus two beside it",
        }
    }
    fn panes(self) -> usize {
        match self {
            Shape::Focused => 1,
            Shape::Split => 2,
            Shape::Dashboard => 3,
        }
    }
}

/// How Medousa thinks, when you'll work with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Brain {
    /// The offline brain package, on this Mac.
    Private,
    /// A provider from the catalog, with a key typed here.
    Provider(String),
    Later,
}

/// The choices so far. Keys are never kept on disk.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Draft {
    pub stage: Stage,
    pub focus: Vec<Area>,
    pub shape: Shape,
    pub channels: Vec<String>,
    pub name: String,
    pub brain: Brain,
    /// Pair with another workshop from Settings once finished.
    pub elsewhere: bool,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            stage: Stage::Connect,
            focus: vec![],
            shape: Shape::Split,
            channels: vec![],
            name: String::new(),
            brain: Brain::Private,
            elsewhere: false,
        }
    }
}
impl Draft {
    fn to_json(&self) -> Value {
        json!({
            "version": 1,
            "stage": self.stage.key(),
            "focus": self.focus.iter().map(|f| f.key()).collect::<Vec<_>>(),
            "layout": self.shape.key(),
            "channels": self.channels,
            "name": self.name,
            "brain": match &self.brain {
                Brain::Private => "private".to_string(),
                Brain::Provider(id) => format!("provider:{id}"),
                Brain::Later => "later".to_string(),
            },
            "elsewhere": self.elsewhere,
        })
    }
    fn from_json(v: &Value) -> Self {
        let d = Self::default();
        let strings = |key: &str| -> Vec<String> {
            v[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        let focus = strings("focus");
        Self {
            stage: v["stage"].as_str().and_then(Stage::parse).unwrap_or(d.stage),
            focus: Area::ALL
                .into_iter()
                .filter(|f| focus.iter().any(|k| k == f.key()))
                .collect(),
            shape: Shape::ALL
                .into_iter()
                .find(|s| v["layout"] == s.key())
                .unwrap_or(d.shape),
            channels: CHANNELS
                .iter()
                .map(|(id, _)| id.to_string())
                .filter(|id| strings("channels").contains(id))
                .collect(),
            name: v["name"].as_str().unwrap_or_default().chars().take(40).collect(),
            brain: match v["brain"].as_str().unwrap_or_default() {
                "later" => Brain::Later,
                s => s
                    .strip_prefix("provider:")
                    .filter(|id| !id.is_empty())
                    .map_or(Brain::Private, |id| Brain::Provider(id.into())),
            },
            elsewhere: v["elsewhere"].as_bool().unwrap_or(false),
        }
    }
    fn has(&self, f: Area) -> bool {
        self.focus.contains(&f)
    }
    /// The stages on show: Brain only when you'll work with Medousa.
    fn stages(&self) -> Vec<Stage> {
        Stage::ALL
            .into_iter()
            .filter(|s| *s != Stage::Brain || self.has(Area::Ai))
            .collect()
    }
    fn next(&self) -> Stage {
        let stages = self.stages();
        let i = stages.iter().position(|s| *s == self.stage).unwrap_or(0);
        stages[(i + 1).min(stages.len() - 1)]
    }
    fn back(&self) -> Stage {
        let stages = self.stages();
        let i = stages.iter().position(|s| *s == self.stage).unwrap_or(0);
        stages[i.saturating_sub(1)]
    }
    /// medousa-home's `onboardingSurfaceOrder`, less Home and the safety
    /// doors, which navigation always keeps. Chat always stays: Medousa is
    /// for talking to first.
    pub(crate) fn surfaces(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for f in &self.focus {
            for id in f.surfaces() {
                if !out.iter().any(|s| s == id) {
                    out.push((*id).into());
                }
            }
        }
        if !out.iter().any(|s| s == "chat") {
            out.insert(0, "chat".into());
        }
        out
    }
    /// medousa-home's `onboardingPackageIds`, and the offline brain.
    pub(crate) fn packages(&self) -> Vec<String> {
        let mut ids = vec![];
        if self.has(Area::Code) {
            ids.extend(["coding-engine", "langservers", "shell-session"].map(String::from));
        }
        if self.has(Area::Messaging) {
            ids.extend(self.channels.iter().map(|c| format!("adapter-{c}")));
        }
        if self.has(Area::Ai) && self.brain == Brain::Private {
            ids.push("local-brain".into());
        }
        ids
    }
    fn landing(&self) -> SurfaceId {
        if self.shape != Shape::Focused {
            return SurfaceId::Workspace;
        }
        self.focus.first().map_or(SurfaceId::Chat, |f| f.landing())
    }
}

/// Whether first run shows: medousa-home's lifecycle when it has one,
/// otherwise only for someone who hasn't used Medousa on this Mac yet.
pub(crate) fn should_show(wizard: Option<&Value>, used_before: bool) -> bool {
    match wizard {
        Some(v) => v["state"] == "active" || v["rerun"] == true,
        None => !used_before,
    }
}

/// medousa-home's `wizard_complete`, keeping what it already holds.
pub(crate) fn completed(existing: Option<Value>, model: Option<&str>, now: &str) -> Value {
    let mut v = existing.filter(Value::is_object).unwrap_or_else(|| json!({}));
    v["state"] = json!("completed");
    v["screen"] = json!("completion");
    v["completedAt"] = json!(now);
    v["rerun"] = json!(false);
    v["screen2Skipped"] = json!(true);
    v["screen3Skipped"] = json!(true);
    if let Some(model) = model {
        v["screen1Model"] = json!(model);
    }
    v
}

fn wizard_path() -> PathBuf {
    medousa_desktop_host::paths::medousa_data_dir().join("wizard.json")
}
fn draft_path(config: &Path) -> PathBuf {
    config.join("native-onboarding.json")
}
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
/// Small preference writes leave the frame: replace atomically, off thread.
fn write_later(path: PathBuf, value: Option<Value>) {
    std::thread::spawn(move || {
        let result = match value {
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
            Some(v) => (|| {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
                std::fs::write(&tmp, serde_json::to_vec_pretty(&v).unwrap_or_default())?;
                std::fs::rename(tmp, &path)
            })(),
        };
        if let Err(e) = result {
            eprintln!("First-run setup could not save {}: {e}", path.display());
        }
    });
}

/// One optional package's install as Ready shows it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Install {
    label: String,
    percent: f32,
    done: bool,
    failed: bool,
}

/// What waits for a workshop: the destinations, the provider and its key,
/// and the name to be called.
#[derive(Default)]
struct Pending {
    surfaces: Option<Vec<String>>,
    provider: Option<(String, String, String)>,
    name: Option<String>,
    sent: bool,
}

#[derive(Clone, Debug)]
enum Action {
    Stage(Stage),
    Next,
    Back,
    UseThisMac,
    Elsewhere,
    Area(Area),
    Channel(&'static str),
    Shape(Shape),
    Theme(String),
    Brain(Brain),
    Skip,
    Finish,
}

pub(crate) struct State {
    root: Entity,
    body: Entity,
    open: bool,
    draft: Draft,
    theme: String,
    key: String,
    name_field: Option<Entity>,
    key_field: Option<Entity>,
    actions: HashMap<u64, Action>,
    dirty: bool,
    config: PathBuf,
    installs: Arc<Mutex<Vec<(String, Install)>>>,
    installing: bool,
    animating: Option<bool>,
    shown: Vec<(String, Install)>,
    pending: Pending,
    connection: Option<(String, bool, bool, String)>,
    width: f32,
}

/// Decided once at launch, before anything writes the files it reads.
struct Launch(Option<(Draft, PathBuf)>);
/// The resource is taken out while a frame works on it.
struct Slot(Option<State>);

/// Reads whether first run shows; mount draws it.
pub(crate) fn install(w: &mut World, config: &Path) {
    let registry = medousa_desktop_host::workshop_registry::workshops_registry_path();
    let used_before = registry.exists()
        || ["native-workspace.json", "native-desktops.json", "native-appearance.json"]
            .iter()
            .any(|f| config.join(f).exists());
    if !should_show(read_json(&wizard_path()).as_ref(), used_before) {
        return;
    }
    let draft = read_json(&draft_path(config))
        .map(|v| Draft::from_json(&v))
        .unwrap_or_default();
    w.insert_resource(Launch(Some((draft, config.to_path_buf()))));
}

pub(crate) fn mount(w: &mut World, window: Entity) {
    let Some((draft, config)) = w.resource_mut::<Launch>().and_then(|l| l.0.take()) else {
        return;
    };
    let root = kit::panel(
        w,
        window,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    w.insert(
        root,
        Absolute {
            left: Some(0.),
            top: Some(0.),
            right: Some(0.),
            bottom: Some(0.),
        },
    );
    w.insert(root, Layer(200));
    visual::plane(w, root, visual::canvas());
    w.insert(
        root,
        Semantics {
            name: Some("Set up Medousa".into()),
            ..Default::default()
        },
    );
    let body = kit::panel(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    );
    w.insert(body, Scroll::default());
    w.insert(
        body,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    w.insert(
        body,
        Padding {
            top: crate::ui::chrome::HEIGHT + 12.,
            left: 24.,
            right: 24.,
            bottom: 32.,
        },
    );
    let theme = crate::settings::theme(w);
    w.insert_resource(Slot(Some(State {
        root,
        body,
        open: true,
        draft,
        theme,
        key: String::new(),
        name_field: None,
        key_field: None,
        actions: HashMap::new(),
        dirty: true,
        config,
        installs: Arc::default(),
        installing: false,
        animating: None,
        shown: vec![],
        pending: Pending::default(),
        connection: None,
        width: 0.,
    })));
}

pub(crate) fn is_open(w: &World) -> bool {
    w.resource::<Slot>()
        .and_then(|s| s.0.as_ref())
        .is_some_and(|s| s.open)
}

fn with<R>(w: &mut World, f: impl FnOnce(&mut World, &mut State) -> R) -> Option<R> {
    let mut s = w.resource_mut::<Slot>()?.0.take()?;
    let r = f(w, &mut s);
    w.resource_mut::<Slot>().unwrap().0 = Some(s);
    Some(r)
}

/// Routes its own buttons while it is up, and swallows the rest so nothing
/// under it acts.
pub(crate) fn action(w: &mut World, intent: &HostIntent) -> bool {
    let HostIntent::Command(id) = *intent else {
        return is_open(w);
    };
    with(w, |w, s| {
        if !s.open {
            return false;
        }
        if let Some(a) = s.actions.get(&id).cloned() {
            capture(w, s);
            run(w, s, a);
        }
        true
    })
    .unwrap_or(false)
}

fn capture(w: &World, s: &mut State) {
    if let Some(t) = s.name_field.and_then(|e| w.get::<Label>(e)) {
        s.draft.name = t.text.chars().take(40).collect();
    }
    if let Some(t) = s.key_field.and_then(|e| w.get::<Label>(e)) {
        s.key = t.text.trim().to_string();
    }
}

fn go(s: &mut State, stage: Stage) {
    if s.draft.stage != stage {
        s.draft.stage = stage;
        save_draft(s);
    }
    s.dirty = true;
}

fn save_draft(s: &State) {
    write_later(draft_path(&s.config), Some(s.draft.to_json()));
}

fn run(w: &mut World, s: &mut State, a: Action) {
    match a {
        Action::Stage(stage) => go(s, stage),
        Action::Next => {
            let next = s.draft.next();
            if next == Stage::Ready {
                begin(s);
            }
            go(s, next);
        }
        Action::Back => {
            let back = s.draft.back();
            go(s, back);
        }
        Action::UseThisMac => {
            s.draft.elsewhere = false;
            crate::workshops::start_personal(w);
            go(s, Stage::Area);
        }
        Action::Elsewhere => {
            s.draft.elsewhere = true;
            go(s, Stage::Area);
        }
        Action::Area(f) => {
            let mut focus = s.draft.focus.clone();
            if let Some(i) = focus.iter().position(|x| *x == f) {
                focus.remove(i);
            } else {
                focus.push(f);
            }
            s.draft.focus = Area::ALL
                .into_iter()
                .filter(|x| focus.contains(x))
                .collect();
            if !s.draft.has(Area::Messaging) {
                s.draft.channels.clear();
            }
            s.draft.shape = if s.draft.focus.len() <= 1 {
                Shape::Focused
            } else {
                Shape::Split
            };
            save_draft(s);
            s.dirty = true;
        }
        Action::Channel(id) => {
            if let Some(i) = s.draft.channels.iter().position(|c| c == id) {
                s.draft.channels.remove(i);
            } else {
                s.draft.channels.push(id.into());
            }
            s.draft.channels = CHANNELS
                .iter()
                .map(|(c, _)| c.to_string())
                .filter(|c| s.draft.channels.contains(c))
                .collect();
            save_draft(s);
            s.dirty = true;
        }
        Action::Shape(shape) => {
            s.draft.shape = shape;
            save_draft(s);
            s.dirty = true;
        }
        Action::Theme(id) => {
            crate::settings::preview_theme(w, &id);
            s.theme = crate::theme::resolve(&id).id;
            // Kept as soon as it is chosen, as medousa-home does.
            let theme = s.theme.clone();
            std::thread::spawn(move || {
                if let Err(e) = crate::theme::save_active_id(&theme) {
                    eprintln!("First-run setup could not save the theme: {e}");
                }
            });
            s.dirty = true;
        }
        Action::Brain(b) => {
            s.draft.brain = b;
            save_draft(s);
            s.dirty = true;
        }
        Action::Skip => finish(w, s, true),
        Action::Finish => finish(w, s, false),
    }
}

/// Look and brain are chosen: start the packages they need.
fn begin(s: &mut State) {
    let ids = s.draft.packages();
    if s.installing || ids.is_empty() {
        return;
    }
    s.installing = true;
    *s.installs.lock().unwrap() = ids
        .iter()
        .map(|id| {
            (
                id.clone(),
                Install {
                    label: package_label(id).into(),
                    ..Default::default()
                },
            )
        })
        .collect();
    let rows = s.installs.clone();
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            mark_all_failed(&rows);
            return;
        };
        runtime.block_on(async move {
            let catalog = medousa_desktop_host::packages::catalog().await;
            for id in ids {
                let row = catalog.packages.iter().find(|p| p.id == id);
                let update = |f: &dyn Fn(&mut Install)| {
                    if let Some((_, i)) = rows.lock().unwrap().iter_mut().find(|(k, _)| *k == id) {
                        f(i);
                    }
                };
                if let Some(row) = row {
                    let name = row.display_name.clone();
                    update(&|i| i.label = name.clone());
                    if row.installed && !row.update_available {
                        update(&|i| {
                            i.percent = 100.;
                            i.done = true;
                        });
                        continue;
                    }
                }
                let progress = rows.clone();
                let key = id.clone();
                let result = medousa_desktop_host::packages::install(&id, move |p| {
                    if let Some((_, i)) =
                        progress.lock().unwrap().iter_mut().find(|(k, _)| *k == key)
                    {
                        i.percent = p.percent;
                    }
                })
                .await;
                update(&|i| match &result {
                    Ok(()) => {
                        i.percent = 100.;
                        i.done = true;
                    }
                    Err(_) => i.failed = true,
                });
            }
        });
    });
}

fn mark_all_failed(rows: &Mutex<Vec<(String, Install)>>) {
    for (_, i) in rows.lock().unwrap().iter_mut() {
        i.failed = true;
    }
}

fn package_label(id: &str) -> &str {
    match id {
        "coding-engine" => "Coding engine",
        "langservers" => "Language servers",
        "shell-session" => "Shell session",
        "adapter-discord" => "Discord adapter",
        "adapter-slack" => "Slack adapter",
        "adapter-telegram" => "Telegram adapter",
        "adapter-whatsapp" => "WhatsApp adapter",
        "local-brain" => "Offline brain",
        other => other,
    }
}

/// medousa-home's `finish`: the shape, destinations and brain take effect,
/// both apps hear first run is done, and the window is yours. Skipping
/// keeps everything as it is.
fn finish(w: &mut World, s: &mut State, skipped: bool) {
    s.open = false;
    w.insert(s.root, Hidden);
    if w
        .resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| crate::surfaces::descendant(w, e, s.root))
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    let model = (!skipped && s.draft.has(Area::Ai)).then(|| match &s.draft.brain {
        Brain::Private => Some("offline".to_string()),
        Brain::Provider(id) => Some(id.clone()),
        Brain::Later => None,
    });
    let path = wizard_path();
    let now = chrono::Utc::now().to_rfc3339();
    let existing = read_json(&path);
    write_later(
        path,
        Some(completed(existing, model.flatten().as_deref(), &now)),
    );
    write_later(draft_path(&s.config), None);
    if skipped {
        return;
    }
    if s.draft.shape != Shape::Focused {
        crate::multiplexer::seed(w, "Home", s.draft.shape.panes());
    }
    s.pending.surfaces = Some(s.draft.surfaces());
    if let Brain::Provider(id) = &s.draft.brain
        && s.draft.has(Area::Ai)
        && !s.key.is_empty()
        && let Some(e) = crate::settings::providers::find(id)
    {
        s.pending.provider = Some((
            e.id.clone(),
            std::mem::take(&mut s.key),
            e.default_model.clone(),
        ));
    }
    let name = s.draft.name.trim();
    if !name.is_empty() {
        s.pending.name = Some(name.into());
    }
    if s.draft.elsewhere {
        crate::settings::show_connection(w);
    } else {
        crate::surfaces::select(w, s.draft.landing());
    }
}

/// Each frame: follow the workshop and the packages while open, and hand
/// what waited for a workshop to it once one is connected.
pub(crate) fn sync(w: &mut World) {
    with(w, |w, s| {
        settle(w, s);
        if !s.open {
            stop_animating(w, s);
            return;
        }
        let connection = crate::workshops::first_run_status(w);
        if connection != s.connection {
            s.connection = connection;
            s.dirty |= matches!(s.draft.stage, Stage::Connect | Stage::Ready);
        }
        let rows = s.installs.lock().unwrap().clone();
        let running = rows.iter().any(|(_, i)| !i.done && !i.failed);
        if rows != s.shown {
            s.shown = rows;
            s.dirty |= s.draft.stage == Stage::Ready;
        }
        match (running, s.animating) {
            (true, None) => {
                let was = w.resource::<MotionWatch>().is_some_and(|m| m.active);
                w.insert_resource(MotionWatch { active: true });
                s.animating = Some(was);
            }
            (false, Some(_)) => stop_animating(w, s),
            _ => {}
        }
        let width = w
            .resource::<Viewport>()
            .map_or(PAGE, |v| (v.content_width() - 48.).clamp(320., PAGE));
        if (width - s.width).abs() > 0.5 {
            s.width = width;
            s.dirty = true;
        }
        if s.dirty {
            capture(w, s);
            render(w, s);
            s.dirty = false;
        }
    });
}

fn stop_animating(w: &mut World, s: &mut State) {
    if let Some(was) = s.animating.take() {
        w.insert_resource(MotionWatch { active: was });
    }
}

fn settle(w: &mut World, s: &mut State) {
    let p = &mut s.pending;
    if let Some(surfaces) = p.surfaces.clone()
        && crate::bots::queue_nav(w, crate::nav_layout::Operation::Onboard { surfaces })
    {
        p.surfaces = None;
    }
    if p.sent || (p.provider.is_none() && p.name.is_none()) {
        return;
    }
    let Some(client) = crate::workshops::destination_client(w) else {
        return;
    };
    p.sent = true;
    let provider = p.provider.take();
    let name = p.name.take();
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        runtime.block_on(async move {
            if let Some((kind, key, model)) = provider {
                let provider = kind.clone();
                let plan = crate::settings::providers::Plan {
                    key: Some((kind, key)),
                    ..Default::default()
                };
                let saved = crate::settings::save_provider(&client, plan).await;
                if let Err(e) = saved {
                    eprintln!("First-run setup could not keep the provider key: {e}");
                } else if !model.is_empty()
                    && let Err(e) = crate::settings::agent::write(
                        &client,
                        &crate::settings::agent::Patch::Model(provider, model),
                    )
                    .await
                {
                    eprintln!("First-run setup could not choose the model: {e}");
                }
            }
            if let Some(request) =
                name.and_then(|n| crate::profile::teach(&format!("call me {n}")))
            {
                let remembered: Result<medousa_types::IdentityRememberResponse, _> = client
                    .http()
                    .post("/v1/identity/remember", &request)
                    .await;
                if let Err(e) = remembered {
                    eprintln!("First-run setup could not remember your name: {e}");
                }
            }
        });
    });
}

// ---- view -----------------------------------------------------------------

fn act(s: &mut State, a: Action) -> u64 {
    let id = BASE + s.actions.len() as u64;
    s.actions.insert(id, a);
    id
}

fn line(w: &mut World, p: Entity, value: &str, kind: Typography) -> Entity {
    let e = text(w, p, value, kind).unwrap();
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Wrap;
    e
}
fn faint(w: &mut World, p: Entity, value: &str) -> Entity {
    let e = line(w, p, value, Typography::Secondary);
    w.insert(
        e,
        UiStyle {
            foreground: Some(Token::Tertiary.into()),
            ..Default::default()
        },
    );
    e
}
fn column(w: &mut World, p: Entity, gap: f32) -> Entity {
    kit::panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            gap,
            ..Layout::column()
        },
    )
}
fn row(w: &mut World, p: Entity, gap: f32) -> Entity {
    let r = kit::panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            gap,
            ..Layout::row()
        },
    );
    w.insert(
        r,
        Align {
            items: Items::Center,
            ..Default::default()
        },
    );
    r
}

/// A kicker, a headline and what it means.
fn copy(w: &mut World, p: Entity, kicker: &str, title: &str, lede: &str) {
    let c = column(w, p, 6.);
    let k = line(w, c, kicker, Typography::Caption);
    w.insert(
        k,
        UiStyle {
            foreground: Some(Token::Accent.into()),
            ..Default::default()
        },
    );
    line(w, c, title, Typography::Title);
    if !lede.is_empty() {
        line(w, c, lede, Typography::Secondary);
    }
}

/// A large choice: a quiet button the size of a card, its glyph, name and
/// hint drawn over it, on the selected wash when chosen.
#[allow(clippy::too_many_arguments)]
fn card(
    w: &mut World,
    p: Entity,
    s: &mut State,
    a: Action,
    icon: Option<Icon>,
    name: &str,
    hint: &str,
    on: bool,
    size: (f32, f32),
) -> Entity {
    let id = act(s, a);
    let h = visual::document_action(w, p, id, name, true);
    w.remove::<visual::FitLabel>(h.root);
    *w.get_mut::<Layout>(h.root).unwrap() = Layout {
        width: Size::Px(size.0),
        height: Size::Px(size.1),
        ..Layout::column()
    };
    w.insert(
        h.label,
        UiStyle {
            foreground: Some(UiColor::Explicit(Color::rgba(0., 0., 0., 0.))),
            ..Default::default()
        },
    );
    let mut layers = children_of(w, h.root);
    while let Some(layer) = layers.pop() {
        if let Some(l) = w.get_mut::<Layout>(layer) {
            l.width = Size::Fill;
            l.height = Size::Fill;
        }
        layers.extend(children_of(w, layer));
    }
    if let Some(face) = visual::label_face(w, h.root) {
        visual::plane(w, face, if on { Token::Selected } else { visual::raised() });
        w.insert(face, Radius(10.));
    }
    if let Some(sem) = w.get_mut::<Semantics>(h.root) {
        sem.description = if on { "Selected".into() } else { hint.into() };
    }
    let left = if let Some(icon) = icon {
        let glyph = text(w, h.root, &icon.scalar().to_string(), Typography::Label).unwrap();
        w.insert(
            glyph,
            Absolute {
                left: Some(14.),
                top: Some((size.1 - 18.) / 2.),
                ..Default::default()
            },
        );
        w.insert(glyph, visual::IconSize(18.));
        w.insert(glyph, IgnorePointer);
        if on {
            w.insert(
                glyph,
                UiStyle {
                    foreground: Some(Token::Accent.into()),
                    ..Default::default()
                },
            );
        }
        44.
    } else {
        14.
    };
    let words = kit::panel(
        w,
        h.root,
        Layout {
            width: Size::Px(size.0 - left - 34.),
            gap: 2.,
            ..Layout::column()
        },
    );
    w.insert(
        words,
        Absolute {
            left: Some(left),
            top: Some(if hint.is_empty() { (size.1 - 18.) / 2. } else { (size.1 - 36.) / 2. }),
            ..Default::default()
        },
    );
    w.insert(words, IgnorePointer);
    line(w, words, name, Typography::Label);
    if !hint.is_empty() {
        let e = faint(w, words, hint);
        w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    }
    if on {
        let check = text(w, h.root, &Icon::Check.scalar().to_string(), Typography::Label).unwrap();
        w.insert(
            check,
            Absolute {
                right: Some(12.),
                top: Some((size.1 - 16.) / 2.),
                ..Default::default()
            },
        );
        w.insert(check, visual::IconSize(16.));
        w.insert(check, IgnorePointer);
    }
    h.root
}

fn primary(w: &mut World, p: Entity, s: &mut State, shown: &str, a: Action, enabled: bool) {
    let id = act(s, a);
    kit::command(w, p, id, ButtonVariant::Primary, shown, shown.into(), enabled);
}
fn secondary(w: &mut World, p: Entity, s: &mut State, shown: &str, a: Action, enabled: bool) {
    let id = act(s, a);
    kit::command(w, p, id, ButtonVariant::Secondary, shown, shown.into(), enabled);
}
fn quiet(w: &mut World, p: Entity, s: &mut State, shown: &str, a: Action) {
    let id = act(s, a);
    let h = visual::document_action(w, p, id, shown, true);
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
}

/// Back on the leading edge, the step's action on the trailing one.
fn footer(
    w: &mut World,
    p: Entity,
    s: &mut State,
    back: bool,
    shown: &str,
    a: Action,
    enabled: bool,
) {
    let r = row(w, p, 8.);
    w.get_mut::<Layout>(r).unwrap().min_height = 40.;
    if back {
        quiet(w, r, s, "Back", Action::Back);
    }
    let spacer = kit::panel(
        w,
        r,
        Layout {
            width: Size::Fill,
            ..Layout::row()
        },
    );
    let _ = spacer;
    primary(w, r, s, shown, a, enabled);
}

fn render(w: &mut World, s: &mut State) {
    if w
        .resource::<Focus>()
        .and_then(|f| f.entity)
        .is_some_and(|e| crate::surfaces::descendant(w, e, s.root))
    {
        w.resource_mut::<Focus>().unwrap().entity = None;
    }
    for e in children_of(w, s.body) {
        despawn(w, e);
    }
    s.actions.clear();
    s.name_field = None;
    s.key_field = None;
    let page = kit::panel(
        w,
        s.body,
        Layout {
            width: Size::Px(s.width.max(320.)),
            gap: 22.,
            ..Layout::column()
        },
    );
    header(w, s, page);
    match s.draft.stage {
        Stage::Connect => connect(w, s, page),
        Stage::Area => focus(w, s, page),
        Stage::Shape => shape(w, s, page),
        Stage::Look => look(w, s, page),
        Stage::Brain => brain(w, s, page),
        Stage::Ready => ready(w, s, page),
    }
}

/// The brand, the step, and a way out.
fn header(w: &mut World, s: &mut State, p: Entity) {
    let r = row(w, p, 10.);
    let brand = column(w, r, 0.);
    w.get_mut::<Layout>(brand).unwrap().width = Size::Fill;
    line(w, brand, "Medousa", Typography::Emphasis);
    faint(w, brand, "Set up");
    let stages = s.draft.stages();
    let at = stages.iter().position(|x| *x == s.draft.stage).unwrap_or(0);
    let dots = kit::panel(
        w,
        r,
        Layout {
            gap: 6.,
            ..Layout::row()
        },
    );
    w.insert(
        dots,
        Semantics {
            name: Some(format!("Step {} of {}", at + 1, stages.len())),
            ..Default::default()
        },
    );
    for i in 0..stages.len() {
        let dot = kit::panel(
            w,
            dots,
            Layout {
                width: Size::Px(if i == at { 22. } else { 8. }),
                height: Size::Px(6.),
                ..Layout::row()
            },
        );
        w.insert(dot, Radius(3.));
        visual::plane(w, dot, if i <= at { Token::Accent } else { Token::ControlHover });
    }
    if s.draft.stage != Stage::Ready {
        quiet(w, r, s, "Skip setup", Action::Skip);
    }
}

fn connect(w: &mut World, s: &mut State, p: Entity) {
    copy(
        w,
        p,
        "Welcome",
        "Where should Medousa work?",
        "Medousa's engine can run right here, or you can use a workshop you already have. Either way you can start now and change it later in Settings → Connection.",
    );
    let ready = s.connection.as_ref().filter(|c| c.1).cloned();
    let grid = kit::tiles(w, p);
    if let Some((label, ..)) = &ready {
        card(
            w,
            grid,
            s,
            Action::Stage(Stage::Area),
            Some(Icon::CircleCheck),
            &format!("Connected to {label}"),
            "Keep using this workshop",
            true,
            (CARD_W, CARD_H),
        );
    } else {
        let busy = s.connection.as_ref().is_some_and(|c| c.2);
        card(
            w,
            grid,
            s,
            Action::UseThisMac,
            Some(Icon::House),
            "On this Mac",
            if busy { "Starting…" } else { "Private, nothing to set up" },
            !s.draft.elsewhere && busy,
            (CARD_W, CARD_H),
        );
    }
    card(
        w,
        grid,
        s,
        Action::Elsewhere,
        Some(Icon::Globe),
        "Another workshop",
        "Pair with one on your network",
        s.draft.elsewhere,
        (CARD_W, CARD_H),
    );
}

fn focus(w: &mut World, s: &mut State, p: Entity) {
    copy(
        w,
        p,
        "Start with what matters",
        "Choose your initial workspace tools.",
        "Start with the essentials or go all out—you can change everything later.",
    );
    let grid = kit::tiles(w, p);
    for f in Area::ALL {
        let on = s.draft.has(f);
        card(
            w,
            grid,
            s,
            Action::Area(f),
            Some(f.icon()),
            f.label(),
            f.hint(),
            on,
            (CARD_W, CARD_H),
        );
    }
    if s.draft.has(Area::Messaging) {
        let c = column(w, p, 8.);
        line(w, c, "Which channels should we prepare?", Typography::Label);
        let chips = kit::tiles(w, c);
        for (id, label) in CHANNELS {
            let on = s.draft.channels.iter().any(|c| c == id);
            card(
                w,
                chips,
                s,
                Action::Channel(id),
                None,
                label,
                "",
                on,
                (118., 36.),
            );
        }
    }
    let any = !s.draft.focus.is_empty();
    footer(w, p, s, true, "Shape my Medousa", Action::Next, any);
}

fn shape(w: &mut World, s: &mut State, p: Entity) {
    copy(
        w,
        p,
        "Layout",
        "Start with a shape that fits",
        "This becomes your first desktop in Workspace—you can split, merge, or rearrange anytime.",
    );
    preview(w, s, p);
    let grid = kit::tiles(w, p);
    for shape in Shape::ALL {
        let on = s.draft.shape == shape;
        card(
            w,
            grid,
            s,
            Action::Shape(shape),
            Some(if shape == Shape::Focused { Icon::Square } else { Icon::PanelLeft }),
            shape.label(),
            shape.hint(),
            on,
            (204., CARD_H),
        );
    }
    footer(w, p, s, true, "Choose the look", Action::Next, true);
}

/// The chosen shape in miniature, its panes named for what comes first.
fn preview(w: &mut World, s: &State, p: Entity) {
    let names: Vec<&str> = s
        .draft
        .surfaces()
        .iter()
        .filter_map(|id| {
            crate::surfaces::DESTINATIONS
                .iter()
                .find(|(_, key, _)| key == id)
                .map(|(_, _, label)| *label)
        })
        .collect();
    let frame = kit::panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Px(150.),
            gap: 8.,
            padding: 10.,
            ..Layout::row()
        },
    );
    visual::surface(w, frame, visual::Surface::Card);
    let pane = |w: &mut World, parent: Entity, i: usize| {
        let e = kit::panel(
            w,
            parent,
            Layout {
                width: Size::Fill,
                height: Size::Fill,
                gap: 2.,
                padding: 10.,
                ..Layout::column()
            },
        );
        visual::plane(w, e, if i == 0 { Token::Selected } else { visual::raised() });
        w.insert(e, Radius(8.));
        line(w, e, names.get(i).copied().unwrap_or("Empty pane"), Typography::Label);
        faint(w, e, if i == 0 { "Primary" } else { "Nearby" });
    };
    pane(w, frame, 0);
    match s.draft.shape {
        Shape::Focused => {}
        Shape::Split => pane(w, frame, 1),
        Shape::Dashboard => {
            let side = kit::panel(
                w,
                frame,
                Layout {
                    width: Size::Fill,
                    height: Size::Fill,
                    gap: 8.,
                    ..Layout::column()
                },
            );
            pane(w, side, 1);
            pane(w, side, 2);
        }
    }
}

fn look(w: &mut World, s: &mut State, p: Entity) {
    copy(
        w,
        p,
        "Make it yours",
        "Choose your look",
        "Themes preview as you choose. Light and dark follow your Mac, and everything stays editable in Settings → Preferences.",
    );
    let dark = w
        .resource::<rndr_ui::UiTheme>()
        .is_some_and(|t| t.appearance == rndr_ui::Appearance::Dark);
    let grid = kit::tiles(w, p);
    for swatch in crate::theme::swatches() {
        let on = s.theme == swatch.id;
        let root = card(
            w,
            grid,
            s,
            Action::Theme(swatch.id.clone()),
            None,
            &swatch.label,
            "",
            on,
            (TILE_W, TILE_H),
        );
        // The theme's canvas, chrome and action colors above its name.
        for e in children_of(w, root) {
            if let Some(a) = w.get_mut::<Absolute>(e)
                && a.left == Some(14.)
            {
                a.top = Some(46.);
            }
        }
        let strip = w.spawn((
            Layout {
                width: Size::Px(TILE_W - 24.),
                height: Size::Px(24.),
                ..Layout::row()
            },
            Absolute {
                left: Some(12.),
                top: Some(12.),
                ..Default::default()
            },
            Radius(6.),
            Border {
                color: Color::rgba(0., 0., 0., 0.18),
                width: 1.,
            },
            IgnorePointer,
        ));
        set_parent(w, strip, root);
        for (i, color) in (if dark { swatch.dark } else { swatch.light })
            .into_iter()
            .enumerate()
        {
            let block = w.spawn((
                Layout {
                    width: if i == 2 { Size::Px(26.) } else { Size::Fill },
                    height: Size::Fill,
                    ..Layout::row()
                },
                color,
            ));
            set_parent(w, block, strip);
        }
    }
    let body = kit::group(w, p, "", "");
    let side = kit::row(
        w,
        body,
        "Your name",
        "Optional. Medousa remembers what to call you once connected.",
    );
    let name = s.draft.name.clone();
    s.name_field = Some(kit::input(
        w,
        side,
        "Your name",
        &name,
        "What should Medousa call you?",
        false,
    ));
    let next = if s.draft.has(Area::Ai) {
        "Choose the brain"
    } else {
        "Make it mine"
    };
    footer(w, p, s, true, next, Action::Next, true);
}

fn brain(w: &mut World, s: &mut State, p: Entity) {
    copy(
        w,
        p,
        "Brain",
        "How should Medousa think?",
        "Keep everything on this Mac with the offline brain, or bring a model provider you already use.",
    );
    let grid = kit::tiles(w, p);
    let private = s.draft.brain == Brain::Private;
    card(
        w,
        grid,
        s,
        Action::Brain(Brain::Private),
        Some(Icon::Lock),
        "Private, on this Mac",
        "Downloads the offline brain",
        private,
        (CARD_W, CARD_H),
    );
    let chosen = match &s.draft.brain {
        Brain::Provider(id) => Some(id.clone()),
        _ => None,
    };
    let providers: Vec<_> = crate::settings::providers::entries()
        .into_iter()
        .filter(|e| e.needs_api_key && e.id != crate::settings::providers::CUSTOM)
        .collect();
    let first = providers.first().map(|e| e.id.clone()).unwrap_or_default();
    card(
        w,
        grid,
        s,
        Action::Brain(Brain::Provider(chosen.clone().unwrap_or(first))),
        Some(Icon::Zap),
        "Use my provider",
        "Bring an API key",
        chosen.is_some(),
        (CARD_W, CARD_H),
    );
    if let Some(id) = &chosen {
        let chips = kit::tiles(w, p);
        for e in providers.iter().take(8) {
            card(
                w,
                chips,
                s,
                Action::Brain(Brain::Provider(e.id.clone())),
                None,
                &crate::settings::providers::label(e),
                "",
                *id == e.id,
                (150., 36.),
            );
        }
        if let Some(e) = providers.iter().find(|e| e.id == *id) {
            let body = kit::group(w, p, "", "");
            let hint = e
                .key_hint
                .clone()
                .unwrap_or_else(|| "Kept by your workshop's engine, never on disk here.".into());
            let side = kit::row(w, body, "API key", &hint);
            let key = s.key.clone();
            s.key_field = Some(kit::input(w, side, "API key", &key, "Paste your key", true));
            faint(
                w,
                body,
                &format!("Medousa will start with {}.", e.default_model),
            );
        }
    }
    let r = row(w, p, 8.);
    quiet(w, r, s, "Decide later", Action::Brain(Brain::Later));
    if s.draft.brain == Brain::Later {
        faint(w, r, "You can choose a model in Settings → Agent.");
    }
    footer(w, p, s, true, "Make it mine", Action::Next, true);
}

fn ready(w: &mut World, s: &mut State, p: Entity) {
    let name = s.draft.name.trim();
    let title = if name.is_empty() {
        "Medousa is yours.".to_string()
    } else {
        format!("Welcome, {name}.")
    };
    let connected = s.connection.as_ref().is_some_and(|c| c.1);
    copy(
        w,
        p,
        "Ready when you are",
        &title,
        if connected || s.draft.elsewhere {
            "Jump in now. Anything still setting up will finish quietly in the background."
        } else {
            "Jump in now. We'll apply the finishing touches as soon as your workshop is connected."
        },
    );
    if !s.shown.is_empty() {
        let body = kit::group(w, p, "Packages", "");
        for (_, i) in s.shown.clone() {
            let side = kit::row(w, body, &i.label, "");
            if i.failed {
                kit::status(w, side, "Try again in Settings → Packages", false);
            } else if i.done {
                kit::status(w, side, "Ready", true);
            } else {
                bar(w, side, i.percent);
                let pct = text(w, side, &format!("{}%", i.percent.round() as i32), Typography::Secondary)
                    .unwrap();
                w.get_mut::<Layout>(pct).unwrap().width = Size::Px(40.);
            }
        }
    }
    let r = row(w, p, 8.);
    if s.draft.elsewhere {
        faint(w, r, "Settings → Connection opens next, to pair your workshop.");
    }
    let spacer = kit::panel(
        w,
        r,
        Layout {
            width: Size::Fill,
            ..Layout::row()
        },
    );
    let _ = spacer;
    secondary(w, r, s, "Back", Action::Back, true);
    primary(w, r, s, "Enter Medousa", Action::Finish, true);
}

fn bar(w: &mut World, p: Entity, percent: f32) {
    let track = kit::panel(
        w,
        p,
        Layout {
            width: Size::Px(BAR),
            height: Size::Px(4.),
            ..Layout::row()
        },
    );
    visual::plane(w, track, Token::ControlHover);
    w.insert(track, Radius(2.));
    let fill = kit::panel(
        w,
        track,
        Layout {
            width: Size::Px((percent.clamp(2., 100.) / 100. * BAR).round()),
            height: Size::Fill,
            ..Layout::row()
        },
    );
    visual::plane(w, fill, Token::Accent);
    w.insert(fill, Radius(2.));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(focus: &[Area]) -> Draft {
        Draft {
            focus: focus.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn shows_by_the_shared_lifecycle_or_for_a_new_mac() {
        assert!(should_show(None, false));
        assert!(!should_show(None, true));
        assert!(should_show(Some(&json!({"state":"active"})), true));
        assert!(!should_show(Some(&json!({"state":"completed"})), false));
        assert!(should_show(
            Some(&json!({"state":"completed","rerun":true})),
            true
        ));
    }

    #[test]
    fn completion_matches_medousa_home_and_keeps_the_rest() {
        let v = completed(
            Some(json!({"state":"active","migrationFrom":"legacy-tui","rerun":true})),
            Some("openai"),
            "2026-12-15T00:00:00Z",
        );
        assert_eq!(v["state"], "completed");
        assert_eq!(v["screen"], "completion");
        assert_eq!(v["rerun"], false);
        assert_eq!(v["screen1Model"], "openai");
        assert_eq!(v["migrationFrom"], "legacy-tui");
        assert_eq!(v["completedAt"], "2026-12-15T00:00:00Z");
        assert!(completed(None, None, "t").get("screen1Model").is_none());
    }

    #[test]
    fn brain_shows_only_for_working_with_medousa() {
        let d = draft(&[Area::Code]);
        assert!(!d.stages().contains(&Stage::Brain));
        let d = Draft {
            stage: Stage::Look,
            ..draft(&[Area::Code])
        };
        assert_eq!(d.next(), Stage::Ready);
        let d = Draft {
            stage: Stage::Look,
            ..draft(&[Area::Ai])
        };
        assert_eq!(d.next(), Stage::Brain);
        let d = Draft {
            stage: Stage::Ready,
            ..draft(&[Area::Notes])
        };
        assert_eq!(d.back(), Stage::Look);
        assert_eq!(Draft::default().back(), Stage::Connect);
    }

    #[test]
    fn surfaces_and_packages_follow_medousa_home() {
        let mut d = draft(&[Area::Code, Area::Messaging, Area::Ai]);
        d.channels = vec!["slack".into()];
        assert_eq!(
            d.surfaces(),
            ["code", "terminal", "reviews", "data", "messaging", "chat", "map"]
        );
        assert_eq!(
            d.packages(),
            ["coding-engine", "langservers", "shell-session", "adapter-slack", "local-brain"]
        );
        d.brain = Brain::Provider("openai".into());
        assert!(!d.packages().contains(&"local-brain".to_string()));
        // Chat always stays.
        assert_eq!(draft(&[Area::Notes]).surfaces()[0], "chat");
    }

    #[test]
    fn landing_follows_shape_then_first_focus() {
        let mut d = draft(&[Area::Code, Area::Notes]);
        d.shape = Shape::Split;
        assert_eq!(d.landing(), SurfaceId::Workspace);
        d.shape = Shape::Focused;
        assert_eq!(d.landing(), SurfaceId::Code);
        d.focus.clear();
        assert_eq!(d.landing(), SurfaceId::Chat);
    }

    #[test]
    fn draft_round_trips_without_secrets() {
        let d = Draft {
            stage: Stage::Brain,
            focus: vec![Area::Notes, Area::Ai],
            shape: Shape::Dashboard,
            channels: vec!["discord".into()],
            name: "Ada".into(),
            brain: Brain::Provider("anthropic".into()),
            elsewhere: true,
        };
        let v = d.to_json();
        assert!(!v.to_string().contains("key"));
        assert_eq!(Draft::from_json(&v), d);
        // Unknown or damaged values fall back rather than fail.
        let junk = Draft::from_json(&json!({"stage":"nope","focus":["x","code"],"layout":7}));
        assert_eq!(junk.stage, Stage::Connect);
        assert_eq!(junk.focus, [Area::Code]);
        assert_eq!(junk.shape, Shape::Split);
    }
}
