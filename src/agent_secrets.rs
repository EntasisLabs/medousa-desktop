//! Agent credentials travel from a masked, disposable field to the workshop
//! that issued the request. Only public request metadata returns to the UI.
use crate::{auxiliary::Auxiliary, native_style as visual, routing, workshops::Workshops};
use medousa_app_core::ChatSnapshot;
use medousa_sdk::MedousaClient;
use medousa_types::{
    AgentSecretDenyRequest, AgentSecretFulfillRequest, AgentSecretRequestBackend as Backend,
    AgentSecretRequestRecord as Record, AgentSecretRequestStatus as Status,
};
use rndr_core::*;
use rndr_ui::{
    Typography, UiId, UiStyle,
    controls::{self, ButtonProps, ButtonVariant, HostIntent},
    text,
};
use std::time::{Duration, Instant};

const GIVE: u64 = 0x73656301;
const DENY: u64 = 0x73656302;

// Never derive Debug or Clone on the submission or return it in an update.
pub(crate) struct Command {
    root: Entity,
    serial: u64,
    session: String,
    operation: Operation,
}
enum Operation {
    Pending,
    Fulfill(String, AgentSecretFulfillRequest),
    Deny(String),
}

pub(crate) struct Update {
    root: Entity,
    serial: u64,
    result: Result<Option<Record>, ()>,
}

pub(crate) async fn execute(client: &MedousaClient, command: Command) -> Update {
    let Command {
        root,
        serial,
        session,
        operation,
    } = command;
    let agents = client.agents();
    let answered = |id: &str, status: Status, row: Record| {
        if row.session_id == session && row.request_id == id && row.status == status {
            Ok(None)
        } else {
            Err(())
        }
    };
    // Never surface an HTTP error body: a service or proxy could echo the input.
    let result = match operation {
        Operation::Pending => agents
            .list_secret_requests(Some("pending"), Some(100))
            .await
            .map_err(|_| ())
            .map(|list| {
                list.requests
                    .into_iter()
                    .filter(|r| {
                        r.status == Status::Pending
                            && r.session_id == session
                            && !r.request_id.trim().is_empty()
                    })
                    .min_by_key(|r| r.created_at_utc)
            }),
        Operation::Fulfill(id, body) => agents
            .fulfill_secret_request(&id, &body)
            .await
            .map_err(|_| ())
            .and_then(|r| answered(&id, Status::Fulfilled, r.request)),
        Operation::Deny(id) => agents
            .deny_secret_request(
                &id,
                &AgentSecretDenyRequest {
                    resolved_by: Some("medousa-native".into()),
                },
            )
            .await
            .map_err(|_| ())
            .and_then(|r| answered(&id, Status::Denied, r.request)),
    };
    Update {
        root,
        serial,
        result,
    }
}

#[derive(PartialEq)]
struct Scope {
    session: String,
    authority: String,
    route: u64,
}
impl Scope {
    fn client<'a>(&self, w: &'a World) -> Option<&'a Auxiliary> {
        if let Some(shops) = w.resource::<Workshops>() {
            let key = routing::SessionKey::parse(&self.session)?;
            if key.authority != self.authority
                || !crate::workshops::chat_available(w, &key.authority)
            {
                return None;
            }
            shops.auxiliaries.get(&key.authority)
        } else {
            w.resource::<Auxiliary>()
        }
    }

    fn send(&self, w: &World, root: Entity, serial: u64, operation: Operation) -> bool {
        self.client(w)
            .filter(|c| c.route() == Some(self.route))
            .is_some_and(|c| {
                c.send_secret(Command {
                    root,
                    serial,
                    session: routing::wire_owned(&self.session),
                    operation,
                })
            })
    }
}

#[derive(Default)]
struct State {
    scope: Option<Scope>,
    serial: u64,
    refreshed: Option<Instant>,
    fetching: bool,
    resolving: bool,
    pending: Option<Record>,
    error: Option<&'static str>,
    card: Option<Card>,
}
impl Component for State {}
struct Card {
    panel: Entity,
    field: Entity,
    give: Entity,
    deny: Entity,
}

pub(crate) fn setup(w: &mut World, parent: Entity) -> Entity {
    let root = w.spawn((
        State::default(),
        Hidden,
        Layout {
            width: Size::Fill,
            ..Layout::column()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
    ));
    set_parent(w, root, parent);
    root
}

// Dropping the field also drops its undo history. Clearing the label alone
// would let the next request recover the previous credential with Undo.
fn clear(w: &mut World, root: Entity, state: &mut State) {
    if let Some(card) = state.card.take() {
        despawn(w, card.panel);
    }
    w.insert(root, Hidden);
}

// Retained tabs can outlive their visibility. Never park a credential draft
// (including a blank field with undo history) alongside the chat draft.
pub(crate) fn discard_hidden(w: &mut World) {
    let hidden: Vec<_> = w
        .query::<State>()
        .iter()
        .filter_map(|(root, s)| {
            (s.card.is_some() && !interaction_visible(w, *root)).then_some(*root)
        })
        .collect();
    for root in hidden {
        let mut s = w.remove::<State>(root).unwrap();
        clear(w, root, &mut s);
        s.refreshed = None;
        w.insert(root, s);
    }
}

pub(crate) fn refresh(w: &mut World, root: Entity) {
    // Stream events only wake discovery. The authenticated pending list
    // supplies the destination, backend, constraints and request identity.
    if let Some(s) = w.get_mut::<State>(root) {
        s.refreshed = None;
    }
}

pub(crate) fn sync(w: &mut World, root: Entity, snapshot: Option<&ChatSnapshot>) {
    let Some(mut s) = w.remove::<State>(root) else {
        return;
    };
    let scope = snapshot.and_then(|chat| {
        let mut scope = Scope {
            session: chat.session_id.clone(),
            authority: chat.authority_id.clone(),
            route: 0,
        };
        scope.route = scope.client(w)?.route()?;
        Some(scope)
    });
    if s.scope != scope {
        clear(w, root, &mut s);
        s = State {
            scope,
            serial: s.serial + 1,
            ..Default::default()
        };
    }
    if let Some(scope) = &s.scope {
        let interval =
            if s.pending.is_some() || snapshot.is_some_and(|chat| chat.active_turn_id.is_some()) {
                5
            } else {
                30
            };
        if !s.resolving
            && !s.fetching
            && s.refreshed
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(interval))
        {
            s.serial += 1;
            s.refreshed = Some(Instant::now());
            s.fetching = scope.send(w, root, s.serial, Operation::Pending);
        }
        if let Some(request) = &s.pending
            && w.get::<Parent>(root)
                .is_some_and(|p| interaction_visible(w, p.entity))
        {
            let width = w.get::<Rect>(root).map_or(720., |r| r.w);
            let card = s
                .card
                .get_or_insert_with(|| mount(w, root, request, scope, s.resolving, s.error));
            w.get_mut::<Layout>(card.panel).unwrap().width = Size::Px(visual::column_width(width));
        }
    }
    w.insert(root, s);
}

pub(crate) fn apply(w: &mut World, update: Update) {
    let root = update.root;
    let Some(mut s) = w.remove::<State>(root) else {
        return;
    };
    if s.serial == update.serial && (s.fetching || s.resolving) {
        if s.resolving {
            s.resolving = false;
            clear(w, root, &mut s);
            s.refreshed = None;
            if update.result.is_ok() {
                s.pending = None;
                s.error = None;
            } else {
                s.error =
                    Some("Couldn’t confirm the response. Check the request before trying again.");
            }
        } else {
            s.fetching = false;
            if let Ok(next) = update.result {
                if (s.pending.is_some() || next.is_some())
                    && !matches!((&s.pending, &next), (Some(a), Some(b))
                    if a.request_id == b.request_id && a.updated_at_utc == b.updated_at_utc
                        && a.backend == b.backend && a.allowed_hosts == b.allowed_hosts
                        && a.provider_type == b.provider_type && a.credential_key == b.credential_key
                        && a.label == b.label && a.reason == b.reason)
                {
                    clear(w, root, &mut s);
                    s.error = None;
                }
                s.pending = next;
            }
        }
    }
    w.insert(root, s);
}

pub(crate) fn action(w: &mut World, root: Entity, intent: &ActionIntent) -> bool {
    let Some(HostIntent::Command(id @ (GIVE | DENY))) = controls::host_intent(w, intent) else {
        return false;
    };
    let Some(mut s) = w.remove::<State>(root) else {
        return true;
    };
    if let (Some(scope), Some(request), Some(card)) = (&s.scope, &s.pending, &s.card)
        && !s.resolving
        && interaction_visible(w, root)
        && crate::ui::current_chat_snapshot(w).is_some_and(|chat| {
            chat.session_id == scope.session && chat.authority_id == scope.authority
        })
        && intent.entity == if id == GIVE { card.give } else { card.deny }
    {
        let operation = if id == DENY {
            Some(Operation::Deny(request.request_id.clone()))
        } else {
            let field = w.get_mut::<Label>(card.field).unwrap();
            if field.text.trim().is_empty()
                || field.text.len() > 16 * 1024
                || field.text.contains('\0')
            {
                None
            } else {
                Some(Operation::Fulfill(
                    request.request_id.clone(),
                    AgentSecretFulfillRequest {
                        value: std::mem::take(&mut field.text),
                        resolved_by: Some("medousa-native".into()),
                    },
                ))
            }
        };
        if let Some(operation) = operation {
            // A pre-submit refresh must never resurrect a resolved request.
            s.serial += 1;
            s.fetching = false;
            s.resolving = scope.send(w, root, s.serial, operation);
            s.error =
                (!s.resolving).then_some("Workshop unavailable. Reconnect before trying again.");
        } else {
            s.error = Some("Enter a credential up to 16 KB.");
        }
        clear(w, root, &mut s);
    }
    w.insert(root, s);
    true
}

fn line(
    w: &mut World,
    parent: Entity,
    value: &str,
    font: Typography,
    ink: rndr_ui::Token,
) -> Entity {
    let label = text(w, parent, value, font).unwrap();
    w.get_mut::<Layout>(label).unwrap().width = Size::Fill;
    w.get_mut::<Label>(label).unwrap().overflow = TextOverflow::Wrap;
    w.insert(label, LabelBox::CONTENT);
    w.insert(
        label,
        UiStyle {
            typography: Some(font),
            foreground: Some(ink.into()),
            ..Default::default()
        },
    );
    label
}

fn mount(
    w: &mut World,
    root: Entity,
    r: &Record,
    scope: &Scope,
    busy: bool,
    error: Option<&str>,
) -> Card {
    use rndr_ui::Token;
    w.remove::<Hidden>(root);
    let panel = w.spawn((
        Layout {
            width: Size::Fill,
            padding: 12.,
            gap: 8.,
            ..Layout::column()
        },
        AccessMark(AccessRole::Group),
        Semantics {
            name: Some("Secure credential request".into()),
            ..Default::default()
        },
    ));
    set_parent(w, panel, root);
    visual::plane(w, panel, visual::raised());
    w.insert(panel, Radius(14.));
    w.insert(
        panel,
        Border {
            width: 1.,
            color: visual::color(w, visual::stroke()),
        },
    );
    let header = w.spawn((
        Layout {
            width: Size::Fill,
            gap: 8.,
            ..Layout::row()
        },
        Align {
            items: Items::Center,
            ..Default::default()
        },
    ));
    set_parent(w, header, panel);
    let badge = w.spawn((
        Layout {
            width: Size::Px(26.),
            height: Size::Px(26.),
            ..Layout::row()
        },
        Align::center(),
    ));
    set_parent(w, badge, header);
    visual::plane(w, badge, Token::SuccessFill);
    w.insert(badge, Radius(8.));
    line(
        w,
        badge,
        &Icon::Lock.scalar().to_string(),
        Typography::Label,
        Token::SuccessText,
    );
    line(
        w,
        header,
        "Secure credential request",
        Typography::Emphasis,
        visual::text(),
    );
    let details = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(84.),
            gap: 3.,
            ..Layout::column()
        },
        Scroll::default(),
        Focusable,
    ));
    set_parent(w, details, panel);
    let workshop = crate::workshops::source_label(w, &scope.authority);
    let (action, policy) = match r.backend {
        Backend::OpenshellProvider => (
            "Save & continue",
            format!(
                "OpenShell · {} on {workshop}. Saves the credential on this workshop and gives the agent a one-use grant.",
                r.provider_type
            ),
        ),
        Backend::GraphemeRuntime => {
            let hosts = if r.allowed_hosts.is_empty() {
                "Signing only. Authenticated HTTP is disabled.".into()
            } else {
                format!("Allowed HTTPS hosts · {}", r.allowed_hosts.join(", "))
            };
            (
                "Use once",
                format!("Grapheme · {workshop}. Held in memory for one run. {hosts}"),
            )
        }
    };
    line(
        w,
        details,
        &format!("{} · {}", r.label, r.credential_key),
        Typography::Label,
        visual::text(),
    );
    line(
        w,
        details,
        &policy,
        Typography::Caption,
        visual::secondary(),
    );
    if !r.reason.is_empty() {
        line(w, details, &r.reason, Typography::Secondary, visual::text());
    }
    if let Some(error) = error {
        line(w, panel, error, Typography::Caption, Token::DangerText);
    }
    let field = crate::settings::kit::input(
        w,
        panel,
        "Credential value",
        "",
        "Enter a secret · kept out of chat",
        true,
    );
    w.get_mut::<Layout>(field).unwrap().width = Size::Fill;
    visual::plane(w, field, visual::canvas());
    let buttons = w.spawn((
        Layout {
            width: Size::Fill,
            gap: 6.,
            ..Layout::row()
        },
        Align {
            justify: Justify::End,
            items: Items::Center,
        },
    ));
    set_parent(w, buttons, panel);
    let mut button = |id, label: &str, variant| {
        let mut props = ButtonProps::new(label, HostIntent::Command(id));
        props.variant = variant;
        props.enabled = !busy;
        let h = controls::Button::mount(w, buttons, UiId(id), props).unwrap();
        w.insert(
            h.root,
            visual::FitLabel {
                label: h.label,
                extra: 6.,
                min: 56.,
                max: 165.,
            },
        );
        h.root
    };
    let deny = button(DENY, "Deny", ButtonVariant::Quiet);
    let give = button(
        GIVE,
        if busy { "Responding…" } else { action },
        ButtonVariant::Primary,
    );
    if busy {
        w.insert(field, Hidden);
    }
    Card {
        panel,
        field,
        give,
        deny,
    }
}

#[cfg(test)]
#[path = "agent_secrets_tests.rs"]
mod tests;
