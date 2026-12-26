//! System notifications. Workshops decide what is worth saying and write it;
//! this presents each one once, under this device's choices, and opens what it
//! is about when clicked. Reminders and messages from connected devices are
//! noticed here, since workshops only list them.
use crate::{
    multiplexer_storage::{Store, load},
    routing::qualify,
    surfaces::{self, SurfaceId},
    workshops,
};
use chrono::{DateTime, Local, Utc};
use futures_util::StreamExt;
use medousa_sdk::{MedousaClient, operations as ops};
use medousa_types::{
    CalendarEvent, CalendarListQuery, HomeNotificationIntent, HomeNotificationKind,
};
use rndr_core::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

#[cfg(target_os = "macos")]
#[path = "notifications_macos.rs"]
mod platform;
#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;
    pub fn install(_: feed::Sender<Incoming>) -> Access {
        Access::Unsupported
    }
    pub fn present(_: &Notice, _: feed::Sender<Incoming>) {}
    pub fn in_front() -> bool {
        false
    }
    pub fn check(_: feed::Sender<Incoming>) {}
    pub fn open_settings() {}
}

/// Remembered so nothing is shown twice, even across launches.
const SHOWN: usize = 512;
/// The workshop says something at least every 30 seconds.
const SILENT: Duration = Duration::from_secs(100);
const PEERS: Duration = Duration::from_secs(20);
const REMINDERS: Duration = Duration::from_secs(30);
/// Checks between reads of the calendar.
const CALENDAR_EVERY: u32 = 4;
/// A reminder missed by longer than this is no longer news.
const LATE: chrono::Duration = chrono::Duration::minutes(15);
/// How long a click waits for its workshop to connect.
const OPENING: Duration = Duration::from_secs(45);

/// What can be turned off. Stopped turns and scheduled results always show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Turns,
    Input,
    Peers,
    Reminders,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Choices {
    turns: bool,
    input: bool,
    peers: bool,
    reminders: bool,
}
impl Default for Choices {
    /// As medousa-home starts out.
    fn default() -> Self {
        Self {
            turns: false,
            input: true,
            peers: true,
            reminders: true,
        }
    }
}
impl Choices {
    pub fn on(&self, category: Category) -> bool {
        match category {
            Category::Turns => self.turns,
            Category::Input => self.input,
            Category::Peers => self.peers,
            Category::Reminders => self.reminders,
        }
    }
}

/// Whether this device can show notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// Not asked yet: the first notification asks.
    Unasked,
    Allowed,
    /// Turned off for Medousa in the system's settings.
    Denied,
    /// Run from a terminal, outside the app bundle the system knows.
    Unbundled,
    /// Not on this platform yet.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Unsupported,
}

/// What a click opens. It travels with the notification, so one left over
/// from an earlier launch still works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Target {
    owner: String,
    place: Place,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Place {
    /// A conversation, as its workshop names it.
    Chat(String),
    Peers,
    Calendar,
    /// Nothing more than Medousa itself.
    App,
}

#[derive(Clone, Debug)]
pub(crate) struct Notice {
    /// The same for the same news, however often it is heard.
    id: String,
    /// `None` always shows.
    category: Option<Category>,
    title: String,
    body: String,
    target: Target,
}

#[derive(Clone, Debug)]
pub(crate) enum Incoming {
    Notice(Notice),
    /// A click, with the target its notification carried.
    Clicked(String),
    Access(Access),
}
impl Event for Incoming {}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    choices: Choices,
    shown: Vec<String>,
}

struct Notifications {
    saved: Saved,
    /// Read by the listeners, which needn't ask about what is off.
    choices: Arc<Mutex<Choices>>,
    store: Option<Arc<Store>>,
    access: Access,
    sender: feed::Sender<Incoming>,
    _feed: feed::Feed<Incoming>,
    /// One listener per workshop; dropping its end stops it.
    listeners: HashMap<String, oneshot::Sender<()>>,
    opening: Option<(Target, Instant)>,
    /// Notifications shown, in place of the system's.
    #[cfg(test)]
    fixture: Option<(bool, Vec<Notice>)>,
}

pub fn install(w: &mut World, path: std::path::PathBuf) -> Option<Arc<Store>> {
    let read = load(&path).and_then(|v| {
        v.map(serde_json::from_value::<Saved>)
            .transpose()
            .map_err(|e| e.to_string())
    });
    let (store, saved) = match read {
        Ok(saved) => (Some(Arc::new(Store::new(path))), saved.unwrap_or_default()),
        Err(error) => {
            eprintln!("Notification choices were not restored: {error}");
            (None, Saved::default())
        }
    };
    let (feed, sender) = feed::open(w, FeedConfig::queue(256));
    let access = platform::install(sender.clone());
    put(w, saved, store.clone(), access, feed, sender);
    store
}
fn put(
    w: &mut World,
    saved: Saved,
    store: Option<Arc<Store>>,
    access: Access,
    feed: feed::Feed<Incoming>,
    sender: feed::Sender<Incoming>,
) {
    w.insert_resource(Notifications {
        choices: Arc::new(Mutex::new(saved.choices)),
        saved,
        store,
        access,
        sender,
        _feed: feed,
        listeners: HashMap::new(),
        opening: None,
        #[cfg(test)]
        fixture: None,
    });
}
impl Notifications {
    fn save(&self) {
        if let Some(store) = &self.store
            && let Ok(value) = serde_json::to_value(&self.saved)
        {
            store.queue(value);
        }
    }
    fn in_front(&self) -> bool {
        #[cfg(test)]
        if let Some((front, _)) = &self.fixture {
            return *front;
        }
        platform::in_front()
    }
    fn present(&mut self, notice: Notice) {
        #[cfg(test)]
        if let Some((_, shown)) = &mut self.fixture {
            shown.push(notice);
            return;
        }
        platform::present(&notice, self.sender.clone());
    }
}

pub(crate) fn choices(w: &World) -> Choices {
    w.resource::<Notifications>()
        .map(|n| n.saved.choices)
        .unwrap_or_default()
}
pub(crate) fn access(w: &World) -> Access {
    w.resource::<Notifications>()
        .map_or(Access::Unbundled, |n| n.access)
}
pub(crate) fn choose(w: &mut World, category: Category, on: bool) {
    let Some(n) = w.resource_mut::<Notifications>() else {
        return;
    };
    let c = &mut n.saved.choices;
    *match category {
        Category::Turns => &mut c.turns,
        Category::Input => &mut c.input,
        Category::Peers => &mut c.peers,
        Category::Reminders => &mut c.reminders,
    } = on;
    *n.choices.lock().unwrap() = n.saved.choices;
    n.save();
}
/// Settings is on show: the person may have just changed the system's.
pub(crate) fn recheck(w: &World) {
    if let Some(n) = w.resource::<Notifications>() {
        platform::check(n.sender.clone());
    }
}
pub(crate) fn open_system_settings() {
    platform::open_settings();
}

/// Listen to a workshop that just connected, in place of any earlier
/// connection to it.
pub(crate) fn listen(w: &mut World, owner: &str, client: Arc<MedousaClient>) {
    let Some(n) = w.resource_mut::<Notifications>() else {
        return;
    };
    if matches!(n.access, Access::Unbundled | Access::Unsupported) {
        return;
    }
    let (stop, stopped) = oneshot::channel();
    n.listeners.insert(owner.into(), stop);
    let (sender, choices, owner) = (n.sender.clone(), n.choices.clone(), owner.to_owned());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("notification runtime");
        runtime.block_on(async {
            tokio::select! {
                _ = stopped => {}
                _ = async { tokio::join!(
                    intents(&client, &owner, &sender),
                    messages(&client, &owner, &sender, &choices),
                    reminders(&client, &owner, &sender, &choices),
                ) } => {}
            }
        });
    });
}

pub fn tick(w: &mut World) {
    for incoming in events::<Incoming>(w).to_vec() {
        match incoming {
            Incoming::Notice(notice) => receive(w, notice),
            Incoming::Clicked(target) => {
                if let (Ok(target), Some(n)) = (
                    serde_json::from_str(&target),
                    w.resource_mut::<Notifications>(),
                ) {
                    n.opening = Some((target, Instant::now() + OPENING));
                }
            }
            Incoming::Access(access) => {
                let n = w.resource_mut::<Notifications>().unwrap();
                if n.access != access {
                    n.access = access;
                    crate::settings::redraw(w);
                }
            }
        }
    }
    open(w);
}

fn receive(w: &mut World, notice: Notice) {
    // A workshop taken off this device's list has nothing more to say here.
    let known = workshops::browse_sources(w)
        .iter()
        .any(|s| s.owner.as_ref() == Some(&notice.target.owner));
    let seen = on_screen(w, &notice.target);
    let Some(n) = w.resource_mut::<Notifications>() else {
        return;
    };
    let wanted = notice.category.is_none_or(|c| n.saved.choices.on(c));
    let key = format!("{}\n{}", notice.target.owner, notice.id);
    if !known || !wanted || n.saved.shown.contains(&key) {
        return;
    }
    n.saved.shown.push(key);
    let extra = n.saved.shown.len().saturating_sub(SHOWN);
    n.saved.shown.drain(..extra);
    n.save();
    if !(seen && n.in_front()) {
        n.present(notice);
    }
}
/// Whether the person is already looking at it, if Medousa is in front.
fn on_screen(w: &World, target: &Target) -> bool {
    match &target.place {
        Place::Chat(session) => crate::ui::chat_on_screen(w, &qualify(&target.owner, session)),
        Place::Peers => {
            surfaces::effective(w) == SurfaceId::Peers
                && workshops::binding(w, SurfaceId::Peers)
                    .is_some_and(|b| b.authority == target.owner)
        }
        Place::Calendar | Place::App => false,
    }
}

/// Go where a click asked, once its workshop is connected.
fn open(w: &mut World) {
    let Some(n) = w.resource_mut::<Notifications>() else {
        return;
    };
    let Some((target, until)) = n.opening.take() else {
        return;
    };
    let surface = match target.place {
        Place::Chat(_) => SurfaceId::Chat,
        Place::Peers => SurfaceId::Peers,
        Place::Calendar => SurfaceId::Calendar,
        Place::App => return,
    };
    if workshops::commands(w, &target.owner).is_none() {
        if Instant::now() < until {
            w.resource_mut::<Notifications>().unwrap().opening = Some((target, until));
        }
        return;
    }
    if let Place::Chat(session) = &target.place {
        surfaces::select(w, surface);
        if surfaces::active(w) == surface {
            crate::ui::open_chat(w, qualify(&target.owner, session));
        }
    } else if workshops::navigate_binding(w, surface, &target.owner) {
        surfaces::select(w, surface);
    }
}

// What the listeners hear, off the window's thread.

/// Follow what the workshop announces, reconnecting for as long as it is ours.
async fn intents(client: &MedousaClient, owner: &str, sender: &feed::Sender<Incoming>) {
    /// The rest of the frame is the workshop's board, which isn't needed.
    #[derive(Deserialize)]
    struct Frame {
        #[serde(default)]
        notification: Option<HomeNotificationIntent>,
    }
    let first = Duration::from_secs(2);
    let mut wait = first;
    loop {
        let path = format!("{}?feed_tail_limit=1", ops::WORKSPACE_STREAM_GET.path);
        let bytes = client.transport().stream_sse(client.base_url(), path);
        let mut lines = medousa_sdk::streaming::SseLineStream::new(bytes);
        while let Ok(Some(Ok(line))) = tokio::time::timeout(SILENT, lines.next()).await {
            wait = first;
            if let Ok(Frame {
                notification: Some(intent),
            }) = serde_json::from_str(&line)
            {
                let session = match &intent.session_id {
                    Some(session) => Some(session.clone()),
                    None => conversation(client, &intent).await,
                };
                let _ = sender.try_send(Incoming::Notice(announced(owner, intent, session)));
            }
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}
/// Announcements name a turn or a piece of work, not its conversation.
async fn conversation(client: &MedousaClient, intent: &HomeNotificationIntent) -> Option<String> {
    let id = intent
        .card_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or(&intent.subject_id);
    let path = ops::TURNS_BY_TURN_ID_GET
        .path
        .replace("{turn_id}", &urlencoding::encode(id));
    let find = async {
        if let Ok(turn) = client.http().get::<Value>(&path).await
            && let Some(session) = turn["session_id"].as_str()
        {
            return Some(session.to_owned());
        }
        client.workspace().get_card(id).await.ok()?.session_id
    };
    tokio::time::timeout(Duration::from_secs(10), find)
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
}
fn announced(owner: &str, intent: HomeNotificationIntent, session: Option<String>) -> Notice {
    Notice {
        id: intent.notification_id,
        category: match intent.kind {
            HomeNotificationKind::FatalTurn | HomeNotificationKind::ScheduledDelivery => None,
            HomeNotificationKind::TurnUpdate => Some(Category::Turns),
            HomeNotificationKind::NeedsInput => Some(Category::Input),
        },
        title: intent.title,
        body: intent.body,
        target: Target {
            owner: owner.into(),
            place: session.map_or(Place::App, Place::Chat),
        },
    }
}

async fn messages(
    client: &Arc<MedousaClient>,
    owner: &str,
    sender: &feed::Sender<Incoming>,
    choices: &Mutex<Choices>,
) {
    let service = medousa_desktop_host::peers::PeerService::new(client.clone());
    let mut seen = None;
    loop {
        if !choices.lock().unwrap().peers {
            // Turned on later, it starts from what is new then.
            seen = None;
        } else if let Ok(snapshot) = service.snapshot().await {
            for notice in arrived(owner, &snapshot.messages, &mut seen) {
                let _ = sender.try_send(Incoming::Notice(notice));
            }
        }
        tokio::time::sleep(PEERS).await;
    }
}
/// Unread messages that weren't there last time. The first look only learns
/// what is already there.
fn arrived(owner: &str, messages: &[Value], seen: &mut Option<HashSet<String>>) -> Vec<Notice> {
    let text = |m: &Value, key: &str| m[key].as_str().unwrap_or_default().trim().to_owned();
    let now: HashSet<_> = messages.iter().map(|m| text(m, "id")).collect();
    let Some(before) = seen.replace(now) else {
        return vec![];
    };
    messages
        .iter()
        .filter(|m| crate::peers::unread(m))
        .filter_map(|m| {
            let id = text(m, "id");
            if id.is_empty() || before.contains(&id) {
                return None;
            }
            let body = match m["kind"].as_str() {
                Some("review_request") => "Asked for a review".into(),
                Some("bring_home") => "Brought home".into(),
                _ => match text(m, "body") {
                    body if body.is_empty() => "Shared attachment".into(),
                    body => shorten(&body),
                },
            };
            let from = text(m, "fromName");
            Some(Notice {
                id: format!("peer:{id}"),
                category: Some(Category::Peers),
                title: if from.is_empty() {
                    "New message".into()
                } else {
                    from
                },
                body,
                target: Target {
                    owner: owner.into(),
                    place: Place::Peers,
                },
            })
        })
        .collect()
}
fn shorten(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 120 {
        return line;
    }
    format!("{}…", line.chars().take(119).collect::<String>())
}

async fn reminders(
    client: &MedousaClient,
    owner: &str,
    sender: &feed::Sender<Incoming>,
    choices: &Mutex<Choices>,
) {
    let mut events = vec![];
    let mut checks = 0;
    loop {
        if choices.lock().unwrap().reminders {
            let now = Utc::now();
            if checks % CALENDAR_EVERY == 0 {
                // Far enough ahead for a reminder weeks before its event.
                let query = CalendarListQuery {
                    from: Some(now - chrono::Duration::hours(1)),
                    to: Some(now + chrono::Duration::days(32)),
                    path: None,
                };
                // Keep the last answer while the workshop can't be reached.
                if let Ok(listed) = client.calendar().list_events(&query).await {
                    events = listed.events;
                }
            }
            checks += 1;
            for notice in due(owner, &events, now) {
                let _ = sender.try_send(Incoming::Notice(notice));
            }
        } else {
            checks = 0;
        }
        tokio::time::sleep(REMINDERS).await;
    }
}
/// Reminders whose moment has come. They stay due for a while, so a missed
/// check still delivers; each is only shown once.
fn due(owner: &str, events: &[CalendarEvent], now: DateTime<Utc>) -> Vec<Notice> {
    let mut out = vec![];
    for event in events {
        for alarm in &event.alarms {
            let minutes = i64::from(alarm.trigger_minutes_before);
            let Some(at) = chrono::Duration::try_minutes(minutes)
                .filter(|_| minutes > 0)
                .and_then(|before| event.dtstart.checked_sub_signed(before))
            else {
                continue;
            };
            if now < at || now - at > LATE {
                continue;
            }
            out.push(Notice {
                id: format!("reminder:{}:{minutes}:{}", event.uid, at.timestamp()),
                category: Some(Category::Reminders),
                title: if event.summary.trim().is_empty() {
                    "Upcoming event".into()
                } else {
                    event.summary.trim().into()
                },
                body: starts(event, now),
                target: Target {
                    owner: owner.into(),
                    place: Place::Calendar,
                },
            });
        }
    }
    out
}
fn starts(event: &CalendarEvent, now: DateTime<Utc>) -> String {
    if event.all_day {
        // Whole days are dates, whatever zone this device is in.
        return format!("All day {}", event.dtstart.format("%A, %B %-d"));
    }
    let (start, now) = (
        event.dtstart.with_timezone(&Local),
        now.with_timezone(&Local),
    );
    let time = start.format("%-I:%M %p");
    match (start.date_naive() - now.date_naive()).num_days() {
        0 => format!("Today at {time}"),
        1 => format!("Tomorrow at {time}"),
        _ => format!("{} at {time}", start.format("%A, %B %-d")),
    }
}

/// In place of the system's, for tests of what uses it.
#[cfg(test)]
pub(crate) fn fixture(w: &mut World, access: Access) {
    let (feed, sender) = feed::open(w, FeedConfig::queue(64));
    put(w, Saved::default(), None, access, feed, sender);
    w.resource_mut::<Notifications>().unwrap().fixture = Some((false, vec![]));
}
#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
