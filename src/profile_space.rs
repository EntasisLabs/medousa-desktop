//! What Medousa knows, gathered into groups, and where the person is in it.
//!
//! The person's projects, sessions, people, facts, preferences and notes are
//! each a group of things. [`orb`] shows the groups as threads and the things
//! on them as pearls. This holds the groups themselves, what's open, and the
//! ways between them: choosing, asking, a card's links, and going back.
use super::avatar::{self, Orb as Face};
use super::*;
use crate::native_style as style;
use chrono::{DateTime, Utc};
use rndr_ui::{Token, Typography, UiTheme};
use std::collections::{BTreeMap, HashSet};
#[path = "profile_orb.rs"]
pub(super) mod orb;

/// The parts of how a memory felt, in posture order.
pub(super) const PARTS: [&str; 5] = ["Stability", "Friction", "Logic", "Autonomy", "ψ"];
pub(super) const HUES: [Token; 5] = [
    Token::HueBlue,
    Token::HueRed,
    Token::HueYellow,
    Token::HueGreen,
    Token::HuePurple,
];
/// Sessions shown, and things per group; a session whose own memories were
/// read shows more.
const SESSIONS: usize = 8;
const PER_CLUSTER: usize = 12;
const PER_SESSION: usize = 40;

/// Which kind of thing a group holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Region {
    You,
    People,
    Projects,
    Lately,
    Notes,
    Preferences,
}
const REGIONS: [Region; 6] = [
    Region::You,
    Region::People,
    Region::Projects,
    Region::Lately,
    Region::Notes,
    Region::Preferences,
];
impl Region {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::You => "About you",
            Self::People => "People",
            Self::Projects => "Projects",
            Self::Lately => "Lately",
            Self::Notes => "Notes",
            Self::Preferences => "Preferences",
        }
    }
}

/// Something the space shows, by where its card comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Thing {
    Entry(String),
    Work(String),
    Memory(String),
    Note(String),
}
impl Thing {
    fn selected(&self) -> Selected {
        match self {
            Self::Entry(id) => Selected::Entry(id.clone()),
            Self::Work(id) => Selected::Work(id.clone()),
            Self::Memory(k) => Selected::Memory(k.clone()),
            Self::Note(p) => Selected::Note(p.clone()),
        }
    }
    pub(super) fn of(sel: &Selected) -> Self {
        match sel {
            Selected::Entry(id) => Self::Entry(id.clone()),
            Selected::Work(id) => Self::Work(id.clone()),
            Selected::Memory(k) => Self::Memory(k.clone()),
            Selected::Note(p) => Self::Note(p.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum Level {
    #[default]
    All,
    /// One project or session, or another group.
    Group(Group),
    Item(Thing),
}

/// A group by what it's of rather than what it's called or where it is, so
/// it's still the same one after a refresh.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Group {
    pub(super) region: Region,
    /// A project's folder, a session's id, or a fixed group's name.
    pub(super) key: String,
}

/// What a brand-new profile suggests telling Medousa: a name, and how the
/// bar starts when it's chosen.
pub(super) const EXAMPLES: [(&str, &str); 3] = [
    ("Your timezone", "My timezone is "),
    ("Someone you work with", "My manager is "),
    ("How you like answers", "I prefer answers that are "),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tint {
    /// Anything that isn't a memory.
    Plain,
    /// How a memory felt.
    Posture([f64; 5]),
}

struct Cluster {
    region: Region,
    /// What it's of; see [`Group`].
    key: String,
    title: String,
    /// When, for a session.
    when: String,
}
struct Chip {
    thing: Thing,
    region: Region,
    cluster: usize,
    title: String,
    detail: String,
    tint: Tint,
    /// 1 for today, falling toward 0 over a few months.
    fresh: f64,
    /// Lowercase words to find mentions and answers in.
    words: String,
}

/// Every group and what's in it.
#[derive(Default)]
struct Scene {
    clusters: Vec<Cluster>,
    chips: Vec<Chip>,
    /// People and what mentions them, as chip pairs.
    links: Vec<(usize, usize)>,
}
impl Scene {
    fn chip(&self, t: &Thing) -> Option<usize> {
        self.chips.iter().position(|c| &c.thing == t)
    }
    fn group(&self, g: &Group) -> Option<usize> {
        self.clusters
            .iter()
            .position(|c| c.region == g.region && c.key == g.key)
    }
    /// The group cluster `k` is.
    fn group_of(&self, k: usize) -> Group {
        let c = &self.clusters[k];
        Group {
            region: c.region,
            key: c.key.clone(),
        }
    }
    /// What's in cluster `k`, newest first.
    fn within(&self, k: usize) -> Vec<usize> {
        let mut on: Vec<usize> = (0..self.chips.len())
            .filter(|&i| self.chips[i].cluster == k)
            .collect();
        // A session's notes were gathered after its memories.
        on.sort_by(|&a, &b| self.chips[b].fresh.total_cmp(&self.chips[a].fresh));
        on
    }
    /// Whether there's still something at `level`.
    fn has(&self, level: &Level) -> bool {
        match level {
            Level::All => true,
            Level::Group(g) => self.group(g).is_some(),
            Level::Item(t) => self.chip(t).is_some(),
        }
    }
    fn linked(&self, i: usize) -> Vec<usize> {
        self.links
            .iter()
            .filter_map(|&(a, b)| match (a == i, b == i) {
                (true, _) => Some(b),
                (_, true) => Some(a),
                _ => None,
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Space {
    pub(super) level: Level,
    scene: Scene,
    pub(super) stale: bool,
    /// Counts the times `scene` was built.
    made: u64,
    /// The orb's box, in points; zero until it's laid out.
    pub(super) size: [f32; 2],
    /// Sessions whose own memories were read.
    pub(super) read: HashSet<String>,
    /// What the ask field found nothing for.
    pub(super) said: Option<String>,
    /// The appearance what's over the orb was built in.
    built_in: Option<rndr_ui::Appearance>,
    /// Medousa knows nothing yet: the page suggests what to tell it.
    pub(super) fresh: bool,
    /// Where the person was before, newest last, for going back.
    back: Vec<Level>,
}

// ---------------------------------------------------------------- building

pub(super) fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.max(2) - 1).collect();
    out.push('…');
    out
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A list read aloud: "Sam", "Sam and Alex", "Sam, Alex and Kim".
fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A group before it's in the scene: a title and its items.
struct Draft {
    key: String,
    title: String,
    when: String,
    items: Vec<Item>,
}
struct Item {
    thing: Thing,
    title: String,
    detail: String,
    when: Option<DateTime<Utc>>,
    tint: Tint,
    words: String,
}

fn entry_item(e: &Entry) -> Item {
    Item {
        thing: Thing::Entry(e.id.clone()),
        title: e.title.clone(),
        detail: if e.detail == e.title {
            String::new()
        } else {
            e.detail.clone()
        },
        when: None,
        tint: Tint::Plain,
        words: format!("{} {}", e.title, e.detail).to_lowercase(),
    }
}

fn note_item(n: &VaultNoteSummary) -> Item {
    let title = if n.title.trim().is_empty() {
        n.path.clone()
    } else {
        n.title.clone()
    };
    Item {
        thing: Thing::Note(n.path.clone()),
        words: format!("{title} {}", n.path).to_lowercase(),
        title,
        detail: "Note".into(),
        when: Some(n.modified_at_utc),
        tint: Tint::Plain,
    }
}

/// Which kind of relationship a role names, by its words.
fn circle_of(detail: &str) -> &'static str {
    let d = detail.to_lowercase();
    let said: Vec<&str> = d
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .collect();
    let has = |words: &[&str]| {
        words.iter().any(|w| {
            said.iter()
                .any(|s| s == w || s.strip_suffix('s') == Some(*w))
        })
    };
    if has(&[
        "manager",
        "colleague",
        "coworker",
        "boss",
        "report",
        "client",
        "team",
        "lead",
        "work",
        "mentor",
        "cofounder",
        "co-founder",
    ]) {
        "Work"
    } else if has(&[
        "mother", "father", "mom", "dad", "sister", "brother", "partner", "wife", "husband", "son",
        "daughter", "family", "parent", "child", "cousin", "aunt", "uncle",
    ]) {
        "Family"
    } else if has(&["friend"]) {
        "Friends"
    } else {
        "Others"
    }
}

/// The repository a piece of Forge work is in, by its folder's name.
fn repo(item: &Value) -> String {
    item["target"]["repo_path"]
        .as_str()
        .and_then(|p| std::path::Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .map_or_else(|| "Other work".into(), str::to_string)
}

/// A piece of work's colour, by the stage it's at.
pub(super) fn stage(phase: &str) -> Token {
    let p = phase.to_lowercase();
    let has = |w: &[&str]| w.iter().any(|w| p.contains(w));
    if has(&["fail", "block", "conflict", "error"]) {
        Token::HueRed
    } else if has(&["review"]) {
        Token::HueYellow
    } else if has(&["accept", "merge", "done", "applied", "complete", "landed"]) {
        Token::HueGreen
    } else if has(&["draft", "new", "queued"]) {
        Token::HuePurple
    } else {
        Token::HueBlue
    }
}

/// The session a note was written in, from its `chat:` tag: the session
/// whose id starts with the longest such prefix.
fn note_session<'a>(note: &VaultNoteSummary, ids: &[&'a str]) -> Option<&'a str> {
    note.tags
        .iter()
        .filter_map(|t| {
            t.trim()
                .to_lowercase()
                .strip_prefix("chat:")
                .map(|p| p.trim().to_string())
        })
        .filter(|p| !p.is_empty())
        .flat_map(|p| {
            let n = p.len();
            ids.iter()
                .filter(move |id| id.to_lowercase().starts_with(&p))
                .map(move |id| (*id, n))
                .collect::<Vec<_>>()
        })
        .max_by_key(|(_, n)| *n)
        .map(|(id, _)| id)
}

/// A memory's posture as plain numbers.
fn feel(n: &LocusNodeSummary) -> Option<[f64; 5]> {
    posture(n).map(|p| p.map(|(_, v)| v))
}

fn average(ps: impl Iterator<Item = [f64; 5]>) -> Option<[f64; 5]> {
    let ps: Vec<[f64; 5]> = ps.collect();
    if ps.is_empty() {
        return None;
    }
    let mut sum = [0.; 5];
    for p in &ps {
        for k in 0..5 {
            sum[k] += p[k] / ps.len() as f64;
        }
    }
    Some(sum)
}

/// The sessions shown lately, newest first, with their memories newest
/// first.
fn sessions(nodes: &[LocusNodeSummary]) -> Vec<(&str, Vec<&LocusNodeSummary>)> {
    let mut by: BTreeMap<&str, Vec<&LocusNodeSummary>> = BTreeMap::new();
    for n in nodes {
        by.entry(n.session_id.as_str()).or_default().push(n);
    }
    let mut out: Vec<(&str, Vec<&LocusNodeSummary>)> = by.into_iter().collect();
    for (_, m) in &mut out {
        m.sort_by_key(|n| std::cmp::Reverse(n.timestamp));
    }
    out.sort_by_key(|(_, m)| std::cmp::Reverse(m.first().map(|n| n.timestamp)));
    out.truncate(SESSIONS);
    out
}

/// What the groups are gathered from.
struct Known<'a> {
    entries: &'a [Entry],
    nodes: &'a [LocusNodeSummary],
    notes: &'a [VaultNoteSummary],
    work: &'a [Value],
    read: &'a HashSet<String>,
}

fn drafts(region: Region, k: &Known) -> Vec<Draft> {
    let shelf = |s: Shelf| -> Vec<Item> {
        k.entries
            .iter()
            .filter(|e| e.shelf == s)
            .map(entry_item)
            .collect()
    };
    let draft = |title: &str, items: Vec<Item>| Draft {
        key: title.into(),
        title: title.into(),
        when: String::new(),
        items,
    };
    let shown = sessions(k.nodes);
    let ids: Vec<&str> = shown.iter().map(|(id, _)| *id).collect();
    let mut out = vec![];
    match region {
        Region::You => out.push(draft("Facts", shelf(Shelf::Fact))),
        Region::Preferences => out.push(draft("Preferences", shelf(Shelf::Preference))),
        Region::Notes => {
            // Notes from no chat shown lately; the others sit with theirs.
            let mut loose: Vec<&VaultNoteSummary> = k
                .notes
                .iter()
                .filter(|n| note_session(n, &ids).is_none())
                .collect();
            loose.sort_by_key(|n| std::cmp::Reverse(n.modified_at_utc));
            out.push(draft("Notes", loose.into_iter().map(note_item).collect()));
        }
        Region::People => {
            // Whoever it trusts most comes first.
            let mut people: Vec<&Entry> = (k.entries.iter())
                .filter(|e| e.shelf == Shelf::Person)
                .collect();
            people.sort_by(|a, b| b.trust.unwrap_or(0.).total_cmp(&a.trust.unwrap_or(0.)));
            let mut circles: BTreeMap<&str, Vec<Item>> = BTreeMap::new();
            for e in people {
                circles
                    .entry(circle_of(&e.detail))
                    .or_default()
                    .push(entry_item(e));
            }
            for name in ["Work", "Family", "Friends", "Others"] {
                if let Some(items) = circles.remove(name) {
                    out.push(draft(name, items));
                }
            }
            out.push(draft("Connections", shelf(Shelf::Connection)));
        }
        Region::Projects => {
            let updated = |w: &Value| {
                w["updated_at"]
                    .as_str()
                    .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| t.with_timezone(&Utc))
            };
            let mut by: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
            for w in k.work {
                by.entry(repo(w)).or_default().push(w);
            }
            let mut projects: Vec<(String, Vec<&Value>)> = by.into_iter().collect();
            for (_, items) in &mut projects {
                items.sort_by_key(|w| std::cmp::Reverse(updated(w)));
            }
            projects.sort_by_key(|(_, items)| {
                std::cmp::Reverse(items.first().and_then(|w| updated(w)))
            });
            for (name, items) in projects {
                let items = items
                    .into_iter()
                    .map(|w| {
                        let phase = w["human_phase"]
                            .as_str()
                            .unwrap_or_default()
                            .replace('_', " ");
                        let title = w["title"].as_str().unwrap_or("Untitled work");
                        Item {
                            thing: Thing::Work(w["id"].as_str().unwrap_or_default().into()),
                            words: format!("{title} {}", w["brief"].as_str().unwrap_or_default())
                                .to_lowercase(),
                            title: title.into(),
                            tint: Tint::Plain,
                            detail: phase,
                            when: updated(w),
                        }
                    })
                    .collect();
                out.push(draft(&name, items));
            }
        }
        Region::Lately => {
            for (id, moments) in shown {
                let newest = moments.first().map(|n| n.timestamp);
                let mut items: Vec<Item> = moments
                    .iter()
                    .take(if k.read.contains(id) {
                        PER_SESSION
                    } else {
                        PER_CLUSTER
                    })
                    .map(|n| Item {
                        thing: Thing::Memory(n.sync_key.clone()),
                        title: view::headline(n),
                        detail: n
                            .timestamp
                            .with_timezone(&chrono::Local)
                            .format("%-I:%M %p")
                            .to_string(),
                        when: Some(n.timestamp),
                        tint: feel(n).map_or(Tint::Plain, Tint::Posture),
                        words: format!("{} {}", view::headline(n), n.context_summary)
                            .to_lowercase(),
                    })
                    .collect();
                items.extend(
                    k.notes
                        .iter()
                        .filter(|n| note_session(n, &ids) == Some(id))
                        .map(note_item),
                );
                out.push(Draft {
                    key: id.into(),
                    title: clip(
                        &moments
                            .first()
                            .map(|n| view::headline(n))
                            .unwrap_or_default(),
                        28,
                    ),
                    when: newest.map(style::relative_day).unwrap_or_default(),
                    items,
                });
            }
        }
    }
    out.retain(|d| !d.items.is_empty());
    if region != Region::Lately {
        for d in &mut out {
            d.items.truncate(PER_CLUSTER);
        }
    }
    out
}

/// How fresh something is: 1 today, about half after a month.
fn fresh(when: Option<DateTime<Utc>>) -> f64 {
    when.map_or(1., |t| {
        let days = (Utc::now() - t).num_hours().max(0) as f64 / 24.;
        (1. / (1. + days / 30.)).clamp(0.15, 1.)
    })
}

fn build(k: &Known) -> Scene {
    let mut scene = Scene::default();
    for region in REGIONS {
        for draft in drafts(region, k) {
            let cluster = scene.clusters.len();
            scene.clusters.push(Cluster {
                region,
                key: draft.key,
                title: draft.title,
                when: draft.when,
            });
            scene.chips.extend(draft.items.into_iter().map(|it| Chip {
                thing: it.thing,
                region,
                cluster,
                title: it.title,
                detail: it.detail,
                tint: it.tint,
                fresh: fresh(it.when),
                words: it.words,
            }));
        }
    }
    // A person links to the work, memories and notes that mention them by
    // name.
    let people: Vec<(usize, String)> = scene
        .chips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.region == Region::People)
        .filter_map(|(i, c)| {
            let first = c.title.split_whitespace().next()?.to_lowercase();
            (first.chars().count() >= 3).then_some((i, first))
        })
        .collect();
    for (p, name) in people {
        for (i, c) in scene.chips.iter().enumerate() {
            let about = matches!(c.thing, Thing::Work(_) | Thing::Memory(_) | Thing::Note(_));
            if about
                && c.words
                    .split(|ch: char| !ch.is_alphanumeric())
                    .any(|w| w == name)
            {
                scene.links.push((p, i));
            }
        }
    }
    scene
}

// ------------------------------------------------------------------ moving

/// How many places back are remembered.
const HISTORY: usize = 32;

/// Registers the avatar's face.
pub(super) fn install(w: &mut World) {
    let lit = avatar::install(w);
    w.insert_resource(Lit(lit));
}

/// The face the avatars draw.
struct Lit(avatar::Shared);

/// Lights the avatar in the colours of how the person's memories felt on
/// average, or the accent until those are read.
pub(super) fn light_avatar(w: &mut World, s: &State) {
    let Some(ui) = w.resource::<UiTheme>() else {
        return;
    };
    let mood = s
        .nodes
        .as_deref()
        .and_then(|n| average(n.iter().filter_map(feel)));
    let hues: [[f32; 4]; 5] = match mood {
        Some(p) => {
            let weights = weights(p);
            std::array::from_fn(|k| {
                let c = ui.color(HUES[k]);
                [c.r, c.g, c.b, weights[k] as f32]
            })
        }
        None => {
            let c = ui.color(Token::Accent);
            [[c.r, c.g, c.b, 1.]; 5]
        }
    };
    if let Some(lit) = w.resource::<Lit>() {
        lit.0.set(Face { hues });
    }
}

pub(super) fn go(s: &mut State, level: Level) {
    let sp = &mut s.space;
    if sp.level != level {
        if sp.back.len() == HISTORY {
            sp.back.remove(0);
        }
        sp.back.push(sp.level.clone());
    }
    visit(s, level);
}

/// Back to where the person was before, passing over what's gone since.
/// Returns whether there was somewhere.
fn back(s: &mut State) -> bool {
    while let Some(level) = s.space.back.pop() {
        if s.space.scene.has(&level) && level != s.space.level {
            visit(s, level);
            return true;
        }
    }
    false
}

fn visit(s: &mut State, level: Level) {
    let sp = &mut s.space;
    sp.said = None;
    s.selected = match &level {
        Level::Item(t) => Some(t.selected()),
        _ => None,
    };
    // Opening a memory reads the rest of its session.
    if let Level::Item(Thing::Memory(k)) = &level {
        let session = s
            .nodes
            .iter()
            .flatten()
            .find(|n| &n.sync_key == k)
            .map(|n| n.session_id.clone());
        if let Some(id) = session {
            let asked = s.session_read.as_ref().is_some_and(|(_, at)| *at == id);
            if !s.space.read.contains(&id) && !asked && s.binding.is_some() {
                let serial = next();
                s.queue.push(Command {
                    serial,
                    kind: Kind::Session(id.clone()),
                });
                s.session_read = Some((serial, id));
            }
        }
    }
    s.space.level = level;
    s.redraw = true;
}

/// Merge a session's own memories into the ones read already.
pub(super) fn merge(s: &mut State, id: String, more: Vec<LocusNodeSummary>) {
    let nodes = s.nodes.get_or_insert_with(Vec::new);
    let known: HashSet<String> = nodes.iter().map(|n| n.sync_key.clone()).collect();
    nodes.extend(more.into_iter().filter(|n| !known.contains(&n.sync_key)));
    nodes.sort_by_key(|n| std::cmp::Reverse(n.timestamp));
    s.space.read.insert(id);
    s.space.stale = true;
}

/// Find what the person asked about and go there.
pub(super) fn ask(s: &mut State, query: &str) {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return;
    }
    let score = |c: &Chip| {
        let title = c.title.to_lowercase();
        if title == q {
            3
        } else if title.starts_with(&q) {
            2
        } else if c.words.contains(&q) {
            1
        } else {
            0
        }
    };
    let best = s
        .space
        .scene
        .chips
        .iter()
        .map(|c| (score(c), c))
        .filter(|(k, _)| *k > 0)
        .max_by_key(|(k, c)| (*k, (c.fresh * 100.) as i64))
        .map(|(_, c)| c.thing.clone());
    let region = REGIONS
        .iter()
        .find(|r| r.title().to_lowercase().contains(&q))
        .copied();
    match (orb::named(&s.space.scene, &q, region), best) {
        (Some(g), _) => go(s, Level::Group(g)),
        (None, Some(t)) => go(s, Level::Item(t)),
        (None, None) => {
            s.space.said = Some(format!(
                "Medousa doesn't know anything about “{}” yet.",
                query.trim()
            ));
            s.redraw = true;
        }
    }
}

/// Where else the selected thing shows up, for its card.
pub(super) fn also(s: &State, sel: &Selected) -> Vec<(String, Thing)> {
    let scene = &s.space.scene;
    let Some(i) = scene.chip(&Thing::of(sel)) else {
        return vec![];
    };
    scene
        .linked(i)
        .into_iter()
        .map(|j| {
            let c = &scene.chips[j];
            let place = &scene.clusters[c.cluster].title;
            (
                format!("{} · {}", clip(&c.title, 30), clip(place, 20)),
                c.thing.clone(),
            )
        })
        .collect()
}

/// The breadcrumb's steps past the person's name: the memories, the thread
/// and the thing that's open, and where each leads. The current one leads
/// nowhere.
pub(super) fn crumbs(s: &State) -> Vec<(String, Option<Level>)> {
    let scene = &s.space.scene;
    let item = match &s.space.level {
        Level::Item(t) => scene.chip(t),
        _ => None,
    };
    let group = match &s.space.level {
        Level::All => None,
        Level::Group(g) => scene.group(g),
        Level::Item(_) => item.map(|i| scene.chips[i].cluster),
    };
    let mut out = vec![("Memories".to_string(), Some(Level::All))];
    if let Some(k) = group {
        out.push((
            clip(&scene.clusters[k].title, 28),
            Some(Level::Group(scene.group_of(k))),
        ));
    }
    if let Some(i) = item {
        out.push((clip(&scene.chips[i].title, 28), None));
    }
    if let Some(last) = out.last_mut() {
        last.1 = None;
    }
    out
}

/// What's in the open thread, for its card: each thing's name, what's said
/// beside it, and the thing.
pub(super) fn listed(s: &State, g: &Group) -> Option<Listed> {
    let scene = &s.space.scene;
    let k = scene.group(g)?;
    let c = &scene.clusters[k];
    let things: Vec<(String, String, Thing)> = scene
        .within(k)
        .into_iter()
        .map(|i| {
            let c = &scene.chips[i];
            (c.title.clone(), c.detail.clone(), c.thing.clone())
        })
        .collect();
    let n = things.len();
    let held = match c.region {
        Region::Projects => plural(n, "piece of work", "pieces of work"),
        Region::People if c.key == "Connections" => plural(n, "connection", "connections"),
        Region::People => plural(n, "person", "people"),
        Region::Notes => plural(n, "note", "notes"),
        Region::Lately => {
            let notes = things
                .iter()
                .filter(|t| matches!(t.2, Thing::Note(_)))
                .count();
            let held = [(n - notes, "memory", "memories"), (notes, "note", "notes")];
            let said = held.into_iter().filter(|h| h.0 > 0);
            let said: Vec<String> = said.map(|(n, one, many)| plural(n, one, many)).collect();
            and(&said)
        }
        Region::You | Region::Preferences => plural(n, "thing it knows", "things it knows"),
    };
    Some(Listed {
        kind: match c.region {
            Region::Projects => "Project",
            Region::Lately => "Session",
            region => region.title(),
        },
        title: c.title.clone(),
        about: [c.when.clone(), held]
            .into_iter()
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        things,
    })
}
pub(super) struct Listed {
    pub kind: &'static str,
    pub title: String,
    pub about: String,
    pub things: Vec<(String, String, Thing)>,
}

/// How many memories felt mostly like part `k`.
pub(super) fn felt_like(s: &State, k: usize) -> usize {
    let chips = s.space.scene.chips.iter();
    chips.filter(|c| strongest(c.tint) == Some(k)).count()
}

/// The strongest part of how a memory felt.
fn strongest(t: Tint) -> Option<usize> {
    let Tint::Posture(p) = t else {
        return None;
    };
    let w = weights(p);
    (0..5).max_by(|a, b| w[*a].total_cmp(&w[*b]))
}

/// Whether chip `i` shows under the feeling filter: memories that felt
/// mostly some other way fade. Everything that isn't a memory shows.
fn felt_shows(scene: &Scene, i: usize, felt: Option<usize>) -> bool {
    let c = &scene.chips[i];
    match (felt, &c.thing) {
        (Some(part), Thing::Memory(_)) => strongest(c.tint) == Some(part),
        _ => true,
    }
}

/// Gathers what Medousa knows again once some of it changed.
fn refresh(w: &World, s: &mut State) {
    let appearance = w.resource::<UiTheme>().map(|ui| ui.appearance);
    if s.space.built_in != appearance {
        s.space.built_in = appearance;
        s.redraw = true;
    }
    if !std::mem::take(&mut s.space.stale) && s.space.made > 0 {
        return;
    }
    let scene = build(&Known {
        entries: &s.entries,
        nodes: s.nodes.as_deref().unwrap_or(&[]),
        notes: s.notes.as_deref().unwrap_or(&[]),
        work: s.work.as_deref().unwrap_or(&[]),
        read: &s.space.read,
    });
    let sp = &mut s.space;
    sp.fresh = s.context.is_some() && scene.chips.is_empty();
    sp.scene = scene;
    sp.made += 1;
    if !sp.scene.has(&sp.level) {
        sp.level = Level::All;
        s.selected = None;
    }
    s.redraw = true;
}

/// Ways back out of where the person is.
enum Way {
    /// One level out.
    Up,
    /// To where they were before.
    Back,
}

/// Escape goes out a level from anywhere in the space, and the mouse's
/// back button or ⌘[ (Ctrl+[ elsewhere) back to where the person was;
/// except while they type in the bar or a menu is open. What's in `slot`
/// takes Escape itself while it has the keys.
fn way_back(w: &World, s: &State, slot: u64) -> Option<Way> {
    let input = w.resource::<Input>()?;
    if input.pointer.pressed && input.pointer.button == PointerButton::Other(8) {
        return Some(Way::Back);
    }
    let focus = w.resource::<Focus>().and_then(|f| f.entity);
    let typing = focus.is_some() && (focus == s.teach || focus == s.ask);
    if typing || crate::menus::is_open(w) {
        return None;
    }
    let platform = w
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let held = |k: &&KeyEvent| !k.released;
    if input
        .keys
        .iter()
        .filter(held)
        .any(|k| Keystroke::character('[').primary().matches(k, platform))
    {
        return Some(Way::Back);
    }
    let spaced = focus
        .and_then(|f| w.get::<SurfaceSlot>(f))
        .is_some_and(|f| f.id == slot);
    let escape = |k: &&KeyEvent| k.logical == LogicalKey::Named(NamedKey::Escape);
    if !spaced && input.keys.iter().filter(held).any(|k| escape(&k)) {
        return Some(Way::Up);
    }
    None
}

/// How strongly each part of a posture shows, 0 to 1. ψ runs past one, so
/// it is scaled down.
fn weights(p: [f64; 5]) -> [f64; 5] {
    let mut w = p.map(|v| v.clamp(0., 1.));
    w[4] = (p[4] / 4.).clamp(0., 1.);
    w
}

/// A memory's colour: the two strongest parts of how it felt, mixed by how
/// strong each is.
fn color(ui: &UiTheme, posture: [f64; 5]) -> Color {
    let w = weights(posture);
    let mut order = [0, 1, 2, 3, 4];
    order.sort_by(|a, b| w[*b].total_cmp(&w[*a]));
    let (a, b) = (order[0], order[1]);
    let sum = w[a] + w[b];
    let t = if sum > 0. { w[b] / sum } else { 0. };
    mix(ui.color(HUES[a]), ui.color(HUES[b]), t as f32)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

// ----------------------------------------------------------------- tests

/// The colours the avatar draws in.
#[cfg(test)]
pub(super) fn face_now(w: &World) -> [[f32; 4]; 5] {
    w.resource::<Lit>().unwrap().0.get().hues
}

/// The groups of `region`, each with what's in it.
#[cfg(test)]
pub(super) fn groups_of(s: &State, region: Region) -> Vec<(String, Vec<String>)> {
    let scene = &s.space.scene;
    (0..scene.clusters.len())
        .filter(|&k| scene.clusters[k].region == region)
        .map(|k| {
            let on = scene.within(k).into_iter();
            let on = on.map(|i| scene.chips[i].title.clone()).collect();
            (scene.clusters[k].title.clone(), on)
        })
        .collect()
}
