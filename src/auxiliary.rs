//! Off-frame workers for scoped native actions. Mutation failures are reported,
//! never retried automatically. UI reconciliation remains on the app thread.
use crate::{agent_secrets, approvals, attachments, context, media_preview, runtimes};
use medousa_sdk::MedousaClient;
use rndr_core::*;
use std::sync::{Arc, Mutex, mpsc};

pub enum Command {
    Bot(crate::bot_backend::Request),
    Navigation(crate::nav_layout::Command),
    Preview(media_preview::Request),
    Artifact(crate::artifact_preview::Request),
    Library(crate::artifacts::Command),
    Context(context::ContextCommand),
    Secret(agent_secrets::Command),
    Approval(approvals::ApprovalCommand),
    Attachment(attachments::AttachmentCommand),
    Runtime(runtimes::RuntimeCommand),
    Stream(runtimes::RuntimeStream),
    Note(crate::notes::NoteCommand),
    Code(crate::code::CodeCommand),
    RoutedCode(String, u64, crate::code::CodeCommand),
    CodeCatalog(crate::code::catalog::Request),
    Review(crate::reviews::Command),
    Calendar(crate::calendar::Command),
    Data(crate::data::Command),
    Create(crate::create::Command),
    Settings(crate::settings::Command),
    Board(crate::message_board::Command),
    Peers(crate::peers::Command),
    PeerManagement(crate::peer_management::Command),
    Workshop(crate::ui::workshop_status::Command),
    ChatContext(crate::ui::chat_context::Command),
    Profile(crate::profile::Command),
}
#[derive(Clone)]
struct Stamp {
    view: crate::surfaces::SurfaceId,
    binding: crate::routing::Binding,
}
enum Update {
    Bot(crate::bot_backend::Update),
    Navigation(crate::nav_layout::Update),
    Note(crate::notes::NoteUpdate),
    Code(crate::code::CodeUpdate),
    RoutedCode(String, u64, crate::code::CodeUpdate),
    CodeCatalog(
        crate::code::catalog::Request,
        Result<serde_json::Value, String>,
    ),
    Review(crate::reviews::Update),
    Calendar(crate::calendar::Update),
    Data(crate::data::Update),
    Create(crate::create::Update),
    Settings(crate::settings::Update),
    Board(crate::message_board::Update),
    Peers(crate::peers::Update),
    PeerManagement(crate::peer_management::Update),
    Workshop(crate::ui::workshop_status::Update),
    ChatContext(crate::ui::chat_context::Update),
    Profile(crate::profile::Update),
    Preview(media_preview::PreviewUpdate),
    Artifact(crate::artifact_preview::Update),
    Library(crate::artifacts::Update),
    Context(context::ContextUpdate),
    Secret(agent_secrets::Update),
    Approval(approvals::ApprovalUpdate),
    Attachment(attachments::AttachmentUpdate),
    Runtime(runtimes::RuntimeUpdate),
    RuntimeEvent(
        String,
        String,
        Result<medousa_app_core::ChatCommand, String>,
    ),
    Error(String),
}
// mpsc carries owned payloads; a coalescing RNDR feed wakes the parked window.
// Sending without this wake left completed images/loading actions invisible
// until an unrelated pointer or keyboard event arrived.
struct AuxiliaryWake;
impl Event for AuxiliaryWake {}
#[derive(Clone)]
struct Updates {
    tx: mpsc::Sender<(Option<Stamp>, Update)>,
    wake: feed::Sender<AuxiliaryWake>,
    stamp: Option<Stamp>,
}
impl Updates {
    fn send(&self, update: Update) -> Result<(), ()> {
        self.tx.send((self.stamp.clone(), update)).map_err(|_| ())?;
        let _ = self.wake.try_send(AuxiliaryWake);
        Ok(())
    }
}
pub struct Auxiliary {
    route: u64,
    tx: tokio::sync::mpsc::UnboundedSender<(Option<Stamp>, Command)>,
    rx: Mutex<mpsc::Receiver<(Option<Stamp>, Update)>>,
    pub error: Option<String>,
    _wake: Feed<AuxiliaryWake>,
}
impl Auxiliary {
    pub fn start(client: Arc<MedousaClient>, world: &mut World) -> Self {
        let previews = Arc::new(tokio::sync::Semaphore::new(3));
        let (tx, mut commands) = tokio::sync::mpsc::unbounded_channel();
        let (tx_updates, rx) = mpsc::channel();
        let (wake, sender) = feed::open(world, FeedConfig::latest());
        let updates = Updates {
            tx: tx_updates,
            wake: sender,
            stamp: None,
        };
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("native action runtime");
            runtime.block_on(async move { while let Some((stamp,command))=commands.recv().await {
                let client=client.clone(); let mut updates=updates.clone(); updates.stamp=stamp; let previews=previews.clone();
                tokio::spawn(async move {
                    if let Command::Stream(source)=command {
                        let session=source.session.clone();let agent=source.agent_session_id.clone();
                        let (tx,mut rx)=tokio::sync::mpsc::unbounded_channel();
                        tokio::spawn(async move {runtimes::stream(&client,source,tx).await;});
                        while let Some(event)=rx.recv().await {let terminal=matches!(&event,Ok(medousa_app_core::ChatCommand::ApplyStreamEvent{envelope,..}) if envelope.event.is_terminal());let failed=event.is_err();let _=updates.send(Update::RuntimeEvent(session.clone(),agent.clone(),event));if terminal||failed{break;}}
                        return;
                    }
                    let command = match command {
                        Command::Code(c) => {
                            crate::code::run(&client,c,|u|updates.send(Update::Code(u)).is_ok()).await;
                            return;
                        }
                        Command::RoutedCode(owner, route, c) => {
                            crate::code::run(&client,c,|u|updates.send(Update::RoutedCode(owner.clone(), route, u)).is_ok()).await;
                            return;
                        }
                        command => command,
                    };
                    let result=match command {
                    Command::CodeCatalog(c)=>Ok(Update::CodeCatalog(c, crate::code::list_projects(&client).await.map_err(|e| e.to_string()))),
                    Command::Bot(c)=>Ok(Update::Bot(crate::bot_backend::execute(&client,c).await)),
                    Command::Navigation(c)=>Ok(Update::Navigation(crate::nav_layout::execute(&client,c).await)),
                    Command::Library(c)=>Ok(Update::Library(crate::artifacts::execute(&client,c).await)),
                    Command::Artifact(c)=> { let _permit=previews.acquire_owned().await.expect("preview semaphore"); Ok(Update::Artifact(crate::artifact_preview::execute(&client,c).await)) },
                    Command::Preview(c)=> { let _permit=previews.acquire_owned().await.expect("preview semaphore"); Ok(Update::Preview(media_preview::execute(&client,c).await)) },
                    Command::PeerManagement(c)=>Ok(Update::PeerManagement(crate::peer_management::execute(&client,c).await)),
                    Command::Board(c)=>Ok(Update::Board(crate::message_board::execute(&client,c).await)),
                    Command::Peers(c)=>Ok(Update::Peers(crate::peers::execute(&client,c).await)),
                    Command::Workshop(c)=>Ok(Update::Workshop(crate::ui::workshop_status::execute(&client,c).await)),
                    Command::ChatContext(c)=>Ok(Update::ChatContext(crate::ui::chat_context::execute(&client,c).await)),
                    Command::Data(c)=>Ok(Update::Data(crate::data::execute(&client,c).await)),
                    Command::Calendar(c)=>Ok(Update::Calendar(crate::calendar::execute(&client,c).await)),
                    Command::Profile(c)=>Ok(Update::Profile(crate::profile::execute(&client,c).await)),
                    Command::Create(c)=>Ok(Update::Create(crate::create::execute(&client,c).await)),
                    Command::Settings(c)=>Ok(Update::Settings(crate::settings::execute(&client,c).await)),
                    Command::Note(c)=>Ok(Update::Note(crate::notes::execute(&client,c).await)),
                    Command::Review(c)=>Ok(Update::Review(crate::reviews::execute(&client,c).await)),
                    Command::Context(c)=>context::execute(&client,c).await.map(Update::Context),
                    Command::Secret(c)=>Ok(Update::Secret(agent_secrets::execute(&client,c).await)),
                    Command::Approval(c)=>approvals::execute(&client,c).await.map(Update::Approval),
                    Command::Attachment(c)=>attachments::execute(&client,c).await.map(Update::Attachment),
                    Command::Runtime(c)=>runtimes::execute(&client,c).await.map(Update::Runtime),
                    Command::Stream(_)|Command::Code(_)|Command::RoutedCode(..)=>unreachable!(),
                }; let _=updates.send(result.unwrap_or_else(Update::Error)); });
            }});
        });
        static NEXT_ROUTE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            route: NEXT_ROUTE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            tx,
            rx: Mutex::new(rx),
            error: None,
            _wake: wake,
        }
    }
    pub(crate) fn route(&self) -> Option<u64> {
        (!self.tx.is_closed()).then_some(self.route)
    }
    pub(crate) fn send_secret(&self, command: agent_secrets::Command) -> bool {
        self.tx.send((None, Command::Secret(command))).is_ok()
    }
    pub fn send(&self, command: Command) {
        let _ = self.tx.send((None, command));
    }
}
#[cfg(test)]
pub(crate) fn fixture(
    world: &mut World,
    route: u64,
) -> (Auxiliary, tokio::sync::mpsc::UnboundedReceiver<Command>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (out, commands) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while let Some((_, command)) = rx.blocking_recv() {
            if out.send(command).is_err() {
                break;
            }
        }
    });
    let (_, updates) = mpsc::channel();
    let (wake, _) = feed::open(world, FeedConfig::latest());
    (
        Auxiliary {
            route,
            tx,
            rx: Mutex::new(updates),
            error: None,
            _wake: wake,
        },
        commands,
    )
}
pub fn tick(world: &mut World) {
    let updates: Vec<_> = if let Some(s) = world.resource::<crate::workshops::Workshops>() {
        s.auxiliaries
            .values()
            .flat_map(|aux| aux.rx.lock().unwrap().try_iter().collect::<Vec<_>>())
            .collect()
    } else {
        world
            .resource::<Auxiliary>()
            .map(|aux| aux.rx.lock().unwrap().try_iter().collect())
            .unwrap_or_default()
    };
    for (stamp, update) in updates {
        if let Some(stamp) = stamp {
            if !crate::workshops::binding(world, stamp.view)
                .is_some_and(|b| b.accepts(&stamp.binding))
            {
                continue;
            }
        }
        match update {
            Update::Bot(u) => crate::bots::apply(world, u),
            Update::Navigation(u) => crate::bots::apply_nav(world, u),
            Update::PeerManagement(u) => crate::peer_management::apply(world, u),
            Update::Board(u) => crate::message_board::apply(world, u),
            Update::Peers(u) => crate::peers::apply(world, u),
            Update::Workshop(u) => crate::ui::workshop_status::apply(world, u),
            Update::ChatContext(u) => crate::ui::chat_context::apply(world, u),
            Update::Data(u) => crate::data::apply(world, u),
            Update::Calendar(u) => crate::calendar::apply(world, u),
            Update::Profile(u) => crate::profile::apply(world, u),
            Update::Create(u) => crate::create::apply(world, u),
            Update::Settings(u) => crate::settings::apply(world, u),
            Update::Note(u) => crate::notes::apply(world, u),
            Update::Review(u) => crate::reviews::apply(world, u),
            Update::CodeCatalog(c, result) => crate::code::catalog::apply(world, c, result),
            Update::RoutedCode(owner, route, u) => crate::code::receive(world, &owner, route, u),
            Update::Code(u) => crate::code::apply(world, u),
            Update::Library(u) => crate::artifacts::apply(world, u),
            Update::Artifact(u) => crate::artifact_preview::apply(world, u),
            Update::Preview(u) => media_preview::apply(world, u),
            Update::Context(u) => context::apply(world, u),
            Update::Secret(u) => agent_secrets::apply(world, u),
            Update::Approval(u) => approvals::apply(world, u),
            Update::Attachment(u) => attachments::apply(world, u),
            Update::Runtime(u) => {
                if let Some(session) = runtimes::admitted(&u) {
                    crate::ui::external_admitted(world, session);
                }
                runtimes::apply(world, u);
            }
            Update::RuntimeEvent(session, agent, event) => match event {
                Ok(command) => {
                    let terminal = matches!(&command,medousa_app_core::ChatCommand::ApplyStreamEvent{envelope,..} if envelope.event.is_terminal());
                    crate::ui::runtime_event(world, &session, command);
                    if terminal {
                        runtimes::settled(world, &session, &agent);
                    }
                }
                Err(error) => {
                    runtimes::stream_lost(world, &session, &agent);
                    crate::ui::runtime_error(world, &session, error);
                }
            },
            Update::Error(error) => {
                if let Some(aux) = world.resource_mut::<Auxiliary>() {
                    aux.error = Some(error);
                }
            }
        }
    }
}

// Run after UI reconciliation: newly mounted previews and button actions must
// dispatch before the event-driven window parks, not on a future user event.
pub(crate) fn available(world: &World, view: crate::surfaces::SurfaceId) -> bool {
    world
        .resource::<crate::workshops::Workshops>()
        .is_none_or(|s| {
            s.bindings
                .get(&view)
                .and_then(|b| s.auxiliaries.get(&b.authority))
                .is_some_and(|aux| !aux.tx.is_closed())
        })
}
pub fn dispatch(world: &mut World) {
    if world.resource::<crate::workshops::Workshops>().is_some() {
        let owner =
            crate::workshops::binding(world, crate::surfaces::SurfaceId::Code).map(|b| b.authority);
        for c in crate::code::dispatch(world) {
            let sent = owner.as_ref().is_some_and(|owner| {
                let Some(aux) = world
                    .resource::<crate::workshops::Workshops>()
                    .and_then(|s| crate::workshops::browse_auxiliary(s, owner))
                else {
                    return false;
                };
                aux.route().is_some_and(|route| {
                    aux.tx
                        .send((None, Command::RoutedCode(owner.clone(), route, c.clone())))
                        .is_ok()
                })
            });
            if sent {
                crate::code::dispatched(world, c);
            } else {
                crate::code::failed_dispatch(world, c, "Owning workshop unavailable");
            }
        }
    } else if let Some(aux) = world.resource::<Auxiliary>()
        && aux.route().is_some()
    {
        for c in crate::code::take_commands(world) {
            send(world, Command::Code(c));
        }
    }
    for c in crate::code::catalog::take_commands(world) {
        if !browse_route(world, &c.owner, Some(c.route))
            .is_some_and(|aux| aux.tx.send((None, Command::CodeCatalog(c.clone()))).is_ok())
        {
            crate::code::catalog::apply(world, c, Err("Workshop connection unavailable".into()));
        }
    }
    for command in crate::bots::take_commands(world) {
        if world
            .resource::<crate::workshops::Workshops>()
            .and_then(|s| s.auxiliaries.get(&command.binding.authority))
            .is_some_and(|aux| !aux.tx.is_closed())
        {
            send(world, Command::Bot(command));
        } else {
            crate::bots::apply(
                world,
                crate::bot_backend::Update {
                    binding: command.binding,
                    result: Err("Workshop is disconnected. Reconnect and refresh Bots.".into()),
                },
            );
        }
    }
    for command in crate::bots::take_nav_commands(world) {
        if world
            .resource::<crate::workshops::Workshops>()
            .and_then(|s| s.auxiliaries.get(&command.authority))
            .is_some_and(|aux| !aux.tx.is_closed())
        {
            send(world, Command::Navigation(command));
        } else {
            crate::bots::apply_nav(
                world,
                crate::nav_layout::Update {
                    command,
                    result: Err(
                        "Workshop is disconnected. Reconnect and refresh navigation.".into(),
                    ),
                },
            );
        }
    }
    // Create's editor and sidebar address saved authorities directly, including
    // failed dispatch when all workshops are offline, not the current view scope.
    for c in crate::create::take_dispatch_commands(world) {
        let (owner, route) = c.target();
        let sent = browse_route(world, owner, route)
            .is_some_and(|aux| aux.tx.send((None, Command::Create(c.clone()))).is_ok());
        if sent {
            crate::create::dispatched(world, c);
        } else {
            crate::create::undelivered(world, c);
        }
    }
    let notes = if crate::notes::merged(world)
        || world.resource::<Auxiliary>().is_some()
            && world.resource::<crate::workshops::Workshops>().is_none()
    {
        crate::notes::dispatch(world)
    } else {
        vec![]
    };
    for c in notes {
        if c.target().is_none() && world.resource::<crate::workshops::Workshops>().is_none() {
            send(world, Command::Note(c));
            continue;
        }
        let sent = c.target().is_some_and(|(owner, route)| {
            browse_route(world, owner, route)
                .is_some_and(|aux| aux.tx.send((None, Command::Note(c.clone()))).is_ok())
        });
        if sent {
            crate::notes::dispatched(world, c);
        } else {
            crate::notes::disconnected(world, c);
        }
    }
    // Preview lifetime is a UI concern, including when every source is offline.
    crate::artifact_preview::tick(world);
    media_preview::tick(world);
    if world
        .resource::<crate::workshops::Workshops>()
        .is_some_and(|s| s.auxiliaries.is_empty())
    {
        return;
    }
    let commands = (if available(world, crate::surfaces::SurfaceId::Calendar) {
        crate::calendar::take_commands(world)
    } else {
        vec![]
    })
    .into_iter()
    .map(Command::Calendar)
    .chain(
        (if available(world, crate::surfaces::SurfaceId::Settings) {
            crate::settings::take_commands(world)
        } else {
            vec![]
        })
        .into_iter()
        .map(Command::Settings),
    )
    .chain(
        (if available(world, crate::surfaces::SurfaceId::Peers) {
            crate::peers::take_commands(world)
        } else {
            vec![]
        })
        .into_iter()
        .map(Command::Peers),
    )
    .chain(
        (if available(world, crate::surfaces::SurfaceId::Board) {
            crate::message_board::take_commands(world)
        } else {
            vec![]
        })
        .into_iter()
        .map(Command::Board),
    )
    .chain(
        (if available(world, crate::surfaces::SurfaceId::Settings) {
            crate::ui::workshop_status::take_commands(world)
        } else {
            vec![]
        })
        .into_iter()
        .map(Command::Workshop),
    )
    .chain(
        (if available(world, crate::surfaces::SurfaceId::Settings) {
            crate::profile::take_commands(world)
        } else {
            vec![]
        })
        .into_iter()
        .map(Command::Profile),
    )
    .chain(
        (if available(world, crate::surfaces::SurfaceId::Peers) {
            crate::peer_management::take_commands(world)
        } else {
            vec![]
        })
        .into_iter()
        .map(Command::PeerManagement),
    )
    .chain(
        (if available(world, crate::surfaces::SurfaceId::Reviews) {
            crate::reviews::take_commands(world)
        } else {
            vec![]
        })
        .into_iter()
        .map(Command::Review),
    )
    .chain(
        crate::artifacts::take_commands(world)
            .into_iter()
            .map(Command::Library),
    )
    .chain(
        crate::artifact_preview::drain_commands(world)
            .into_iter()
            .map(Command::Artifact),
    )
    .chain(
        media_preview::drain_commands(world)
            .into_iter()
            .map(Command::Preview),
    )
    .chain(
        context::drain_commands(world)
            .into_iter()
            .map(Command::Context),
    )
    .chain(
        approvals::drain_commands(world)
            .into_iter()
            .map(Command::Approval),
    )
    .chain(
        crate::ui::chat_context::drain_commands(world)
            .into_iter()
            .map(Command::ChatContext),
    )
    .chain(
        attachments::drain_commands(world)
            .into_iter()
            .map(Command::Attachment),
    )
    .chain(
        runtimes::drain_commands(world)
            .into_iter()
            .map(Command::Runtime),
    )
    .chain(
        runtimes::drain_streams(world)
            .into_iter()
            .map(Command::Stream),
    )
    .collect::<Vec<_>>();
    for command in commands {
        if let Command::Library(c) = command {
            if let Some(aux) = browse_route(world, c.owner(), Some(c.route())) {
                match aux.tx.send((None, Command::Library(c))) {
                    Ok(()) => continue,
                    Err(e) => {
                        let (_, Command::Library(c)) = e.0 else {
                            unreachable!()
                        };
                        crate::artifacts::undelivered(world, c);
                    }
                }
            } else {
                crate::artifacts::undelivered(world, c);
            }
        } else {
            send(world, command);
        }
    }
}
fn browse_route<'a>(world: &'a World, owner: &str, route: Option<u64>) -> Option<&'a Auxiliary> {
    let route = route?;
    let aux = if let Some(s) = world.resource::<crate::workshops::Workshops>() {
        crate::workshops::browse_auxiliary(s, owner)
    } else if owner.is_empty() {
        world.resource::<Auxiliary>()
    } else {
        None
    }?;
    (aux.route() == Some(route)).then_some(aux)
}
/// Capture one session owner or one view's immutable binding for this request.
pub(crate) fn send(world: &World, mut command: Command) {
    use crate::surfaces::SurfaceId as V;
    if let Some(s) = world.resource::<crate::workshops::Workshops>() {
        let explicit_owner = match &command {
            Command::Bot(c) => Some(c.binding.authority.clone()),
            Command::Navigation(c) => Some(c.authority.clone()),
            _ => None,
        };
        if let Some(owner) = explicit_owner {
            if let Some(aux) = s.auxiliaries.get(&owner) {
                let _ = aux.tx.send((None, command));
            }
            return;
        }
        let view = match &command {
            Command::Note(_) | Command::Secret(_) => return, // only dispatched with an exact target
            Command::Code(_) | Command::RoutedCode(..) | Command::CodeCatalog(_) => return,
            Command::Review(_) => Some(V::Reviews),
            Command::Calendar(_) => Some(V::Calendar),
            Command::Data(_) => Some(V::Data),
            Command::Settings(_) | Command::Workshop(_) | Command::Profile(_) => Some(V::Settings),
            Command::Board(_) => Some(V::Board),
            Command::Peers(_) | Command::PeerManagement(_) => Some(V::Peers),
            _ => None,
        };
        let (owner, stamp) = if let Some(view) = view {
            let Some(binding) = s.bindings.get(&view).cloned() else {
                return;
            };
            (binding.authority.clone(), Some(Stamp { view, binding }))
        } else {
            let session = match &command {
                Command::Preview(c) => &c.key.session,
                Command::Artifact(c) => &c.session,
                Command::Attachment(c) => &c.session,
                Command::Context(c) => &c.session,
                Command::Approval(c) => &c.session,
                Command::ChatContext(c) => &c.session,
                Command::Runtime(c) => &c.session,
                Command::Stream(c) => &c.session,
                _ => unreachable!(),
            };
            let Some(key) = crate::routing::SessionKey::parse(session) else {
                return;
            };
            (key.authority, None)
        };
        if let Command::Settings(c) = &mut command {
            crate::settings::bind_workshop(c, crate::workshops::settings_workshop(world, &owner));
        }
        if let Some(aux) = s.auxiliaries.get(&owner) {
            let _ = aux.tx.send((stamp, command));
        }
    } else if let Some(aux) = world.resource::<Auxiliary>() {
        aux.send(command);
    }
}
