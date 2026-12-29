//! Attach-only SDK transport for the native chat host.
//! Projection and execution state belong to app-core; this module only moves wire facts.
#[path = "collaboration_transport.rs"]
mod collaboration_transport;
#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
#[path = "thread_reply.rs"]
pub(crate) mod thread_reply;
use futures_util::StreamExt;
use medousa_sdk::{HttpTransport, MedousaClient};
use medousa_types::{
    ActiveSessionTurn, AgentModeId, AgentModeScope, CreateSessionRequest, InteractiveTurnRequest,
    SetSessionAgentModeRequest, TurnStreamEnvelopeV3,
};
use rndr_core::{Event, feed};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::mpsc;

pub enum Command {
    New,
    NewWithMode(AgentModeId),
    List(String),
    RefreshSidebar {
        revision: u64,
        query: String,
        count: usize,
    },
    More {
        query: String,
        cursor: String,
    },
    Rename {
        session: String,
        title: String,
    },
    Delete(String),
    /// Through this entry, or the whole conversation.
    Fork(String, Option<u64>),
    Open(String),
    Refresh(String, u64),
    Attach(String, ActiveSessionTurn),
    Collaboration {
        session: String,
        known: Vec<(String, String)>,
    },
    PeerCollaboration {
        session: String,
        authority: String,
        selected: Option<String>,
    },
    ThreadReply {
        session: String,
        work_id: String,
        message: String,
        nonce: u64,
    },
    Send(Box<InteractiveTurnRequest>),
    Cancel(String),
    SetMode(String, AgentModeId),
}
pub struct Request {
    /// Opaque, stable session route allocated by the UI, not focus order.
    pub generation: u64,
    pub command: Command,
}
#[derive(Clone)]
pub enum Update {
    /// Wake event-driven hosts so selected idle chats can request a bounded read.
    IdleTick,
    History(
        String,
        String,
        Vec<serde_json::Value>,
        Option<ActiveSessionTurn>,
    ),
    IdleHistory {
        session: String,
        revision: u64,
        snapshot: Option<(String, Vec<serde_json::Value>, Option<ActiveSessionTurn>)>,
    },
    SettledHistory(
        String,
        String,
        Vec<serde_json::Value>,
        String,
        Option<ActiveSessionTurn>,
    ),
    Collaboration {
        session: String,
        result: Result<Vec<medousa_types::WorkCardDetail>, String>,
    },
    CollaborationPage {
        session: String,
        rows: Vec<medousa_types::WorkCardDetail>,
    },
    PeerPage {
        session: String,
        rows: Vec<medousa_types::coordination::PeerProposalReviewRecord>,
    },
    PeerCollaboration {
        session: String,
        result: Result<crate::ui::collaboration::peers::Reading, String>,
    },
    PeerStream {
        session: String,
        key: String,
        event: Result<TurnStreamEnvelopeV3, String>,
    },
    ThreadReply {
        session: String,
        work_id: String,
        nonce: u64,
        result: Result<(), String>,
    },
    WaitingForChat,
    StreamQuiet(String),
    ChatStillBusy,
    Admitted(String, String),
    Stream(TurnStreamEnvelopeV3),
    Defaults(Box<medousa_types::TuiDefaults>),
    Models(Vec<(String, String)>),
    SessionFamily(SessionFamily),
    SidebarSnapshot {
        revision: u64,
        query: String,
        summaries: Vec<medousa_types::SessionHistorySummary>,
    },
    Sessions(Vec<(String, String)>),
    ChatListFailed {
        query: String,
        revision: Option<u64>,
    },
    SessionsPage {
        query: String,
        rows: Vec<(String, String)>,
        summaries: Vec<medousa_types::SessionHistorySummary>,
        cursor: Option<String>,
        append: bool,
    },
    Renamed {
        session: String,
        title: String,
    },
    Deleted(String),
    Forked {
        source: String,
        session: String,
    },
    Mode(String),
    Modes(Vec<(String, String, bool)>),
    Notice(String),
    Failure(String),
    Unavailable(String),
}
/// A complete read of one owner's recorded execution-chat bindings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFamily {
    pub parent: String,
    pub title: String,
    pub children: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct Reply {
    pub generation: u64,
    pub update: Update,
}
impl Event for Reply {}
/// A backend has one immutable owning authority for its entire lifetime.
#[derive(Clone)]
pub(crate) struct Sink {
    tx: feed::Sender<Reply>,
    pub(crate) authority: String,
    catalog_route: u64,
}
impl From<feed::Sender<Reply>> for Sink {
    fn from(tx: feed::Sender<Reply>) -> Self {
        Self {
            tx,
            authority: String::new(),
            catalog_route: 0,
        }
    }
}
impl Sink {
    pub(crate) fn new(tx: feed::Sender<Reply>, authority: String, catalog_route: u64) -> Self {
        Self {
            tx,
            authority,
            catalog_route,
        }
    }
    pub(crate) fn send(&self, mut reply: Reply) -> Result<(), ()> {
        let qualify = |s: &mut String| *s = crate::routing::qualify(&self.authority, s);
        match &mut reply.update {
            Update::History(session, authority, ..)
            | Update::SettledHistory(session, authority, ..) => {
                if !self.authority.is_empty() && *authority != self.authority {
                    reply.update = Update::Failure(
                        "Workshop authority changed. Reconnect explicitly; no data was redirected."
                            .into(),
                    );
                } else {
                    qualify(session);
                }
            }
            Update::IdleHistory {
                session, snapshot, ..
            } => {
                if snapshot.as_ref().is_some_and(|(authority, ..)| {
                    !self.authority.is_empty() && *authority != self.authority
                }) {
                    *snapshot = None;
                }
                qualify(session);
            }
            Update::Collaboration { session, .. }
            | Update::CollaborationPage { session, .. }
            | Update::PeerPage { session, .. }
            | Update::PeerCollaboration { session, .. }
            | Update::PeerStream { session, .. }
            | Update::ThreadReply { session, .. }
            | Update::Renamed { session, .. }
            | Update::Deleted(session) => qualify(session),
            Update::Forked { source, session } => {
                qualify(source);
                qualify(session);
            }
            Update::SessionFamily(family) => {
                qualify(&mut family.parent);
                for (child, _) in &mut family.children {
                    qualify(child);
                }
            }
            Update::Sessions(rows) => {
                for (session, _) in rows {
                    qualify(session);
                }
            }
            Update::SessionsPage { rows, .. } => {
                for (session, _) in rows {
                    qualify(session);
                }
            }
            _ => {}
        }
        if let Update::SessionsPage { summaries, .. } | Update::SidebarSnapshot { summaries, .. } =
            &mut reply.update
        {
            for row in summaries {
                qualify(&mut row.session_id);
                if let Some(parent) = row
                    .sidebar
                    .as_mut()
                    .and_then(|facts| facts.parent_session_id.as_mut())
                {
                    qualify(parent);
                }
            }
        }
        self.tx.send(reply).map_err(|_| ())
    }
}
fn emit(tx: &Sink, generation: u64, update: Update) -> bool {
    tx.send(Reply { generation, update }).is_ok()
}
impl Command {
    pub(crate) fn session_owner(&self) -> Option<String> {
        let session = match self {
            Self::Open(s)
            | Self::Refresh(s, _)
            | Self::Attach(s, _)
            | Self::Delete(s)
            | Self::Fork(s, _)
            | Self::SetMode(s, _) => s,
            Self::Rename { session, .. }
            | Self::Collaboration { session, .. }
            | Self::PeerCollaboration { session, .. }
            | Self::ThreadReply { session, .. } => session,
            Self::Send(request) => &request.session_id,
            _ => return None,
        };
        crate::routing::SessionKey::parse(session).map(|k| k.authority)
    }
    pub(crate) fn into_wire(mut self, authority: &str) -> Result<Self, String> {
        let session = match &mut self {
            Self::Open(s)
            | Self::Refresh(s, _)
            | Self::Attach(s, _)
            | Self::Delete(s)
            | Self::Fork(s, _)
            | Self::SetMode(s, _) => Some(s),
            Self::Rename { session, .. }
            | Self::Collaboration { session, .. }
            | Self::PeerCollaboration { session, .. }
            | Self::ThreadReply { session, .. } => Some(session),
            Self::Send(request) => Some(&mut request.session_id),
            _ => None,
        };
        if let Some(session) = session {
            *session = crate::routing::checked_wire(authority, session)?;
        }
        Ok(self)
    }
}

pub fn client(origin: &str, data_dir: &std::path::Path) -> Result<MedousaClient, String> {
    let origin = medousa_desktop_host::connection::local_url(origin)?;
    // Same first-party local boundary as Tauri. Load only: never provision,
    // rotate, copy, or persist credentials. No pairing or remote fallback.
    let secret = medousa_local_credential::load_home_local_secret(data_dir)
        .map_err(|_| "Couldn't sign in to this workshop on this Mac. Make sure the workshop is running and uses this Mac's Medousa data folder.".to_string())?;
    let mut auth = reqwest::header::HeaderValue::from_str(&format!("Bearer {}", secret.token()))
        .map_err(|_| "Invalid local credential".to_string())?;
    auth.set_sensitive(true);
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::AUTHORIZATION, auth);
    let http = reqwest::Client::builder()
        .default_headers(headers)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(5))
        .read_timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|_| "Could not initialize HTTP transport")?;
    Ok(MedousaClient::with_transport(
        Arc::new(HttpTransport::with_client(http)),
        origin.to_string(),
    ))
}

// SDK stream URLs are relative to the authenticated local origin. Reject
// traversal and URL forms that could escape it before the SDK sees them.
pub(crate) fn stream_path<'a>(path: &'a str, origin: &str) -> Result<&'a str, ()> {
    // Never follow a ticket's advertised host: a local daemon can advertise its
    // LAN listener even when this client attached on loopback. Normalize only
    // the canonical interactive route back onto our authenticated SDK origin.
    let path = if path.starts_with('/') {
        path
    } else if let Some(relative) = path.strip_prefix(origin.trim_end_matches('/')) {
        relative
    } else {
        let url = reqwest::Url::parse(path).map_err(|_| ())?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(());
        }
        let (_, authority_and_path) = path.split_once("://").ok_or(())?;
        let start = authority_and_path.find('/').ok_or(())?;
        let relative = &authority_and_path[start..];
        let id = relative
            .strip_prefix("/v1/interactive/turn/")
            .and_then(|p| p.strip_suffix("/stream"))
            .ok_or(())?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(());
        }
        relative
    };
    if !path.starts_with("/v1/")
        || path.contains(['\\', '#', '?'])
        || path.contains("://")
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || path.contains('%')
    {
        return Err(());
    }
    Ok(path)
}

/// A steer can be queued before the daemon fails to persist its transcript.
/// Treat every unconfirmed response as unknown, redact errors, and never replay.
async fn thread_reply(
    client: &MedousaClient,
    session: &str,
    work_id: &str,
    message: &str,
) -> Result<(), String> {
    const UNKNOWN: &str = "Reply delivery is unconfirmed. Refresh the thread before sending again; it may already have been queued. No automatic retry was made.";
    if session.trim().is_empty() || work_id.trim().is_empty() || message.trim().is_empty() {
        return Err("A conversation, active work item, and nonempty reply are required.".into());
    }
    let path = medousa_sdk::operations::SESSIONS_BY_SESSION_ID_WORKSHOP_STEER_POST
        .path
        .replace("{session_id}", &urlencoding::encode(session));
    let value: serde_json::Value = client
        .http()
        .post(
            &path,
            &serde_json::json!({"work_id": work_id, "message": message}),
        )
        .await
        .map_err(|_| UNKNOWN.to_string())?;
    // WorkshopSteerOutput::Queued is untagged: ok, exact work id, queue
    // count, and optional speaker identity. `ok` alone is not a receipt.
    if value.get("ok").and_then(|v| v.as_bool()) == Some(true)
        && value.get("work_id").and_then(|v| v.as_str()) == Some(work_id)
        && value
            .get("queued")
            .and_then(|v| v.as_u64())
            .is_some_and(|n| n > 0)
        && value
            .get("speaker_profile_id")
            .is_some_and(|v| v.is_null() || v.is_string())
    {
        Ok(())
    } else {
        Err(UNKNOWN.into())
    }
}

async fn sessions(
    client: &MedousaClient,
    query: &str,
    cursor: Option<&str>,
) -> Result<Update, medousa_sdk::SdkError> {
    let query = query.trim();
    let page = client
        .sessions()
        .list_page(&medousa_types::SessionHistoryListRequest {
            limit: Some(100),
            include_sidebar: Some(true),
            q: (!query.is_empty()).then(|| query.to_owned()),
            cursor: cursor.map(str::to_owned),
            ..Default::default()
        })
        .await?;
    let summaries = page.sessions;
    let rows = summaries
        .iter()
        .map(|session| (session.session_id.clone(), session_label(session)))
        .collect();
    Ok(Update::SessionsPage {
        query: query.into(),
        rows,
        summaries,
        cursor: page.next_cursor,
        append: cursor.is_some(),
    })
}

/// The name this native app gave every new chat before the workshop could
/// name it from its first message. Such chats read as unnamed.
pub(crate) const LEGACY_DEFAULT_NAME: &str = "Today";
/// A chat's name, or for an unnamed one, the start of its first line.
pub(crate) fn session_label(session: &medousa_types::SessionHistorySummary) -> String {
    session
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != LEGACY_DEFAULT_NAME)
        .map(str::to_owned)
        .or_else(|| short_title(&session.preview))
        .unwrap_or_else(|| session.session_id.clone())
}
/// The first line of some text, without markdown marks, at most 48 characters:
/// the same length the workshop uses when it names a chat.
pub(crate) fn short_title(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line.replace("**", "").replace("__", "").replace('`', "");
    let line = line.trim_start_matches(['#', '>', '-', '*', ' ']).trim();
    if line.is_empty() {
        return None;
    }
    let mut short: String = line.chars().take(48).collect();
    if short.len() < line.len() {
        short = short.trim_end().to_owned();
        short.push('…');
    }
    Some(short)
}

fn discover_page(update: &Update, pages: &mpsc::UnboundedSender<Vec<(String, String)>>) {
    if let Update::SessionsPage {
        rows,
        query,
        summaries,
        ..
    } = update
        && query.is_empty()
        && !rows.is_empty()
    {
        let projected: std::collections::HashSet<_> = summaries
            .iter()
            .filter(|s| s.sidebar.is_some())
            .map(|s| &s.session_id)
            .collect();
        let legacy: Vec<_> = rows
            .iter()
            .filter(|(id, _)| !projected.contains(id))
            .cloned()
            .collect();
        if !legacy.is_empty() {
            let _ = pages.send(legacy);
        }
    }
}

async fn discover_families(
    client: Arc<MedousaClient>,
    tx: Sink,
    mut pages: mpsc::UnboundedReceiver<Vec<(String, String)>>,
) {
    let mut scanned = HashMap::new();
    let mut published = std::collections::HashSet::new();
    while let Some(rows) = pages.recv().await {
        let now = std::time::Instant::now();
        scanned.retain(|_, last: &mut std::time::Instant| last.elapsed().as_secs() < 60);
        let parents: Vec<_> = rows
            .into_iter()
            .filter(|(id, _)| {
                if scanned.contains_key(id) {
                    return false;
                }
                scanned.insert(id.clone(), now);
                true
            })
            .collect();
        let mut reads = futures_util::stream::iter(parents)
            .map(|(parent, title)| {
                let client = &client;
                let authority = &tx.authority;
                async move {
                    let records =
                        crate::ui::collaboration::peers::bound_rows(client, &parent, authority)
                            .await
                            .ok()?;
                    Some(SessionFamily {
                        children: crate::ui::collaboration::peers::children(&records),
                        parent,
                        title,
                    })
                }
            })
            .buffer_unordered(3);
        while let Some(result) = reads.next().await {
            if let Some(family) = result {
                if family.children.is_empty() {
                    if !published.remove(&family.parent) {
                        continue;
                    }
                } else {
                    published.insert(family.parent.clone());
                }
                emit(&tx, tx.catalog_route, Update::SessionFamily(family));
            }
        }
    }
}

async fn fork(
    client: &MedousaClient,
    source: &str,
    through: Option<u64>,
) -> Result<Update, medousa_sdk::SdkError> {
    // Freeze the exact committed range before mutation. No active/live text is
    // copied, and neither derivation nor an unknown admission is auto-replayed.
    let snapshot = client.sessions().history(source).await?;
    let last = snapshot.turns.iter().map(|entry| entry.entry_seq).max();
    let Some(through_entry_seq) = through.or(last) else {
        return Ok(Update::Notice("Cannot fork an empty conversation.".into()));
    };
    static NEXT_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let key = format!(
        "native-fork-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let result = client
        .sessions()
        .derive(
            &medousa_types::DeriveSessionRequest {
                sources: vec![medousa_types::ConversationRangeSelection {
                    session: medousa_types::SessionRef {
                        authority_id: snapshot.authority_id,
                        session_id: medousa_types::SessionId::parse(snapshot.session_id).map_err(
                            |_| {
                                medousa_sdk::SdkError::Serde(
                                    "Invalid history session identifier".into(),
                                )
                            },
                        )?,
                    },
                    after_entry_seq: None,
                    through_entry_seq,
                }],
                intent: "fork".into(),
                target: medousa_types::DeriveSessionTarget {
                    catalog: Some("single".into()),
                    display_name: Some("Forked conversation".into()),
                },
            },
            &key,
        )
        .await?;
    Ok(Update::Forked {
        source: source.into(),
        session: result.session_id,
    })
}

// Deliberately log only operation names and elapsed time, never IDs, prompts,
// credentials or server diagnostics. Debug builds only: history runs on every
// idle refresh and stream settle.
fn timing(operation: &str, started: std::time::Instant) {
    if cfg!(debug_assertions) {
        eprintln!(
            "native backend {operation} elapsed_ms={}",
            started.elapsed().as_millis()
        );
    }
}

async fn history(client: &MedousaClient, id: &str) -> Result<Update, medousa_sdk::SdkError> {
    let started = std::time::Instant::now();
    let result = read_history(client, id).await;
    timing("history", started);
    result
}

async fn read_history(client: &MedousaClient, id: &str) -> Result<Update, medousa_sdk::SdkError> {
    // These routes are not an atomic snapshot. Bracket the read and retry only
    // a bounded number of times if the observed execution changes/settles.
    for _ in 0..3 {
        let before = client.sessions().active_turn(id).await?;
        let history = client.sessions().history(id).await?;
        let active = client.sessions().active_turn(id).await?;
        if before.turn.as_ref().map(|t| &t.turn_id) != active.turn.as_ref().map(|t| &t.turn_id) {
            continue;
        }
        // Forward the full ledger wire contract. ChatCore owns projection,
        // history/live overlap and durable identity, not the transport.
        let turns = history
            .turns
            .into_iter()
            .map(|entry| serde_json::to_value(entry).expect("ledger entry serializes"))
            .collect();
        return Ok(Update::History(
            id.into(),
            history.authority_id.to_string(),
            turns,
            active.turn,
        ));
    }
    Ok(Update::Failure("History changed during three reconciliation attempts. Reload again; sending remains blocked. No atomic snapshot is available.".into()))
}

// New native conversations default to Assistant. Apply the session mode
// before publishing history, which can immediately trigger the first send.
async fn create_chat(
    client: &MedousaClient,
    mode: AgentModeId,
) -> Result<Update, medousa_sdk::SdkError> {
    let session = client
        .sessions()
        .create(&CreateSessionRequest {
            session_id: None,
            catalog: Some("single".into()),
            member_profile_ids: None,
            agent_profile_id: None,
            // Unnamed, so the workshop names it from the first message.
            display_name: None,
        })
        .await?;
    client
        .sessions()
        .set_agent_mode(
            &session.session_id,
            &SetSessionAgentModeRequest {
                mode,
                scope: AgentModeScope::Session,
                task_id: None,
                expires_at_utc: None,
            },
        )
        .await?;
    history(client, &session.session_id).await
}

// Mode metadata is independent of transcript reconciliation. A failed read must
// not make a successfully loaded chat uncertain or replace its live prose.
async fn mode(client: &MedousaClient, session: &str) -> Update {
    match client.sessions().agent_mode(session).await {
        Ok(state) => Update::Mode(state.effective_mode.as_str().into()),
        Err(_) => Update::Notice("Session mode unavailable; reload to retry.".into()),
    }
}

async fn set_mode(client: &MedousaClient, session: &str, mode: AgentModeId) -> Update {
    match client
        .sessions()
        .set_agent_mode(
            session,
            &SetSessionAgentModeRequest {
                mode,
                scope: AgentModeScope::Session,
                task_id: None,
                expires_at_utc: None,
            },
        )
        .await
    {
        // A task lease may override the selected session mode. Always report
        // the server's effective value rather than optimistically echoing input.
        Ok(state) => Update::Mode(state.effective_mode.as_str().into()),
        Err(_) => Update::Notice(
            "Mode change failed; outcome may be unknown. Reload to reconcile before retrying."
                .into(),
        ),
    }
}

async fn settled_history(
    client: &MedousaClient,
    session: &str,
    turn: &str,
    aggregate_text: &str,
) -> Update {
    // A terminal event settles this execution, not the whole conversation. A
    // callback may already own a newer ticket. Never wait for chat-wide idleness.
    for attempt in 0..3 {
        match history(client, session).await {
            Ok(Update::History(id, authority, messages, active)) => {
                // Terminal delivery is not itself proof that the ledger contains
                // the live assistant prose. Keep it until its exact execution is
                // durable (empty/no-prose turns need no assistant ledger entry).
                let durable = aggregate_text.is_empty() || messages.iter().any(|entry| {
                    entry["role"] == "assistant"
                        && entry["content"].as_str() == Some(aggregate_text)
                        && entry["caused_by"]["execution_id"].as_str() == Some(turn)
                });
                if durable {
                    return Update::SettledHistory(id, authority, messages, turn.into(),
                        active.filter(|active| active.turn_id != turn));
                }
                if attempt == 2 {
                    return Update::Failure("Turn completed, but its durable history is not confirmed. Live in-memory text retained; reload before sending.".into());
                }
                tokio::time::sleep(std::time::Duration::from_millis(25 << attempt)).await;
            }
            Ok(other) => return other,
            Err(_) => return Update::Failure("Turn settled, but history reconciliation failed. Live in-memory text retained; reload before sending.".into()),
        }
    }
    unreachable!("bounded settlement reads return an update")
}

// The SDK includes the status and raw response body in Http. Only this
// pre-admission rejection proves the turn never started. Never match on a
// substring, expose diagnostics, or use a worker steer for a parent message.
fn chat_lock_rejected(error: &medousa_sdk::SdkError) -> bool {
    const BUSY: &str = "session already has an active interactive turn";
    let medousa_sdk::SdkError::Http(http) = error else {
        return false;
    };
    let Some(body) = http.strip_prefix("409 Conflict: ") else {
        return false;
    };
    body == BUSY
        || serde_json::from_str::<medousa_types::ApiErrorEnvelope>(body).is_ok_and(|error| {
            error.schema_version == medousa_types::API_ERROR_SCHEMA_VERSION
                && error.code == medousa_types::ERROR_CONFLICT
                && error.message == BUSY
        })
}

// Space out admission attempts. The elapsed-time limit also covers slow
// responses and prevents starting another request after a long suspension.
const CHAT_WAIT_SECONDS: &[u64] = &[1, 2, 4, 5, 5, 5, 5, 2];

async fn start_chat_turn(
    client: &MedousaClient,
    request: &InteractiveTurnRequest,
    out: &Sink,
    generation: u64,
    delays: &[u64],
) -> Option<medousa_types::InteractiveTurnResponse> {
    use std::time::Duration;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut waits = delays.iter().copied().enumerate();
    loop {
        match client.interactive().start_turn(request).await {
            Ok(response) => return Some(response),
            Err(error) if chat_lock_rejected(&error) => {
                let Some((attempt, seconds)) = waits.next() else {
                    break;
                };
                let next = tokio::time::Instant::now() + Duration::from_secs(seconds);
                if next >= deadline {
                    break;
                }
                if attempt == 0 && !emit(out, generation, Update::WaitingForChat) {
                    return None;
                }
                tokio::time::sleep_until(next).await;
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
            }
            Err(_) => {
                emit(out, generation, Update::Failure("Couldn't confirm the workshop received this message. Check the chat before sending it again.".into()));
                return None;
            }
        }
    }
    emit(out, generation, Update::ChatStillBusy);
    None
}

// A quiet stream can be a long tool call. Only a changed ticket and a
// durable result from this exact execution can replace live text without
// TurnCompleted. Never start a turn or resubmit an action from this path.
async fn check_quiet_stream(
    client: &MedousaClient,
    session: &str,
    turn: &str,
) -> Result<Update, medousa_sdk::SdkError> {
    let current = client.sessions().active_turn(session).await?;
    if current.turn.as_ref().is_some_and(|t| t.turn_id == turn) {
        return Ok(Update::StreamQuiet(turn.into()));
    }
    for attempt in 0..3 {
        let update = history(client, session).await?;
        let Update::History(id, authority, entries, active) = update else {
            return Ok(update);
        };
        if active.as_ref().is_some_and(|t| t.turn_id == turn) {
            return Ok(Update::StreamQuiet(turn.into()));
        }
        if entries.iter().any(|entry| {
            entry["role"] == "assistant"
                && entry["caused_by"]["execution_id"].as_str() == Some(turn)
                && entry["answer_state"] != "worker_synthesis"
        }) {
            return Ok(Update::SettledHistory(
                id,
                authority,
                entries,
                turn.into(),
                active,
            ));
        }
        if attempt < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(100 << attempt)).await;
        }
    }
    Ok(Update::Failure(
        "The stream ended without a confirmed result. Live text retained. Reload to check the chat before sending again.".into(),
    ))
}

async fn follow(
    client: Arc<MedousaClient>,
    path: String,
    tx: impl Into<Sink>,
    generation: u64,
    session: String,
) {
    let tx = tx.into();
    let mut path = path;
    loop {
        let stream_path = match stream_path(&path, client.base_url()) {
            Ok(path) => path.to_string(),
            Err(()) => {
                emit(
                    &tx,
                    generation,
                    Update::Failure("Refused non-local stream path".into()),
                );
                return;
            }
        };
        let api = client.interactive();
        let Some(turn) = stream_path
            .strip_prefix("/v1/interactive/turn/")
            .and_then(|path| path.strip_suffix("/stream"))
            .filter(|id| !id.is_empty() && !id.contains('/'))
            .map(str::to_owned)
        else {
            emit(
                &tx,
                generation,
                Update::Failure("Invalid turn stream address".into()),
            );
            return;
        };
        let mut stream = api.stream_reconnecting_v3(&stream_path);
        let mut disconnected = false;
        let mut reattached = false;
        let mut last_seen = 0;
        loop {
            use tokio::time::{Duration, timeout};
            let event = if disconnected {
                tokio::time::sleep(Duration::from_secs(5)).await;
                None
            } else {
                match timeout(Duration::from_secs(15), stream.next()).await {
                    Ok(Some(Ok(event))) => Some(event),
                    Ok(None | Some(Err(_))) => {
                        disconnected = true;
                        None
                    }
                    Err(_) => None,
                }
            };
            let update = if let Some(e) = event {
                // A replacement subscription can replay the earlier journal.
                if e.turn_id != turn || e.seq <= last_seen {
                    continue;
                }
                last_seen = e.seq;
                let terminal = e.event.is_terminal();
                let turn_id = e.turn_id.clone();
                let aggregate_text = match &e.event {
                    medousa_types::TurnStreamEventV3::TurnCompleted { aggregate_text, .. } => {
                        aggregate_text.clone()
                    }
                    _ => String::new(),
                };
                let fatal = matches!(
                    &e.event,
                    medousa_types::TurnStreamEventV3::TurnCompleted {
                        outcome: medousa_types::TurnCompletionOutcomeV3::Fatal,
                        ..
                    }
                );
                if !emit(&tx, generation, Update::Stream(e)) {
                    return;
                }
                if terminal {
                    // User persistence can occur after the initial history read.
                    // Settlement is published after durable assistant persistence;
                    // replace replay with canonical history, including that user.
                    if fatal {
                        // Persistence failure is itself fatal: replacing live text
                        // with incomplete history here would silently erase it.
                        Update::Failure("Fatal turn: durable history may be incomplete. Live in-memory text retained; inspect/copy it before explicitly reloading.".into())
                    } else {
                        settled_history(&client, &session, &turn_id, &aggregate_text).await
                    }
                } else {
                    continue;
                }
            } else {
                match timeout(Duration::from_secs(8), check_quiet_stream(&client, &session, &turn)).await {
                    Ok(Ok(Update::StreamQuiet(id))) => {
                        if !emit(&tx, generation, Update::StreamQuiet(id)) {
                            return;
                        }
                        // After the SDK exhausts its own retries, allow one
                        // fresh read-only attachment to a confirmed live turn.
                        if disconnected && !reattached {
                            stream = api.stream_reconnecting_v3(&stream_path);
                            disconnected = false;
                            reattached = true;
                        }
                        continue;
                    }
                    Ok(Ok(update)) => update,
                    _ if !disconnected => continue,
                    _ => Update::Failure("Stream disconnected and the workshop could not confirm the result. Live text retained. Reload to reconnect.".into()),
                }
            };
            let failed = matches!(&update, Update::SettledHistory(_, _, entries, settled, None)
                if entries.iter().any(|entry| entry["role"] == "assistant"
                    && entry["caused_by"]["execution_id"].as_str() == Some(settled.as_str())
                    && entry["answer_state"] == "failed"));
            let reconciled = matches!(update, Update::SettledHistory(..));
            let next = match &update {
                Update::SettledHistory(_, _, _, _, Some(active)) => Some(active.stream_url.clone()),
                _ => None,
            };
            if !emit(&tx, generation, update) {
                return;
            }
            if reconciled {
                emit(&tx, generation, mode(&client, &session).await);
            }
            if failed {
                emit(
                    &tx,
                    generation,
                    Update::Notice("Turn failed · saved history restored".into()),
                );
            }
            if let Some(next) = next {
                path = next;
                break;
            }
            return;
        }
    }
}

pub fn run(
    origin: String,
    data_dir: PathBuf,
    commands: mpsc::UnboundedReceiver<Request>,
    tx: feed::Sender<Reply>,
) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("network runtime");
    runtime.block_on(async move {
        let tx = Sink::from(tx);
        let client = match client(&origin, &data_dir) {
            Ok(c) => Arc::new(c),
            Err(e) => {
                emit(&tx, 0, Update::Unavailable(e));
                return;
            }
        };
        serve(client, commands, tx).await;
    });
}
pub(crate) async fn serve(
    client: Arc<MedousaClient>,
    mut commands: mpsc::UnboundedReceiver<Request>,
    tx: impl Into<Sink>,
) {
    let tx = tx.into();
    // Independent, read-only catalogs must not serialize startup or gate history.
    // Own these tasks until shutdown rather than detaching network work.
    let mut metadata_tasks = tokio::task::JoinSet::new();
    let (pages, incoming) = mpsc::unbounded_channel();
    let family_reader = if tx.authority.is_empty() {
        None
    } else {
        Some(tokio::spawn(discover_families(
            client.clone(),
            tx.clone(),
            incoming,
        )))
    };
    if tx.authority.is_empty() {
        let client = client.clone();
        let tx = tx.clone();
        let pages = pages.clone();
        metadata_tasks.spawn(async move {
            let started = std::time::Instant::now();
            let initial = sessions(&client, "", None).await.unwrap_or_else(|_| {
                Update::Notice(
                    "Couldn't load your chats. Make sure your workshop is running, then try again."
                        .into(),
                )
            });
            discover_page(&initial, &pages);
            emit(&tx, tx.catalog_route, initial);
            timing("sessions", started);
        });
    }
    {
        let client = client.clone();
        let tx = tx.clone();
        metadata_tasks.spawn(async move {
            let started = std::time::Instant::now();
            // Read-only catalog, never refreshes a provider or sends inference.
            match client
                .http()
                .get::<serde_json::Value>("/v1/models/catalog")
                .await
            {
                Ok(v) => {
                    let models = v["models"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|m| {
                            Some((
                                m["provider"].as_str()?.into(),
                                m["model_id"].as_str()?.into(),
                            ))
                        })
                        .collect();
                    emit(&tx, tx.catalog_route, Update::Models(models));
                }
                Err(_) => {
                    emit(
                        &tx,
                        tx.catalog_route,
                        Update::Notice(
                            "Model catalog unavailable; reconnect this workshop to retry.".into(),
                        ),
                    );
                }
            }
            timing("models", started);
        });
    }
    {
        let client = client.clone();
        let tx = tx.clone();
        metadata_tasks.spawn(async move {
            let started = std::time::Instant::now();
            match client.runtime().agent_modes().await {
                Ok(registry) => {
                    let modes = registry
                        .modes
                        .into_iter()
                        .map(|m| (m.mode.as_str().into(), m.label, m.available))
                        .collect();
                    emit(&tx, tx.catalog_route, Update::Modes(modes));
                }
                Err(_) => {
                    emit(
                        &tx,
                        tx.catalog_route,
                        Update::Notice(
                            "Mode registry unavailable; mode availability could not be confirmed."
                                .into(),
                        ),
                    );
                }
            }
            timing("modes", started);
        });
    }
    {
        let client = client.clone();
        let tx = tx.clone();
        metadata_tasks.spawn(async move {
            // Same workshop record as Tauri and native Settings; never read local
            // files for a remote workshop or gate navigation on this optional read.
            let defaults = client
                .http()
                .get::<medousa_types::TuiDefaults>("/v1/runtime/tui-defaults")
                .await
                .unwrap_or_default();
            emit(&tx, tx.catalog_route, Update::Defaults(Box::new(defaults)));
        });
    }
    // Generation is an opaque UI-owned session route, not a global navigation
    // counter. Background sessions retain their admission/follow and reply route.
    // A UI system tick alone is insufficient when the renderer sleeps without
    // input. The feed wakes it; polling decisions still belong to the selected
    // UI model, not background/open conversations. This timer owns no mutations.
    let idle_wake = {
        let tx = tx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if !emit(&tx, tx.catalog_route, Update::IdleTick) {
                    break;
                }
            }
        })
    };
    let peer_subscriptions = Arc::new(crate::ui::collaboration::peers::Subscriptions::default());
    let mut stream_tasks: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut mode_tasks: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    while let Some(Request {
        generation,
        command,
    }) = commands.recv().await
    {
        let command = match command.into_wire(&tx.authority) {
            Ok(command) => command,
            Err(error) => {
                emit(&tx, generation, Update::Failure(error));
                continue;
            }
        };
        while metadata_tasks.try_join_next().is_some() {}
        stream_tasks.retain(|_, task| !task.is_finished());
        mode_tasks.retain(|_, task| !task.is_finished());
        // A read launched by Open must not overwrite a newer mode mutation in
        // that session. Opening another session must leave this read untouched.
        let mode_session = match &command {
            Command::Open(id) | Command::SetMode(id, _) => Some(id),
            _ => None,
        };
        if let Some(session) = mode_session
            && let Some(task) = mode_tasks.remove(session)
        {
            task.abort();
            let _ = task.await;
        }
        if let Command::Send(request) = &command
            && stream_tasks.contains_key(&request.session_id)
        {
            emit(
                &tx,
                generation,
                Update::Notice(
                    "A turn is already active in this conversation. Cancel or wait before sending."
                        .into(),
                ),
            );
            continue;
        }
        if let Command::Attach(session, turn) = command {
            // The UI acknowledges an idle snapshot only while its transcript
            // revision is still current. Stale reads must not start follows.
            if let std::collections::hash_map::Entry::Vacant(entry) =
                stream_tasks.entry(session.clone())
            {
                entry.insert(tokio::spawn(follow(
                    client.clone(),
                    turn.stream_url,
                    tx.clone(),
                    generation,
                    session,
                )));
            }
            continue;
        }
        if let Command::Refresh(session, revision) = command {
            // Read-only idle reconciliation. Never race our own admission/follow,
            // replay a mutation, or create a second stream subscription.
            let snapshot = if stream_tasks.contains_key(&session) {
                None
            } else {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    history(&client, &session),
                )
                .await
                {
                    Ok(Ok(Update::History(_, authority, turns, active))) => {
                        Some((authority, turns, active))
                    }
                    _ => None, // A transient poll failure must not erase live text.
                }
            };
            if !emit(
                &tx,
                generation,
                Update::IdleHistory {
                    session: session.clone(),
                    revision,
                    snapshot,
                },
            ) {
                break;
            }
            continue;
        }
        if let Command::ThreadReply {
            session,
            work_id,
            message,
            nonce,
        } = command
        {
            let client = client.clone();
            let tx = tx.clone();
            metadata_tasks.spawn(async move {
                let result = thread_reply(&client, &session, &work_id, &message).await;
                emit(
                    &tx,
                    generation,
                    Update::ThreadReply {
                        session,
                        work_id,
                        nonce,
                        result,
                    },
                );
            });
            continue;
        }
        if let Command::Collaboration { session, known } = command {
            let client = client.clone();
            let tx = tx.clone();
            metadata_tasks.spawn(async move {
                let result =
                    collaboration_transport::fetch_progressive(&client, &session, &known, |rows| {
                        emit(
                            &tx,
                            generation,
                            Update::CollaborationPage {
                                session: session.clone(),
                                rows,
                            },
                        );
                    })
                    .await;
                emit(&tx, generation, Update::Collaboration { session, result });
            });
            continue;
        }
        if let Command::PeerCollaboration {
            session,
            authority,
            selected,
        } = command
        {
            peer_subscriptions.select(generation, selected.clone());
            let subscriptions = peer_subscriptions.clone();
            let client = client.clone();
            let tx = tx.clone();
            metadata_tasks.spawn(async move {
                let result = crate::ui::collaboration::peers::fetch_progressive(
                    &client,
                    &session,
                    &authority,
                    selected.as_deref(),
                    |rows| {
                        emit(
                            &tx,
                            generation,
                            Update::PeerPage {
                                session: session.clone(),
                                rows,
                            },
                        );
                    },
                )
                .await;
                // Queue canonical history before any live event, on the same feed.
                emit(
                    &tx,
                    generation,
                    Update::PeerCollaboration {
                        session: session.clone(),
                        result: result.clone(),
                    },
                );
                if let Ok(reading) = &result {
                    subscriptions.attach(generation, session, reading, client, tx);
                }
            });
            continue;
        }
        let list_query = match &command {
            Command::List(query) | Command::More { query, .. } => Some(query.trim().to_owned()),
            _ => None,
        };
        let mutation = matches!(
            command,
            Command::Rename { .. } | Command::Delete(_) | Command::Fork(..)
        );
        let result = match command {
            Command::New => create_chat(&client, AgentModeId::Assistant).await,
            Command::NewWithMode(mode) => create_chat(&client, mode).await,
            Command::RefreshSidebar {
                query,
                count,
                revision,
            } => {
                let client = client.clone();
                let tx = tx.clone();
                metadata_tasks.spawn(async move {
                    let mut summaries = Vec::new();
                    let mut cursor = None;
                    while summaries.len() < count {
                        let request = medousa_types::SessionHistoryListRequest {
                            limit: Some((count - summaries.len()).min(1000)),
                            q: (!query.is_empty()).then(|| query.clone()),
                            cursor: cursor.clone(),
                            include_sidebar: Some(true),
                            ..Default::default()
                        };
                        let Ok(page) = client.sessions().list_page(&request).await else {
                            emit(
                                &tx,
                                generation,
                                Update::ChatListFailed {
                                    query,
                                    revision: Some(revision),
                                },
                            );
                            return;
                        };
                        if page.sessions.is_empty() {
                            break;
                        }
                        summaries.extend(page.sessions);
                        if page.next_cursor.is_none() || page.next_cursor == cursor {
                            break;
                        }
                        cursor = page.next_cursor;
                    }
                    emit(
                        &tx,
                        generation,
                        Update::SidebarSnapshot {
                            query,
                            summaries,
                            revision,
                        },
                    );
                });
                continue;
            }
            Command::List(query) => sessions(&client, &query, None).await,
            Command::More { query, cursor } => sessions(&client, &query, Some(&cursor)).await,
            Command::Rename { session, title } => client
                .sessions()
                .set_display_name(&session, &title)
                .await
                .map(|r| Update::Renamed {
                    session: r.session_id,
                    title: r.display_name,
                }),
            Command::Delete(session) => client
                .sessions()
                .delete(
                    &session,
                    &medousa_types::SessionDeleteQuery {
                        purge_memory: false,
                    },
                )
                .await
                .map(|r| {
                    if r.deleted && r.status == medousa_types::SessionDeletionStatus::Complete {
                        Update::Deleted(r.session_id)
                    } else {
                        Update::Notice(
                            "Deletion is not complete. Reload to reconcile; no automatic retry."
                                .into(),
                        )
                    }
                }),
            Command::Fork(session, through) => fork(&client, &session, through).await,
            Command::Collaboration { .. }
            | Command::PeerCollaboration { .. }
            | Command::ThreadReply { .. } => {
                unreachable!("handled independently above")
            }
            Command::Refresh(..) | Command::Attach(..) => {
                unreachable!("handled independently above")
            }
            Command::Open(id) => history(&client, &id).await,
            Command::SetMode(id, selected) => Ok(set_mode(&client, &id, selected).await),
            Command::Cancel(id) => client
                .sessions()
                .cancel_active_turn(&id)
                .await
                .map(|r| Update::Notice(r.message)),
            Command::Send(request) => {
                let c = client.clone();
                let out = tx.clone();
                stream_tasks.insert(
                    request.session_id.clone(),
                    tokio::spawn(async move {
                        let Some(response) =
                            start_chat_turn(&c, &request, &out, generation, CHAT_WAIT_SECONDS)
                                .await
                        else {
                            return;
                        };
                        emit(
                            &out,
                            generation,
                            Update::Admitted(response.turn_id, request.prompt.clone()),
                        );
                        if let Some(notice) = response.daemon_notice {
                            emit(&out, generation, Update::Notice(notice));
                        }
                        follow(
                            c,
                            response.stream_url,
                            out,
                            generation,
                            request.session_id.clone(),
                        )
                        .await;
                    }),
                );
                continue;
            }
        };
        // Avoid raw server response bodies: they can carry sensitive diagnostics.
        let update = result.unwrap_or_else(|_| {
            if let Some(query) = list_query {
                Update::ChatListFailed { query, revision: None }
            } else if mutation {
                Update::Notice("Session change failed; outcome may be unknown. Reload to reconcile before retrying; no automatic replay.".into())
            } else {
                Update::Failure("Daemon request failed. Check local URL, data directory, authentication and runtime in Medousa.".into())
            }
        });
        let mode_session = match &update {
            Update::History(id, _, _, _) => Some(id.clone()),
            _ => None,
        };
        let resume = match &update {
            Update::History(id, _, _, Some(turn)) => Some((id.clone(), turn.clone())),
            _ => None,
        };
        discover_page(&update, &pages);
        if !emit(&tx, generation, update) {
            break;
        }
        if let Some(session) = mode_session {
            let client = client.clone();
            let tx = tx.clone();
            mode_tasks.insert(
                session.clone(),
                tokio::spawn(async move {
                    emit(&tx, generation, mode(&client, &session).await);
                }),
            );
        }
        if let Some((session, turn)) = resume {
            // Reopening a live session must not replay the same turn through a
            // second subscription, or replace an admission still in flight.
            // The previous follow may have finished during the history read.
            if stream_tasks
                .get(&session)
                .is_none_or(|task| task.is_finished())
            {
                stream_tasks.insert(
                    session.clone(),
                    tokio::spawn(follow(
                        client.clone(),
                        turn.stream_url,
                        tx.clone(),
                        generation,
                        session,
                    )),
                );
            }
        }
    }
    if let Some(reader) = family_reader {
        reader.abort();
        let _ = reader.await;
    }
    idle_wake.abort();
    let _ = idle_wake.await;
    // Shutdown cancels every owned stream/admission, never the daemon's turns.
    // As with startup catalogs, drain independent read-only mode metadata.
    for task in stream_tasks.values() {
        task.abort();
    }
    for (_, task) in stream_tasks.into_iter().chain(mode_tasks) {
        let _ = task.await;
    }
    while metadata_tasks.join_next().await.is_some() {}
}
