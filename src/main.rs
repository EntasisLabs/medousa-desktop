mod bots;
mod bot_backend;
mod bot_assets;
mod nav_layout;
mod agent_secrets;
mod approvals;
mod artifact_preview;
mod browser;
#[cfg(all(target_os = "linux", feature = "native-browser"))]
mod linux_webkit;
mod artifacts;
mod attachments;
mod auxiliary;
mod backend;
mod calendar;
mod data;
mod chat;
mod code;
mod context;
mod create;
mod diff_presentation;
mod media_preview;
mod menus;
mod multiplexer;
mod multiplexer_model;
mod multiplexer_storage;
mod native_style;
mod navigation;
mod notes;
mod notifications;
mod onboarding;
mod peer_management;
mod peers;
mod message_board;
mod profile;
mod provider_timeline;
mod reviews;
mod routing;
mod runtimes;
mod saved_transport;
mod settings;
mod sidebar_sources;
mod sidebars;
mod source_preferences;
mod surfaces;
mod terminal;
mod text_menu;
mod looks;
mod shell_appearance;
mod theme;
mod timeline;
mod ui;
#[cfg(all(target_os = "windows", feature = "native-browser"))]
mod windows_webview;
#[cfg(target_os = "windows")]
mod windows_startup;
mod workshops;
mod workspace;

const APP_ICON: &[u8] =
    include_bytes!("../assets/medousa-icon-1024.png");

#[test]
fn embedded_app_icon_is_square_and_accepted_by_rndr() {
    let icon = image::load_from_memory(APP_ICON).unwrap();
    assert_eq!((icon.width(), icon.height()), (1024, 1024));
    rndr_render::set_app_icon(APP_ICON.to_vec()).unwrap();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Embed the shared brand asset so Cargo launches also get the Dock icon.
    rndr_render::set_app_icon(APP_ICON.to_vec())
        .map_err(|error| std::io::Error::other(format!("Invalid embedded app icon: {error:?}")))?;
    #[cfg(all(target_os = "windows", feature = "native-browser"))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--windows-smoke")) {
        return run_windows_smoke();
    }
    medousa_desktop_host::paths::load_env_overlay();
    let mut app = ui::app();
    // Before anything below writes the preferences first run looks for.
    onboarding::install(
        app.world_mut(),
        &medousa_desktop_host::paths::medousa_config_dir(),
    );
    shell_appearance::install(
        app.world_mut(),
        &medousa_desktop_host::paths::medousa_config_dir(),
    );
    // Device chrome is local; it must not follow a daemon or legacy selection.
    app.world_mut().insert_resource(workspace::Workspace::local(
        medousa_desktop_host::paths::medousa_config_dir().join("native-workspace.json"),
    ));
    multiplexer::install(
        app.world_mut(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-desktops.json"),
    );
    let pins = ui::command_memory::install(
        app.world_mut(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-command-center.json"),
    );
    let workshop_choices = ui::chat_context::install(
        app.world_mut(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-chat-context.json"),
    );
    // Before the workshops it listens to connect.
    let notifications = notifications::install(
        app.world_mut(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-notifications.json"),
    );
    workshops::install(app.world_mut());
    let layouts = multiplexer::storage(app.world());
    rndr_render::Session::new(app)
        .native_host(|_| startup_host(browser::Host::default()))
        .run();
    // UI is closed: the bounded flush never blocks an interactive or async task.
    if let Some(layouts) = layouts {
        if let Err(error) = layouts.flush(std::time::Duration::from_secs(2)) {
            eprintln!("Desktop layout was not saved: {error}");
        }
    }
    if let Some(Err(error)) = pins.map(|p| p.flush(std::time::Duration::from_secs(2))) {
        eprintln!("Pins were not saved: {error}");
    }
    if let Some(Err(error)) = workshop_choices.map(|p| p.flush(std::time::Duration::from_secs(2))) {
        eprintln!("Workshop choices were not saved: {error}");
    }
    if let Some(Err(error)) = notifications.map(|p| p.flush(std::time::Duration::from_secs(2))) {
        eprintln!("Notification choices were not saved: {error}");
    }
    Ok(())
}

fn startup_host(host: impl rndr_render::NativeHost + 'static) -> Box<dyn rndr_render::NativeHost> {
    let host = Box::new(host);
    #[cfg(target_os = "windows")]
    let host = Box::new(windows_startup::StartupHost::new(host));
    host
}

#[cfg(all(target_os = "windows", feature = "native-browser"))]
fn run_windows_smoke() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(2);
    let evidence = std::path::PathBuf::from(
        args.next()
            .ok_or("Missing fresh smoke evidence directory")?,
    );
    let url = args
        .next()
        .and_then(|url| url.into_string().ok())
        .ok_or("Missing loopback fixture URL")?;
    let parsed = reqwest::Url::parse(&url)?;
    if args.next().is_some()
        || !evidence.is_absolute()
        || evidence.read_dir()?.next().is_some()
        || parsed.scheme() != "http"
        || parsed.host_str() != Some("127.0.0.1")
        || parsed.port().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/smoke"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(
            "Expected fresh absolute smoke evidence directory and loopback fixture URL".into(),
        );
    }
    // The launcher supplies isolated data/config directories before startup.
    for name in ["MEDOUSA_CONFIG_DIR", "MEDOUSA_DATA_DIR"] {
        let path = std::env::var_os(name)
            .map(std::path::PathBuf::from)
            .ok_or("Missing isolated smoke path")?;
        if !path.starts_with(evidence.parent().ok_or("Invalid evidence directory")?)
            || !path.is_dir()
            || path.read_dir()?.next().is_some()
        {
            return Err("Expected fresh smoke data and config directories next to evidence".into());
        }
    }
    let mut app = ui::app();
    app.world_mut().insert_resource(workspace::Workspace::local(
        evidence.join("smoke-workspace.json"),
    ));
    rndr_render::Session::new(app)
        .native_host(move |_| startup_host(windows_webview::smoke::Smoke::new(&evidence, &url)))
        .run();
    Ok(())
}
