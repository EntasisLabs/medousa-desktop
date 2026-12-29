//! Read-only, workshop-bound observer for assignment groups. The daemon owns
//! delivery. Viewing a thread here must never consume a worker's inbox.
use crate::{native_style as visual, surfaces::SurfaceId};
use chrono::{DateTime, Local};
use rndr_core::*;
use rndr_ui::{
    Avatar, AvatarProps, SearchField, Token, Typography, UiId, controls::HostIntent,
    text as ui_text,
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Channel {
    id: String,
    name: String,
    chat: Option<String>,
    closed: bool,
    count: usize,
    members: usize,
}
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Post {
    id: String,
    parent: Option<String>,
    from: String,
    to: String,
    body: String,
    at: DateTime<Local>,
    status: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct Page {
    channels: Vec<Channel>,
    selected: Option<String>,
    members: Vec<String>,
    messages: Vec<Post>,
    older: Option<i64>,
}
impl Page {
    fn channel(&self) -> Option<&Channel> {
        self.channels
            .iter()
            .find(|c| Some(&c.id) == self.selected.as_ref())
    }
    // Walk only actual replies. Correlation roots can also link independent
    // forwards, and the first visible message can predate its loaded parent.
    fn threads(&self) -> Vec<Vec<&Post>> {
        let mut threads: Vec<Vec<&Post>> = vec![];
        let mut by_id = HashMap::new();
        for post in &self.messages {
            let index = post
                .parent
                .as_deref()
                .and_then(|p| by_id.get(p).copied())
                .unwrap_or_else(|| {
                    threads.push(Vec::new());
                    threads.len() - 1
                });
            threads[index].push(post);
            by_id.insert(post.id.as_str(), index);
        }
        threads
    }
    fn matches_latest(&self, page: &Page) -> bool {
        self.selected == page.selected
            && self.members == page.members
            && self.channels == page.channels
            && (self.messages.len() == page.messages.len() || page.older.is_some())
            && self.messages.ends_with(&page.messages)
    }
    fn merge(&mut self, mut page: Page, older: bool) {
        if self.selected == page.selected && page.selected.is_some() {
            if older {
                let seen: std::collections::HashSet<_> =
                    self.messages.iter().map(|m| m.id.as_str()).collect();
                page.messages.retain(|m| !seen.contains(m.id.as_str()));
                page.messages.append(&mut self.messages);
            } else if let Some(first) = page.messages.first()
                && let Some(offset) = self.messages.iter().position(|m| m.id == first.id)
            {
                self.messages.truncate(offset);
                self.messages.append(&mut page.messages);
                page.messages = std::mem::take(&mut self.messages);
                if offset > 0 {
                    page.older = self.older
                }
            }
        }
        *self = page;
    }
}

#[derive(Clone, Debug)]
pub struct Command {
    serial: u64,
    channel: Option<String>,
    before: Option<i64>,
}
pub struct Update {
    command: Command,
    result: Result<Page, String>,
}
pub async fn execute(client: &medousa_sdk::MedousaClient, command: Command) -> Update {
    let mut path = "/v1/workspace/message-board".to_owned();
    if let Some(id) = &command.channel {
        path.push_str(&format!("?channel={}", urlencoding::encode(id)));
        if let Some(before) = command.before {
            path.push_str(&format!("&before={before}"));
        }
    }
    let result = client.http().get::<Page>(&path).await.map_err(|_| {
        "Couldn’t refresh the board. Check your workshop connection and daemon version.".into()
    });
    Update { command, result }
}
struct Poll;
impl Event for Poll {}
static NEXT: AtomicU64 = AtomicU64::new(0x424f_0000);
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[derive(Clone)]
enum Action {
    Select(String),
    Thread(String),
    Members,
    Close,
    Refresh,
    Older,
}
#[derive(Clone, PartialEq, Default)]
enum Detail {
    #[default]
    None,
    Thread(String),
    Members,
}

struct State {
    search: Entity,
    list: Entity,
    page: Entity,
    main: Entity,
    header: Entity,
    feed: Entity,
    detail: Entity,
    detail_header: Entity,
    replies: Entity,
    actions: HashMap<u64, Action>,
    snapshot: Page,
    detail_view: Detail,
    filter: String,
    queued: Option<Command>,
    pending: Option<u64>,
    timer: Option<TimerHandle>,
    error: Option<String>,
    loaded: bool,
    dirty: bool,
    compact: bool,
    jump: bool,
}
impl State {
    fn request(&mut self, before: Option<i64>) {
        if self.pending.is_some() {
            return;
        }
        let serial = next();
        self.pending = Some(serial);
        self.queued = Some(Command {
            serial,
            channel: self.snapshot.selected.clone(),
            before,
        });
    }
    fn update(&mut self, u: Update) {
        if self.pending != Some(u.command.serial) || self.snapshot.selected != u.command.channel {
            return;
        }
        self.pending = None;
        match u.result {
            Err(e) => {
                self.dirty |= self.error.as_ref() != Some(&e);
                self.error = Some(e)
            }
            Ok(page) => {
                let missing = u.command.channel.is_some() && page.selected.is_none();
                if !self.loaded
                    || self.error.take().is_some()
                    || u.command.before.is_some()
                    || !self.snapshot.matches_latest(&page)
                {
                    self.dirty = true;
                    self.snapshot.merge(page, u.command.before.is_some());
                }
                self.error = None;
                self.loaded = true;
                if missing {
                    self.detail_view = Detail::None;
                    if !self.snapshot.channels.is_empty() {
                        self.request(None)
                    }
                }
            }
        }
    }
    fn handle(&mut self, action: Action) {
        match action {
            Action::Select(id) => {
                if self.snapshot.selected.as_ref() != Some(&id) {
                    self.snapshot.selected = Some(id);
                    self.snapshot.members.clear();
                    self.snapshot.messages.clear();
                    self.snapshot.older = None;
                    self.pending = None;
                    self.loaded = false;
                    self.error = None;
                    self.jump = true;
                    self.request(None);
                }
                self.detail_view = Detail::None;
            }
            Action::Refresh => self.request(None),
            Action::Older => self.request(self.snapshot.older),
            Action::Close => self.detail_view = Detail::None,
            Action::Members => {
                self.detail_view = if self.detail_view == Detail::Members {
                    Detail::None
                } else {
                    Detail::Members
                }
            }
            Action::Thread(id) => self.detail_view = Detail::Thread(id),
        }
        self.dirty = true;
    }
}
pub fn activate(w: &mut World) {
    if let Some(s) = w.resource_mut::<Option<State>>().and_then(Option::as_mut) {
        s.request(None);
        s.dirty = true;
    }
}
pub fn take_commands(w: &mut World) -> Vec<Command> {
    w.resource_mut::<Option<State>>()
        .and_then(Option::as_mut)
        .and_then(|s| s.queued.take())
        .into_iter()
        .collect()
}
pub fn apply(w: &mut World, u: Update) {
    let at_end = |e| {
        w.get::<Scroll>(e)
            .zip(w.get::<Rect>(e))
            .is_some_and(|(scroll, rect)| scroll.content[1] - rect.h + scroll.offset[1] < 3.)
    };
    let Some(s) = w.resource::<Option<State>>().and_then(Option::as_ref) else {
        return;
    };
    let follow = u.command.before.is_none()
        && u.result.as_ref().is_ok_and(|page| {
            page.messages.last().map(|m| &m.id) != s.snapshot.messages.last().map(|m| &m.id)
        })
        && s.pending == Some(u.command.serial)
        && s.snapshot.selected == u.command.channel;
    let (feed, thread) = (s.feed, s.replies);
    let jump = follow && at_end(feed);
    if follow && at_end(thread) && matches!(s.detail_view, Detail::Thread(_)) {
        w.get_mut::<Scroll>(thread).unwrap().offset[1] = f32::MIN;
    }
    if let Some(s) = w.resource_mut::<Option<State>>().and_then(Option::as_mut) {
        s.jump |= jump;
        s.update(u);
    }
}
pub fn action(w: &mut World, intent: &HostIntent) {
    if let HostIntent::Command(id) = intent
        && let Some(s) = w.resource_mut::<Option<State>>().and_then(Option::as_mut)
        && let Some(a) = s.actions.get(id).cloned()
    {
        let replies = s.replies;
        let reset = matches!(a, Action::Thread(_) | Action::Members);
        s.handle(a);
        if reset {
            w.get_mut::<Scroll>(replies).unwrap().offset[1] = 0.;
        }
        frame_wake(w).wake();
    }
}

fn panel(w: &mut World, p: Entity, l: Layout) -> Entity {
    let e = w.spawn((l,));
    set_parent(w, e, p);
    e
}
fn full(mut l: Layout) -> Layout {
    l.width = Size::Fill;
    l.height = Size::Fill;
    l
}
fn row(w: &mut World, p: Entity, gap: f32) -> Entity {
    let r = panel(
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
fn words(w: &mut World, p: Entity, t: &str, k: Typography, wrap: bool) -> Entity {
    let e = ui_text(w, p, t, k).unwrap();
    w.get_mut::<Label>(e).unwrap().overflow = if wrap {
        TextOverflow::Wrap
    } else {
        TextOverflow::Ellipsis
    };
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    w.insert(e, LabelBox::CONTENT);
    e
}
fn tag(w: &mut World, p: Entity, t: &str, k: Typography) -> Entity {
    let e = words(w, p, t, k, false);
    w.get_mut::<Layout>(e).unwrap().width = Size::Hug;
    e
}
fn show(w: &mut World, e: Entity, on: bool) {
    if on {
        w.remove::<Hidden>(e);
    } else {
        w.insert(e, Hidden);
    }
}
fn button(w: &mut World, p: Entity, s: &mut State, title: &str, a: Action) {
    let id = next();
    visual::document_action(w, p, id, title, true);
    s.actions.insert(id, a);
}
fn pane(w: &mut World, parent: Entity) -> (Entity, Entity, Entity) {
    let area = panel(w, parent, full(Layout::column()));
    let head = row(w, area, 8.);
    w.insert(
        head,
        Padding {
            top: 10.,
            bottom: 10.,
            left: 18.,
            right: 14.,
        },
    );
    let body = panel(
        w,
        area,
        Layout {
            padding: 18.,
            gap: 15.,
            ..full(Layout::column())
        },
    );
    w.insert(body, Scroll::default());
    (area, head, body)
}
pub fn mount(w: &mut World, parent: Entity) {
    let sidebar = panel(
        w,
        parent,
        Layout {
            width: Size::Px(264.),
            height: Size::Fill,
            padding: 12.,
            gap: 12.,
            ..Layout::column()
        },
    );
    w.insert(sidebar, visual::SidebarPane);
    let search = SearchField::mount(w, sidebar, UiId(1), "Find a channel", "Find a channel")
        .unwrap()
        .field;
    let list = panel(
        w,
        sidebar,
        Layout {
            gap: 4.,
            ..full(Layout::column())
        },
    );
    w.insert(list, Scroll::default());
    let page = panel(w, parent, full(Layout::row()));
    crate::ui::chrome::frame_body(w, page);
    let (main, header, feed) = pane(w, page);
    let (detail, detail_header, replies) = pane(w, page);
    show(w, detail, false);
    w.insert_resource(Some(State {
        search,
        list,
        page,
        main,
        header,
        feed,
        detail,
        detail_header,
        replies,
        actions: HashMap::new(),
        snapshot: Page::default(),
        detail_view: Detail::None,
        filter: String::new(),
        queued: None,
        pending: None,
        timer: None,
        error: None,
        loaded: false,
        dirty: true,
        compact: false,
        jump: true,
    }));
}

pub fn sync(w: &mut World) {
    let open = crate::surfaces::effective(w) == SurfaceId::Board;
    let fired = !events::<Poll>(w).is_empty();
    let Some(s) = w.resource::<Option<State>>().and_then(Option::as_ref) else {
        return;
    };
    if !open {
        if s.timer.is_some() {
            w.resource_mut::<Option<State>>()
                .and_then(Option::as_mut)
                .unwrap()
                .timer = None;
        }
        return;
    }
    let filter = w
        .get::<Label>(s.search)
        .map(|l| l.text.trim().to_lowercase())
        .unwrap_or_default();
    let compact = w.get::<Rect>(s.page).is_some_and(|r| r.w < 740.);
    let offline = !crate::auxiliary::available(w, SurfaceId::Board);
    let schedule = fired || s.timer.is_none();
    let timer = schedule.then(|| after(w, Duration::from_secs(5), Poll));
    let s = w
        .resource_mut::<Option<State>>()
        .and_then(Option::as_mut)
        .unwrap();
    if offline && s.error.is_none() {
        s.error = Some("Waiting for the selected workshop to connect…".into());
        s.dirty = true;
    }
    if fired {
        s.request(None);
    }
    if let Some(t) = timer {
        s.timer = Some(t);
    }
    if s.filter != filter || s.compact != compact {
        s.dirty = true;
        s.filter = filter;
        s.compact = compact;
    }
    if !s.dirty || crate::menus::is_open(w) {
        return;
    }
    let mut s = w.resource_mut::<Option<State>>().unwrap().take().unwrap();
    render(w, &mut s);
    s.dirty = false;
    w.insert_resource(Some(s));
}
fn render(w: &mut World, s: &mut State) {
    for p in [s.list, s.header, s.feed, s.detail_header, s.replies] {
        if w.resource::<Focus>()
            .and_then(|f| f.entity)
            .is_some_and(|e| crate::surfaces::descendant(w, e, p))
        {
            w.resource_mut::<Focus>().unwrap().entity = None;
        }
        for e in children_of(w, p) {
            despawn(w, e);
        }
    }
    s.actions.clear();
    let data = std::mem::take(&mut s.snapshot);
    for closed in [false, true] {
        let mut heading = false;
        for c in data.channels.iter().filter(|c| {
            c.closed == closed
                && (c.name.to_lowercase().contains(&s.filter)
                    || c.chat
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&s.filter))
        }) {
            if !heading {
                let e = words(
                    w,
                    s.list,
                    if closed { "Archived" } else { "Channels" },
                    Typography::Emphasis,
                    false,
                );
                w.insert(e, Padding::all(6.));
                heading = true;
            }
            let id = next();
            let (tile, face) = crate::bots::profile_view::face(
                w,
                s.list,
                id,
                &format!("{} · {} messages", c.name, c.count),
                true,
                52.,
            );
            w.insert(tile, Radius(9.));
            if data.selected.as_ref() == Some(&c.id) {
                visual::plane(w, tile, Token::Selected);
            }
            tag(w, face, "#", Typography::Title);
            let col = panel(
                w,
                face,
                Layout {
                    width: Size::Fill,
                    gap: 2.,
                    ..Layout::column()
                },
            );
            words(w, col, &c.name, Typography::Emphasis, false);
            let subtitle = c
                .chat
                .clone()
                .unwrap_or_else(|| format!("{} members", c.members));
            words(w, col, &subtitle, Typography::Caption, false);
            tag(w, face, &c.count.to_string(), Typography::Caption);
            s.actions.insert(id, Action::Select(c.id.clone()));
        }
    }
    if s.actions.is_empty() {
        words(
            w,
            s.list,
            if !s.filter.is_empty() {
                "No matching channels"
            } else if !s.loaded && s.error.is_none() {
                "Loading channels…"
            } else {
                "No channels yet"
            },
            Typography::Secondary,
            true,
        );
    }
    let threads = data.threads();
    let thread = match &s.detail_view {
        Detail::Thread(id) => threads.iter().find(|t| t.iter().any(|m| &m.id == id)),
        _ => None,
    };
    let opened = thread.is_some() || (s.detail_view == Detail::Members && data.selected.is_some());
    show(w, s.main, !opened || !s.compact);
    show(w, s.detail, opened);
    w.get_mut::<Layout>(s.detail).unwrap().width = if s.compact {
        Size::Fill
    } else {
        Size::Px(348.)
    };
    if !s.compact {
        visual::plane(w, s.detail, Token::Raised);
    }
    if let Some(c) = data.channel() {
        words(
            w,
            s.header,
            &format!("#  {}", c.name),
            Typography::Title,
            false,
        );
        if c.closed {
            tag(w, s.header, "Archived", Typography::Caption);
        }
        button(
            w,
            s.header,
            s,
            &format!("{} members", c.members),
            Action::Members,
        );
    } else {
        words(w, s.header, "Channels", Typography::Title, false);
    }
    button(w, s.header, s, "Refresh", Action::Refresh);
    if let Some(e) = &s.error {
        words(w, s.feed, e, Typography::Secondary, true);
    }
    if data.older.is_some() {
        button(w, s.feed, s, "Load earlier messages", Action::Older);
    }
    if threads.is_empty() && s.error.is_none() {
        let empty = panel(
            w,
            s.feed,
            Layout {
                width: Size::Fill,
                gap: 8.,
                padding: 12.,
                ..Layout::column()
            },
        );
        if !s.loaded {
            words(w, empty, "Loading messages…", Typography::Secondary, false);
        } else if data.channel().is_none() {
            words(w, empty, "No groups yet", Typography::Title, true);
            words(
                w,
                empty,
                "Ask Medousa to put teammates in a named messaging group. Their exchanges will appear here, separate from your chat.",
                Typography::Secondary,
                true,
            );
        } else {
            words(w, empty, "No messages yet", Typography::Emphasis, true);
            words(
                w,
                empty,
                "Messages between group members will appear here.",
                Typography::Secondary,
                true,
            );
        }
    }
    let mut day = None;
    for t in &threads {
        let m = t[0];
        if day != Some(m.at.date_naive()) {
            day = Some(m.at.date_naive());
            words(
                w,
                s.feed,
                &m.at.format("%A, %B %-d").to_string(),
                Typography::Caption,
                false,
            );
        }
        let text = post(w, s.feed, m);
        if t.len() > 1 {
            let foot = row(w, text, 8.);
            let n = t.len() - 1;
            let title = if n == 1 {
                "1 reply".into()
            } else {
                format!("{n} replies")
            };
            button(w, foot, s, &title, Action::Thread(m.id.clone()));
            words(
                w,
                foot,
                &format!("Last reply {}", t.last().unwrap().at.format("%-I:%M %p")),
                Typography::Caption,
                false,
            );
        }
    }
    if opened {
        words(
            w,
            s.detail_header,
            if thread.is_some() {
                "Thread"
            } else {
                "Members"
            },
            Typography::Emphasis,
            false,
        );
        button(
            w,
            s.detail_header,
            s,
            if s.compact { "Back" } else { "Close" },
            Action::Close,
        );
        if let Some(t) = thread {
            for (i, m) in t.iter().enumerate() {
                if i == 1 {
                    words(w, s.replies, "Replies", Typography::Caption, false);
                }
                post(w, s.replies, m);
            }
        } else {
            for name in &data.members {
                let r = row(w, s.replies, 10.);
                Avatar::mount(w, r, UiId(1), AvatarProps::new(name).size(28.)).unwrap();
                words(w, r, name, Typography::Label, true);
            }
        }
    }
    if s.jump {
        w.get_mut::<Scroll>(s.feed).unwrap().offset[1] = f32::MIN;
        s.jump = !s.loaded;
    }
    s.snapshot = data;
}
fn post(w: &mut World, p: Entity, m: &Post) -> Entity {
    let row_host = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            gap: 10.,
            ..Layout::row()
        },
    );
    Avatar::mount(w, row_host, UiId(1), AvatarProps::new(&m.from).size(32.)).unwrap();
    let content = panel(
        w,
        row_host,
        Layout {
            width: Size::Fill,
            gap: 5.,
            ..Layout::column()
        },
    );
    let head = row(w, content, 6.);
    words(
        w,
        head,
        &format!("{}  →  {}", m.from, m.to),
        Typography::Emphasis,
        true,
    );
    tag(
        w,
        head,
        &m.at.format("%-I:%M %p").to_string(),
        Typography::Caption,
    );
    let body = words(w, content, &m.body, Typography::Reading, true);
    let text = m.body.clone();
    crate::menus::attach(w, body, move |_| {
        crate::menus::Menu::default().item("Copy message", {
            let text = text.clone();
            move |world| crate::menus::copy(world, text)
        })
    });
    if m.status != "delivered" {
        let label = match m.status.as_str() {
            "queued" | "delivering" => "Sending…",
            "failed" => "Not delivered",
            _ => "Delivery unconfirmed",
        };
        words(w, content, label, Typography::Caption, false);
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Page {
        let messages=[
            ("a",None,"Environment","Lighting","The new street lamps are in the market scene. Can you check the falloff on the wet pavement?"),
            ("b",None,"Lighting","Environment","I’ll keep the shop signs warm and bring down the reflections by the station."),
            ("c",Some("a"),"Lighting","Environment","The amber spill looks good. The last lamp reaches across the whole intersection."),
            ("d",Some("c"),"Environment","Lighting","I shortened the radius on that one. Ready for another look."),
            ("e",None,"Camera","Environment","Can we keep the space above the taxi rank clear for the opening shot?"),
        ].into_iter().enumerate().map(|(i,(id,parent,from,to,body))|Post{
            id:id.into(),parent:parent.map(String::from),from:from.into(),to:to.into(),body:body.into(),
            at:format!("2026-12-28T17:0{i}:00-07:00").parse().unwrap(),status:"delivered".into()
        }).collect();
        Page {
            channels: [
                "night-market",
                "character-art",
                "sound-design",
                "first-playable",
            ]
            .into_iter()
            .enumerate()
            .map(|(i, name)| Channel {
                id: name.into(),
                name: name.into(),
                chat: Some("Tokyo Midnight".into()),
                closed: i == 3,
                count: [5, 11, 7, 23][i],
                members: 3,
            })
            .collect(),
            selected: Some("night-market".into()),
            messages,
            members: vec!["Environment".into(), "Lighting".into(), "Camera".into()],
            older: None,
        }
    }
    fn app() -> App {
        let mut app = crate::ui::app();
        app.world_mut().insert_resource(Viewport::new(1200., 850.));
        app.update();
        crate::surfaces::select(app.world_mut(), SurfaceId::Board);
        let command = take_commands(app.world_mut()).pop().unwrap();
        apply(
            app.world_mut(),
            Update {
                command,
                result: Ok(sample()),
            },
        );
        app.update();
        app
    }
    #[test]
    fn thread_groups_nested_replies_and_resists_late_refresh() {
        let mut app = app();
        let w = app.world_mut();
        let s = w.resource_mut::<Option<State>>().unwrap().as_mut().unwrap();
        assert_eq!(
            s.snapshot
                .threads()
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>(),
            [3, 1, 1]
        );
        let id = *s
            .actions
            .iter()
            .find(|(_, a)| matches!(a, Action::Thread(_)))
            .unwrap()
            .0;
        action(w, &HostIntent::Command(id));
        app.update();
        let s = app
            .world_mut()
            .resource_mut::<Option<State>>()
            .unwrap()
            .as_mut()
            .unwrap();
        assert!(matches!(s.detail_view, Detail::Thread(_)));
        s.request(None);
        let old = s.queued.take().unwrap();
        s.handle(Action::Select("character-art".into()));
        s.update(Update {
            command: old,
            result: Ok(sample()),
        });
        assert_eq!(s.snapshot.selected.as_deref(), Some("character-art"));
        assert!(s.snapshot.messages.is_empty());
        assert!(s.detail_view == Detail::None);
    }
    #[test]
    fn historical_rows_survive_poll_and_do_not_duplicate() {
        let mut p = sample();
        let mut newest = p.clone();
        newest.messages.drain(0..2);
        newest.older = Some(3);
        let mut older = p.clone();
        older.messages.truncate(2);
        let mut view = newest.clone();
        view.merge(older, true);
        view.merge(newest, false);
        assert!(view.matches_latest(&p));
        assert_eq!(view, p);
        p.messages.remove(0);
        assert_eq!(p.threads().len(), 3);
    }
    #[test]
    #[ignore = "Offscreen board preview"]
    fn render_board() {
        let mut a = app();
        crate::ui::visual_tests::render_sized(&mut a, "../target/board-main", 1200, 810);
        let s = a
            .world_mut()
            .resource_mut::<Option<State>>()
            .unwrap()
            .as_mut()
            .unwrap();
        s.handle(Action::Thread("a".into()));
        crate::ui::visual_tests::render_sized(&mut a, "../target/board-thread", 1280, 820);
        crate::ui::visual_tests::render_sized_as(&mut a, "../target/board-narrow", 760, 760, false);
    }
}
