use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{CommandFactory, Parser};
use aries::cli::{StartupCode, StartupFailure, StartupStage};
use aries::{
    audio, bench,
    cli::{
        Cli, CodexOAuthCommand, Command, DaemonCommand, DaemonProcess, ExitStatusCode, KeysCommand, bare_command,
        dispatch_config,
        dispatch_management, dispatch_provider,
        dispatch_session, ipc_output, machine_error,
        print_result_localized,
    },
    config::{AppConfig, CredentialsStore, EnvFileStore, MemoryStore, default_config_dir},
    control::{self, ControlHandle, ControlRuntime, DesktopClaim, ExecutionMode},
    daemon::{
        DaemonIpc, DaemonServer, IpcRequest, IpcResponse, LocalIpcClient, default_ipc_endpoint,
        spawn_ipc_server, watch::Watcher,
    },
    desktop::{self, DesktopBackend},
    host::{HostError, IpcHost},
    i18n::{I18nCatalog, Locale, MsgKey},
    logging::{self, LogOverrides, LoggingSettings, ProcessRole},
    mcp,
    models::{
        BrainPlan, Catalog, DecisionPlan, ModelBundle, ModelError, RoutePlan, SessionMeter,
        routing::RoutingConfig,
    },
    overlay::{self, Overlay},
    telemetry::JsonlLedger,
};

mod doctor;
#[cfg(target_os = "linux")]
#[rustfmt::skip]
mod headless;
mod interactive;

type Error = Box<dyn std::error::Error + Send + Sync>;

fn default_toml_path() -> Result<PathBuf, Error> {
    Ok(default_config_dir()
        .ok_or("Home directory unavailable")?
        .join("aries.toml"))
}

#[cfg(any(target_os = "macos", test))]
fn needs_appkit(cli: &Cli) -> bool {
    match &cli.command {
        Some(Command::Mcp {
            print_config,
            headless,
        }) => !print_config && !headless,
        Some(Command::Run { headless, .. }) => !headless,
        Some(Command::Doctor { .. })
        | Some(Command::SelfCheck)
        | Some(Command::Daemon(aries::cli::DaemonCommand::Run)) => true,
        Some(Command::Bench { gui, .. }) => *gui,
        _ => false,
    }
}

fn cli_routes(cli: &Cli) -> Result<RoutingConfig, Error> {
    let text_only = matches!(
        cli.command,
        Some(Command::Run {
            text_only: true,
            ..
        })
    );
    let mut config = match &cli.config {
        Some(file) => RoutingConfig::from_file(file)?,
        None if matches!(
            cli.command,
            Some(Command::Run { .. } | Command::Doctor { .. })
        ) =>
        {
            RoutingConfig::interactive(text_only)
        }
        None => RoutingConfig::default(),
    };
    if text_only {
        config.routing.speech = "disabled".into();
    }
    Ok(config)
}

fn cli_app_config(cli: &Cli) -> Result<AppConfig, Error> {
    let text_only = matches!(
        cli.command,
        Some(Command::Run {
            text_only: true,
            ..
        })
    );
    let mut config = if let Some(file) = &cli.config {
        AppConfig::from_toml_str(&std::fs::read_to_string(file)?)?
    } else if let Ok(default_file) = default_toml_path()
        && default_file.exists()
    {
        AppConfig::from_file(&default_file)?
    } else {
        aries::config::legacy::normalize_v03(&cli_routes(cli)?)?
    };
    if text_only || matches!(cli.command, Some(Command::Bench { .. })) {
        config.routing.speech = aries::config::RoleRoute::Named("disabled".into());
    }
    Ok(config)
}

fn management_app_config(cli: &Cli) -> Result<(PathBuf, AppConfig), Error> {
    if let Some(file) = &cli.config {
        let abs = std::path::absolute(file)?;
        return Ok((abs.clone(), AppConfig::from_file(&abs)?));
    }
    let path = default_toml_path()?;
    let app = if path.exists() {
        AppConfig::from_file(&path)?
    } else {
        AppConfig::default()
    };
    Ok((path, app))
}

fn run_dir() -> io::Result<PathBuf> {
    Ok(default_config_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "run directory"))?
        .join("run"))
}

fn sanitized_id(value: &str) -> String {
    let mut out: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.:".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || !out.as_bytes()[0].is_ascii_alphanumeric() {
        out.insert(0, 'x');
    }
    out.truncate(96);
    out
}

fn desktop_claim(app: &AppConfig) -> Result<Option<DesktopClaim>, Error> {
    if app.control.execution_mode >= ExecutionMode::DryRun {
        return Ok(None);
    }
    let dir = run_dir()?;
    fs_ensure_private_dir(&dir)?;
    Ok(Some(DesktopClaim::try_acquire(&dir)?))
}

/// A tool server has no speech or Brain turns. The resident host can also
/// supervise local work while an optional cloud route is unconfigured.
fn configure_host_roles(
    app: &mut AppConfig,
    store: &dyn CredentialsStore,
    mcp: bool,
) -> Result<(), ModelError> {
    if mcp {
        app.routing.speech = "disabled".into();
        app.routing.brain = "disabled".into();
    }
    let mut routing = app.routing.clone();
    for (role, route, fallback) in [
        ("brain", &mut routing.brain, "disabled"),
        ("speech", &mut routing.speech, "disabled"),
        ("decide", &mut routing.decide, "local"),
        ("motor", &mut routing.motor, "direct"),
        ("verify", &mut routing.verify, "os"),
    ] {
        let Some(provider) = app.active_provider(role, route)? else {
            continue;
        };
        match store.resolve(&provider) {
            Ok(_) => continue,
            Err(ModelError::MissingEnv { .. }) => {
                tracing::warn!(target: "aries::cli",
                    role,
                    fallback,
                    "Missing credential, using built-in route for this session"
                );
                *route = fallback.into();
                if role == "decide" {
                    // Losing a configured remote risk check cannot relax admission.
                    app.control.execution_mode =
                        app.control.execution_mode.max(ExecutionMode::StepConfirm);
                }
            }
            Err(error) => return Err(error),
        }
    }
    app.routing = routing;
    if app.routing.brain.provider() == "disabled" && app.routing.speech.provider() == "passthrough"
    {
        app.routing.speech = "disabled".into();
    }
    Ok(())
}

fn bind_runtime(
    app: &AppConfig,
    store: &dyn CredentialsStore,
    ledger: Arc<JsonlLedger>,
) -> Result<(ModelBundle, ControlRuntime, DecisionPlan), ModelError> {
    let plan = RoutePlan::resolve(app, &Catalog::builtin())?;
    let meter = SessionMeter::new(app.control.max_session_micro_usd);
    meter.set_usage_sink(aries::telemetry::usage::auxiliary_usage_sink(
        ledger.clone(),
    ));
    let mut models = plan.bind(app, store, Some(meter.clone()))?;
    models.speech =
        aries::models::speech::with_eot(models.speech, app.control.speech_eot.as_ref())?;
    let (provider, model, tariff) = match &plan.brain {
        BrainPlan::Remote(route) => (
            route.engine.as_str(),
            route.model.as_deref().unwrap_or("unknown"),
            route.tariff,
        ),
        BrainPlan::Disabled => ("disabled", "unknown", None),
    };
    let runtime = ControlRuntime {
        voice_output: aries::models::voice_output::build(
            &app.voice_output,
            None,
            meter.clone(),
        )?,
        pricing: Some(Arc::new(move |usage| {
            tariff.map(|rate| rate.quote_micro_usd(&usage))
        })),
        session_meter: Some(meter),
        telemetry: Some((ledger, sanitized_id(provider), sanitized_id(model))),
        ..Default::default()
    };
    Ok((models, runtime, plan.decide))
}

struct DesktopRuntime {
    desktop: Arc<dyn DesktopBackend>,
    models: ModelBundle,
    server: Option<DaemonServer>,
    bridge_overlay: Option<Arc<aries::overlay::bridge::BridgeOverlay>>,
}

/// Acquire exclusive input ownership before constructing any acting Owner.
/// Passive and attached benchmarks need only the capture and inference adapters.
async fn launch(
    command: &Command,
    mut app: AppConfig,
    hud: overlay::HudOptions,
    config_path: PathBuf,
    attached: bool,
    auto_hud: bool,
) -> Result<DesktopRuntime, Error> {
    let external = app.surface.source == aries::config::SurfaceSource::External;
    let resident = matches!(command, Command::Daemon(DaemonCommand::Run));
    let local = !attached && !matches!(command, Command::Bench { gui: false, .. });
    let claim = if local { desktop_claim(&app)? } else { None };
    let root = default_config_dir().ok_or("Home directory unavailable")?;
    let store = aries::config::LayeredCredentialsStore::new(
        aries::config::CredManStore::default(),
        EnvFileStore::new(root.join("env")),
    );
    let mcp = matches!(command, Command::Mcp { .. });
    if resident || mcp {
        configure_host_roles(&mut app, &store, mcp)?;
    }
    #[cfg(target_os = "linux")]
    if let Some(gap_ms) = app.control.x11_repeat_key_gap_ms {
        aries::desktop::X11Desktop::set_repeat_key_gap_ms(gap_ms);
    }
    let desktop: Arc<dyn DesktopBackend> = if external {
        let mut settings = app.surface.external.clone().ok_or("adapter_unavailable")?;
        settings.allow_control &= local && claim.is_some();
        let dir = run_dir()?;
        fs_ensure_private_dir(&dir)?;
        let target = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("surface.lock"))?;
        aries::surface::external::AdapterDesktop::launch(
            &settings,
            app.control.max_hold_ms,
            target,
        )
        .await?
    } else {
        #[cfg(target_os = "linux")]
        let native = if resident {
            desktop::platform_desktop_with_settings(&app.control)?
        } else {
            linux_desktop(command, &app.control)?
        };
        #[cfg(not(target_os = "linux"))]
        let native: Arc<dyn DesktopBackend> = {
            #[cfg(debug_assertions)]
            if std::env::var_os("ARIES_TEST_FAKE_DESKTOP").is_some_and(|v| v == "1") {
                Arc::new(desktop::FakeDesktop::new())
            } else {
                desktop::platform_desktop()?
            }
            #[cfg(not(debug_assertions))]
            desktop::platform_desktop()?
        };
        native
    };
    desktop.configure_exclusions(&app.privacy.excluded_apps)?;
    if !local {
        let models = aries::models::routing::build_models_for_app(&app, &store)?;
        return Ok(DesktopRuntime {
            desktop,
            models,
            server: None,
            bridge_overlay: None,
        });
    }
    let ledger = Arc::new(JsonlLedger::new(root.join("telemetry"))?);
    let (mut models, runtime, decision) = bind_runtime(&app, &store, ledger.clone())?;
    if matches!(command, Command::Run { dev: true, .. }) {
        models.brain = aries::models::brain::with_standalone_trace(models.brain);
    }
    let headless = match command {
        Command::Mcp { headless, .. } => *headless || !desktop.capabilities().capture,
        Command::Run { headless, .. } => *headless,
        _ => false,
    };
    let bridge_overlay = aries::overlay::bridge::is_ui_bridge_enabled()
        .then(|| Arc::new(aries::overlay::bridge::BridgeOverlay::new()));
    let use_cli_cursor = cfg!(windows)
        && bridge_overlay.is_none()
        && matches!(command, Command::Run { .. });
    let use_mcp_confirm = cfg!(windows)
        && bridge_overlay.is_none()
        && matches!(
            command,
            Command::Mcp { headless: false, .. } | Command::Daemon(DaemonCommand::Run)
        );
    let overlay: Arc<dyn Overlay> = if let Some(b) = bridge_overlay.clone() {
        b as Arc<dyn Overlay>
    } else if use_cli_cursor {
        Arc::new(aries::overlay::bridge::CursorOnlyOverlay::new())
    } else if use_mcp_confirm {
        Arc::new(aries::overlay::confirm_pipe::McpConfirmOverlay::default())
    } else {
        Arc::new(overlay::NoopOverlay::new())
    };
    let _ = auto_hud;
    let audio = if resident || matches!(command, Command::Run { .. }) {
        let audio_tap = audio::AudioTap::new();
        if !matches!(
            command,
            Command::Run {
                text_only: true,
                ..
            }
        ) && (models.capabilities.speech_input
            || models.capabilities.brain_audio_output
            || runtime.voice_output.is_some())
        {
            match audio::platform_audio_with_tap(Some(audio_tap)) {
                Ok(audio) => Some(audio),
                Err(_) if resident => {
                    tracing::warn!(target: "aries::cli", "daemon_audio_unavailable");
                    None
                }
                Err(e) => return Err(e.into()),
            }
        } else {
            None
        }
    } else {
        None
    };
    let watcher = (resident && app.watch.enabled && !external).then(|| {
        Watcher::new(
            &app,
            decision,
            runtime.session_meter.clone().expect("bound session meter"),
            models.decider.clone(),
            desktop.clone(),
            overlay.clone(),
        )
    });
    // Load saved hosted-screenshot consent and interrupt preferences so `aries run` matches the UI.
    let saved_prefs = aries::ui::state::UiPreferences::load_from(
        &aries::ui::state::UiPreferences::default_path(),
    );
    aries::ui::setup::set_hosted_screenshot_consent(saved_prefs.hosted_screenshot_consent);
    aries::control::physical_gate::set_pause_settings(
        saved_prefs.mouse_pauses,
        saved_prefs.keyboard_pauses,
    );
    let mut control_config = control::ControlConfig::from(&app);
    // Load permission mode ONLY from sealed local Credential Manager consent, never from config.toml.
    control_config.permission_mode = aries::control::permission::load_authorized_mode();
    control_config.mouse_pauses = saved_prefs.mouse_pauses;
    control_config.keyboard_pauses = saved_prefs.keyboard_pauses;
    aries::overlay::hud_snapshot::set_full_mode_indicator(control_config.permission_mode.is_full());
    control_config.ui_memory_enabled = true;
    let control = ControlHandle::start_with_runtime(
        control_config,
        desktop.clone(),
        overlay.clone(),
        audio.clone(),
        models.clone(),
        runtime,
    )
    .await?;
    if auto_hud && !overlay.is_visible_surface() {
        let _ = (hud.locale, MsgKey::HudAutoHidden);
    }
    // Standalone sessions use the same panel dispatcher and guarded mode
    // changes as the daemon, without binding IPC or hosting external agents.
    if !resident {
        app.uplinks.clear();
    }
    let mut server = DaemonServer::new_with_options(
        control,
        overlay,
        config_path,
        &app,
        ledger,
        Some(&hud),
        (!headless && !aries::tray::desktop_ui_running()).then(aries::tray::platform_tray),
        claim,
        resident.then(|| desktop.clone()),
    )?;
    if let Some(watcher) = watcher {
        server = server.with_watcher(watcher);
    }
    if let Some(audio) = audio {
        server = server.with_voice_device(audio);
    }
    Ok(DesktopRuntime {
        desktop,
        models,
        server: Some(server),
        bridge_overlay,
    })
}

fn read_daemon_logs(
    mut settings: LoggingSettings,
    overrides: &LogOverrides,
) -> io::Result<Vec<String>> {
    // Disabling writes does not preclude explicit reads of an earlier run.
    settings.max_file_bytes = LoggingSettings::default().max_file_bytes;
    let path = logging::resolve_target_path(&settings, overrides, ProcessRole::Daemon)?
        .expect("daemon log path");
    logging::tail(&path, 200)
}

fn log_overrides(cli: &Cli) -> Result<LogOverrides, logging::InitError> {
    Ok(LogOverrides {
        level: cli.log.clone(),
        format: cli.log_format.as_deref().map(str::parse).transpose()?,
        file: cli.log_file.clone(),
        base_dir: cli
            .config
            .as_deref()
            .and_then(|p| p.parent())
            .map(PathBuf::from),
        run_dir: run_dir().ok(),
    })
}

fn log_override_args(cli: &Cli) -> Vec<std::ffi::OsString> {
    let mut args = Vec::new();
    if let Some(level) = &cli.log {
        args.push(format!("--log={level}").into());
    }
    if let Some(format) = &cli.log_format {
        args.push(format!("--log-format={format}").into());
    }
    if let Some(path) = &cli.log_file {
        let mut arg = std::ffi::OsString::from("--log-file=");
        arg.push(path);
        args.push(arg);
    }
    args
}

const BOOTSTRAP: &str = "ARIES_DAEMON_BOOTSTRAP";

/// Only this private, non-inheritable duplicate can reach the parent. Ordinary
/// diagnostics (including those from libraries) never go to the bootstrap pipe.
#[derive(Default)]
struct Bootstrap(Option<std::fs::File>);

impl Bootstrap {
    fn detach() -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::fd::{AsFd, AsRawFd};
            let writer = io::stderr().as_fd().try_clone_to_owned()?;
            let null = std::fs::File::create("/dev/null")?;
            // SAFETY: null stays open for dup2, which atomically replaces fd 2.
            if unsafe { libc::dup2(null.as_raw_fd(), libc::STDERR_FILENO) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(Some(writer.into())))
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::{AsHandle, AsRawHandle, IntoRawHandle};
            use windows_sys::Win32::{
                Foundation::CloseHandle,
                System::Console::{STD_ERROR_HANDLE, SetStdHandle},
            };
            let stderr = io::stderr();
            let writer = stderr.as_handle().try_clone_to_owned()?;
            let null = std::fs::File::create("NUL")?;
            // SAFETY: single-threaded child. Transfer NUL to the process and
            // close only the original pipe handle, never the owned duplicate.
            let old = stderr.as_raw_handle();
            if unsafe { SetStdHandle(STD_ERROR_HANDLE, null.as_raw_handle()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let _ = null.into_raw_handle();
            unsafe {
                CloseHandle(old);
            }
            Ok(Self(Some(writer.into())))
        }
    }

    fn fail(&mut self, stage: StartupStage, err: &(dyn std::error::Error + 'static)) {
        let Some(mut writer) = self.0.take() else {
            return;
        };
        let io = err
            .downcast_ref::<io::Error>()
            .or_else(|| err.source()?.downcast_ref::<io::Error>());
        let code = if matches!(stage, StartupStage::Config)
            || matches!(
                err.downcast_ref::<ModelError>(),
                Some(ModelError::Config(_))
            ) {
            StartupCode::InvalidConfig
        } else if io.is_some_and(|e| {
            matches!(
                e.kind(),
                io::ErrorKind::AddrInUse | io::ErrorKind::AlreadyExists
            )
        }) || matches!(
            err.downcast_ref::<control::ClaimError>(),
            Some(control::ClaimError::Busy(_))
        ) {
            StartupCode::Busy
        } else if matches!(stage, StartupStage::DesktopInit | StartupStage::IpcBind) {
            StartupCode::Unavailable
        } else {
            StartupCode::Failed
        };
        let report = StartupFailure {
            stage,
            code,
            os_error: io.and_then(io::Error::raw_os_error),
        };
        if let Ok(bytes) = serde_json::to_vec(&report) {
            let _ = writer.write_all(&bytes);
        }
    }
}

// Forward only CLI overrides. The process that owns the HUD reads its own
// config and detects its own locale when the user omitted an option.
fn hud_override_args(cli: &Cli) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(monitor) = &cli.hud_monitor {
        args.push(format!("--hud-monitor={monitor}"));
    }
    if cli.hud.is_some() {
        args.extend(["--hud".into(), "auto".into()]);
    }
    if let Some(locale) = cli.locale {
        args.extend(["--locale".into(), locale.tag().into()]);
    }
    for (flag, value) in [
        ("--hud-anchor", serde_json::to_value(cli.hud_anchor)),
        ("--hud-style", serde_json::to_value(cli.hud_style)),
    ] {
        if let Ok(serde_json::Value::String(value)) = value {
            args.extend([flag.into(), value]);
        }
    }
    if let Some(skin) = &cli.skin {
        // Skin IDs can start with a dash. Keep the value attached to its flag.
        args.push(format!("--skin={}", skin.as_str()));
    }
    if cli.hud_top_offset != overlay::DEFAULT_TOP_OFFSET {
        args.extend(["--hud-top-offset".into(), cli.hud_top_offset.to_string()]);
    }
    if let Some(scale) = cli.hud_scale {
        args.extend(["--hud-scale".into(), scale.to_string()]);
    }
    args
}

struct LocalDaemonProcess {
    config: Option<PathBuf>,
    hud_args: Vec<String>,
    log_args: Vec<std::ffi::OsString>,
    #[cfg(target_os = "linux")]
    session: Option<aries::session::Session>,
    hud: overlay::HudOptions,
    app: AppConfig,
    config_path: PathBuf,
}

impl LocalDaemonProcess {
    fn from_cli(cli: &Cli, app: AppConfig, config_path: PathBuf) -> Self {
        Self {
            config: cli.config.clone(),
            hud_args: hud_override_args(cli),
            log_args: log_override_args(cli),
            #[cfg(target_os = "linux")]
            session: cli.session,
            hud: cli.hud_options(&app),
            app,
            config_path,
        }
    }

    async fn run_until_signal(
        &self,
        bootstrap: &mut Bootstrap,
    ) -> Result<Option<ExitStatusCode>, Error> {
        let session = launch(
            &Command::Daemon(DaemonCommand::Run),
            self.app.clone(),
            self.hud.clone(),
            self.config_path.clone(),
            false,
            self.hud_args.iter().any(|arg| arg == "--hud"),
        )
        .await
        .inspect_err(|e| bootstrap.fail(StartupStage::DesktopInit, e.as_ref()))?;
        let server = session.server.expect("daemon owns its local session");
        let mut task = match spawn_ipc_server(default_ipc_endpoint(), server.clone()) {
            Ok(task) => task,
            Err(error) => {
                bootstrap.fail(StartupStage::IpcBind, &error);
                let _ = server.host().control().stop().await;
                return Err(error.into());
            }
        };
        drop(bootstrap.0.take());
        tracing::info!(target: "aries::daemon", "daemon_ready");
        let shutdown = async {
            #[cfg(unix)]
            {
                let mut sigterm =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                tokio::select! {
                    r = tokio::signal::ctrl_c() => r.map(|()| ExitStatusCode::SigInt),
                    _ = sigterm.recv() => Ok(ExitStatusCode::SigTerm),
                }
            }
            #[cfg(not(unix))]
            {
                tokio::signal::ctrl_c()
                    .await
                    .map(|()| ExitStatusCode::SigInt)
            }
        };
        tokio::select! {
            res = &mut task => {
                res.map_err(io::Error::other)??;
                Ok(None)
            }
            sig = shutdown => {
                server.cancellation_token().cancel();
                task.await.map_err(io::Error::other)??;
                Ok(Some(sig?))
            }
        }
    }
}

impl DaemonProcess for LocalDaemonProcess {
    fn run(&self) -> futures::future::BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            self.run_until_signal(&mut Bootstrap::default())
                .await
                .map_err(io::Error::other)?;
            Ok(())
        })
    }

    fn start(&self) -> io::Result<u32> {
        let exe = std::env::current_exe()?;
        let dir = run_dir()?;
        fs_ensure_private_dir(&dir)?;
        let mut cmd = std::process::Command::new(exe);
        if let Some(cfg) = &self.config {
            cmd.args(["--config"]).arg(cfg);
        }
        cmd.args(&self.hud_args).args(&self.log_args);
        #[cfg(target_os = "linux")]
        if let Some(session) = self.session {
            cmd.args(["--session", session.id()]);
        }
        cmd.args(["daemon", "run"])
            .stdin(std::process::Stdio::null())
            .env(BOOTSTRAP, "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::Foundation::{
                HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
            };

            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetStdHandle(n_std_handle: u32) -> *mut core::ffi::c_void;
            }

            // Inheriting the launcher's pipe writers keeps the UI waiting for EOF.
            for stream in [-10i32, -11, -12] {
                let handle = unsafe { GetStdHandle(stream as u32) };
                if !handle.is_null()
                    && handle != INVALID_HANDLE_VALUE
                    && unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            cmd.creation_flags(0x0800_0000 | 0x0000_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
        }
        let mut child = cmd.spawn()?;
        let pipe = child.stderr.take().expect("piped bootstrap");
        let (send, report) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if pipe.take(4096).read_to_end(&mut bytes).is_ok()
                && bytes.len() < 4096
                && let Ok(failure) = serde_json::from_slice::<StartupFailure>(&bytes)
            {
                let _ = send.send(failure);
            }
        });
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let probe = std::thread::spawn(move || -> io::Result<()> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let client = LocalIpcClient::connect_default();
            while std::time::Instant::now() < deadline {
                if let Some(status) = child.try_wait()? {
                    if let Ok(failure) = report.recv_timeout(std::time::Duration::from_millis(200))
                    {
                        return Err(io::Error::other(failure));
                    }
                    return Err(io::Error::other(format!("daemon exited early ({status})")));
                }
                if let Ok(IpcResponse::Status(status)) =
                    rt.block_on(client.request(IpcRequest::Status))
                    && status.instance.as_ref().is_some_and(|meta| {
                        meta.pid == pid
                            && meta.protocol_version == aries::host::IPC_PROTOCOL_VERSION
                    })
                {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            child.kill()?;
            child.wait()?;
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "daemon did not become ready",
            ))
        });
        probe
            .join()
            .map_err(|_| io::Error::other("probe panicked"))??;
        Ok(pid)
    }

    fn logs(&self) -> io::Result<Vec<String>> {
        read_daemon_logs(
            self.app.logging.clone(),
            &LogOverrides {
                base_dir: self.config_path.parent().map(PathBuf::from),
                ..Default::default()
            },
        )
    }
}

fn fs_ensure_private_dir(dir: &std::path::Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Whether a question may be put to the user. `aries mcp` never asks, even
/// on a terminal: stdin carries the protocol, so a prompt would corrupt it.
#[cfg(target_os = "linux")]
fn may_ask(command: &Command, stdin_is_terminal: bool, stderr_is_terminal: bool) -> bool {
    !matches!(command, Command::Mcp { .. }) && stdin_is_terminal && stderr_is_terminal
}

/// What to do about the session decision. Free of I/O so the policy can be tested.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Connect to the desktop the decision describes.
    Connect,
    /// Carry on without a display: conversation and tool discovery only.
    NoDisplay(String),
    /// Ask the user which display server this is.
    Ask(String),
    /// Nobody can be asked, so use what the session itself declares.
    Assume(aries::session::Session, String),
    Fail(String),
}

#[cfg(target_os = "linux")]
const HOW_TO_CHOOSE: &str =
    "Choose with --session wayland or --session x11, or set ARIES_SESSION.";

/// `optional_display`: the command is useful without a desktop (`mcp`,
/// `run --headless`). `explicit`: the user named the session with `--session`
/// or `ARIES_SESSION`, so a problem with it is theirs to hear about rather
/// than something to work around. `may_ask`: a question can safely be put.
#[cfg(target_os = "linux")]
fn plan(
    outcome: &aries::session::Outcome,
    optional_display: bool,
    explicit: bool,
    may_ask: bool,
) -> Plan {
    use aries::session::Outcome;
    match outcome {
        Outcome::Ready { .. } => Plan::Connect,
        Outcome::Headless if optional_display => {
            Plan::NoDisplay("No display found. Desktop actions are unavailable.".into())
        }
        Outcome::Headless => Plan::Fail(
            "No display found. Run inside a graphical session, or use \
             `aries run --headless --text-only` for conversation only."
                .into(),
        ),
        // Variables point at a display server that is not there. As without any
        // display, these commands still offer conversation and tool discovery.
        Outcome::Unreachable { reason } if optional_display => {
            Plan::NoDisplay(format!("{reason}. Desktop actions are unavailable."))
        }
        Outcome::Unreachable { reason } => Plan::Fail(reason.clone()),
        // A build that cannot drive the detected desktop is no worse off than
        // having no display. But if the user asked for exactly this, say so.
        Outcome::Unsupported { reason, .. } if optional_display && !explicit => {
            Plan::NoDisplay(format!("{reason}. Desktop actions are unavailable."))
        }
        Outcome::Unsupported { reason, .. } => Plan::Fail(reason.clone()),
        // The user's own input was wrong, for example a mistyped
        // ARIES_SESSION. Asking would paper over it.
        Outcome::NeedsChoice {
            reason,
            fallback: None,
        } => Plan::Fail(format!("{reason}. {HOW_TO_CHOOSE}")),
        Outcome::NeedsChoice { reason, .. } if may_ask => Plan::Ask(reason.clone()),
        // Where the signals merely disagree, do what Aries did before it
        // could tell, rather than refuse to start.
        Outcome::NeedsChoice {
            reason,
            fallback: Some(session),
        } => Plan::Assume(*session, reason.clone()),
    }
}

/// Whether native Wayland is what the decision needs, so that failing to start
/// it is the new code's doing and not the user's X11 setup.
#[cfg(target_os = "linux")]
fn needs_wayland(outcome: &aries::session::Outcome) -> bool {
    use aries::session::{Outcome, Session};
    match outcome {
        Outcome::Ready { control, .. } => control.backend == Session::Wayland,
        Outcome::Unsupported { session, .. } => *session == Session::Wayland,
        _ => false,
    }
}

/// Picks the display backend with as little user effort as possible: detect it,
/// else use the remembered answer, else ask, else explain how to choose.
///
/// Only the policy lives here: when a missing display is acceptable and when
/// asking is safe. The decision itself comes from `session::resolve`, which
/// `platform_desktop`, `doctor` and the overlay share, so it is made once.
#[cfg(target_os = "linux")]
fn linux_desktop(
    command: &Command,
    settings: &aries::config::ControlSettings,
) -> Result<Arc<dyn DesktopBackend>, Error> {
    use aries::session::{self, Outcome};
    use std::io::IsTerminal;

    // These can run without a display, for conversation and tool discovery.
    let optional_display = matches!(
        command,
        Command::Mcp { .. } | Command::Run { headless: true, .. }
    );
    let may_ask = may_ask(
        command,
        io::stdin().is_terminal(),
        io::stderr().is_terminal(),
    );

    let outcome = session::resolve();
    let named = matches!(
        &outcome,
        Outcome::Ready {
            how: session::How::Requested(_),
            ..
        } | Outcome::Unsupported {
            how: session::How::Requested(_),
            ..
        }
    );
    // A question or an assumption settles the session, and the decision is made
    // again with it. A session settled this way was not named by the user up
    // front, so it is not held to the strictness of `--session`.
    let (outcome, explicit, step) = match plan(&outcome, optional_display, named, may_ask) {
        Plan::Ask(reason) => {
            let answer = session::ask(&reason, &mut io::stdin().lock(), &mut io::stderr())?
                .ok_or(HOW_TO_CHOOSE)?;
            session::set_requested(answer.session);
            if answer.remember {
                let path = session::remember(answer.session)?;
                eprintln!(
                    "Saved to {}. To be asked again, run with --forget-session, \
                     for example `aries run --forget-session`.",
                    path.display()
                );
            }
            let outcome = session::resolve();
            let step = plan(&outcome, optional_display, false, false);
            (outcome, false, step)
        }
        Plan::Assume(session, reason) => {
            eprintln!("{reason}. Using {session}. {HOW_TO_CHOOSE}");
            session::set_requested(session);
            let outcome = session::resolve();
            let step = plan(&outcome, optional_display, false, false);
            (outcome, false, step)
        }
        step => (outcome, named, step),
    };
    match step {
        Plan::NoDisplay(why) => {
            eprintln!("{why}");
            return Ok(Arc::new(headless::NoDisplay));
        }
        Plan::Fail(reason) => return Err(reason.into()),
        Plan::Connect => {}
        Plan::Ask(_) | Plan::Assume(..) => unreachable!("a settled session needs no question"),
    }
    if let Outcome::Ready { session, .. } = &outcome {
        tracing::info!(target: "aries::cli", backend = %session, "display_selected");
    }
    match desktop::platform_desktop_with_settings(settings) {
        // The same courtesy once the backend was actually tried: no capture helper, a
        // compositor that went away, or a build without Wayland.
        Err(e) if optional_display && !explicit && needs_wayland(&outcome) => {
            eprintln!("{e}. Desktop actions are unavailable.");
            Ok(Arc::new(headless::NoDisplay))
        }
        other => Ok(other?),
    }
}

#[derive(Debug)]
struct ExitCodeError {
    code: ExitStatusCode,
    announce: bool,
}

impl std::fmt::Display for ExitCodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&aries::cli::machine_error(self.code))
    }
}

impl std::error::Error for ExitCodeError {}

// IPC and onboarding commands must keep working without a readable configuration.
fn output_locale(cli: &Cli) -> Locale {
    if cli.json {
        return Locale::En;
    }
    cli.locale.unwrap_or_else(|| {
        management_app_config(cli)
            .map(|(_, app)| cli.hud_options(&app).locale)
            .unwrap_or_else(|_| Locale::detect_system())
    })
}

async fn handle_codex_oauth(action: CodexOAuthCommand, json_out: bool) -> Result<(), Error> {
    use aries::models::codex_oauth::{
        CALLBACK_HOST, CALLBACK_PORT, CALLBACK_TIMEOUT, CodexOAuthManager, build_authorize_url,
        generate_pkce_session, parse_and_verify_callback, wait_for_local_callback,
    };
    use aries::models::brain::codex_responses::{CodexResponsesClient, CodexStreamOutcome};

    let auth = Arc::new(CodexOAuthManager::production());
    match action {
        CodexOAuthCommand::Login { manual } => {
            let session = generate_pkce_session()?;
            let auth_url = build_authorize_url(auth.endpoints(), &session)?;
            println!("Open this URL in your browser to sign in with CodexOAuth:\n\n  {auth_url}\n");
            #[cfg(windows)]
            {
                use std::ffi::OsStr;
                use std::os::windows::ffi::OsStrExt;
                use std::ptr::{null, null_mut};
                use windows_sys::Win32::UI::Shell::ShellExecuteW;
                use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

                let op: Vec<u16> = OsStr::new("open").encode_wide().chain([0]).collect();
                let target: Vec<u16> = OsStr::new(&auth_url).encode_wide().chain([0]).collect();
                let _ = unsafe {
                    ShellExecuteW(
                        null_mut(),
                        op.as_ptr(),
                        target.as_ptr(),
                        null(),
                        null(),
                        SW_SHOWNORMAL,
                    )
                };
            }
            let code = if manual {
                print!("Paste the full callback URL from your browser address bar: ");
                io::stdout().flush()?;
                let mut line = String::new();
                io::stdin().read_line(&mut line)?;
                parse_and_verify_callback(&line, &session.state)?
            } else {
                let addr: std::net::SocketAddr = format!("{CALLBACK_HOST}:{CALLBACK_PORT}").parse()?;
                println!("Waiting up to 5 minutes for callback on http://{addr}/auth/callback ...");
                match wait_for_local_callback(addr, &session.state, CALLBACK_TIMEOUT).await {
                    Ok(code) => code,
                    Err(e) => {
                        eprintln!("Local callback failed ({e}).");
                        print!("Fallback — paste the full callback URL (or press Enter to abort): ");
                        io::stdout().flush()?;
                        let mut line = String::new();
                        io::stdin().read_line(&mut line)?;
                        if line.trim().is_empty() {
                            return Err(e.into());
                        }
                        parse_and_verify_callback(&line, &session.state)?
                    }
                }
            };
            let tokens = auth.exchange_code(&code, &session.code_verifier).await?;
            if json_out {
                println!(
                    "{}",
                    serde_json::json!({
                        "signed_in": true,
                        "email": tokens.account.email,
                        "chatgpt_account_id": tokens.account.chatgpt_account_id,
                        "chatgpt_plan_type": tokens.account.chatgpt_plan_type,
                    })
                );
            } else {
                println!(
                    "Signed in as {} (plan: {}).",
                    tokens.account.email.as_deref().unwrap_or("unknown"),
                    tokens.account.chatgpt_plan_type.as_deref().unwrap_or("unknown"),
                );
            }
        }
        CodexOAuthCommand::Logout => {
            auth.logout()?;
            if json_out {
                println!("{}", serde_json::json!({ "signed_in": false }));
            } else {
                println!("Signed out of OpenAI Codex. Stored tokens deleted.");
            }
        }
        CodexOAuthCommand::Status => {
            let status = auth.status()?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else if status.signed_in {
                println!(
                    "Signed in: {}\nPlan: {}\nAccount ID: {}\nNeeds refresh: {}",
                    status.email.as_deref().unwrap_or("unknown"),
                    status.chatgpt_plan_type.as_deref().unwrap_or("unknown"),
                    status.chatgpt_account_id.as_deref().unwrap_or("none"),
                    status.needs_refresh,
                );
            } else {
                println!("Not signed in.");
            }
        }
        CodexOAuthCommand::Models => {
            let client = CodexResponsesClient::production(auth);
            let models = client.list_models().await?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&models)?);
            } else if models.is_empty() {
                println!("No models returned for this account.");
            } else {
                for m in models {
                    println!("{}  ({})", m.id, m.display_name);
                }
            }
        }
        CodexOAuthCommand::Prompt {
            text,
            model,
            instructions,
        } => {
            let client = CodexResponsesClient::production(auth);
            let chosen_model = match model {
                Some(m) => m,
                None => {
                    let models = client.list_models().await?;
                    models
                        .into_iter()
                        .next()
                        .map(|m| m.id)
                        .ok_or("No models returned for this account; pass --model explicitly.")?
                }
            };
            let input = vec![serde_json::json!({
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": text }]
            })];
            let mut stdout = io::stdout();
            let outcome = client
                .stream_responses(&chosen_model, instructions.as_deref(), input, |delta| {
                    let _ = stdout.write_all(delta.as_bytes());
                    let _ = stdout.flush();
                })
                .await?;
            println!();
            match outcome {
                CodexStreamOutcome::Completed { .. } => {}
                CodexStreamOutcome::Failed { code, message } => {
                    return Err(format!("Codex stream failed ({code}): {message}").into());
                }
                CodexStreamOutcome::Incomplete { reason } => {
                    return Err(format!("Codex stream incomplete: {reason}").into());
                }
                CodexStreamOutcome::Interrupted { .. } => {
                    return Err("Codex stream interrupted before completion.".into());
                }
            }
        }
    }
    Ok(())
}

async fn execute(mut cli: Cli, bootstrap: &mut Bootstrap) -> Result<(), Error> {
    // These commands must work before onboarding and never start a desktop.
    match cli.command.take() {
        Some(Command::Credential(action)) => {
            let store = aries::config::CredManStore::default();
            print_result_localized(
                &aries::cli::dispatch_credentials_credman(&store, action)?,
                cli.json,
                output_locale(&cli),
            )?;
            return Ok(());
        }
        Some(Command::CodexOAuth(action)) => {
            let path = cli.config.map_or_else(default_toml_path, Ok)?;
            let cfg = if path.exists() {
                AppConfig::from_file(&path)?
            } else {
                AppConfig::default()
            };
            if !cfg.codex_oauth.enabled {
                return Err(aries::models::codex_oauth::CodexOAuthError::Disabled.into());
            }
            handle_codex_oauth(action, cli.json).await?;
            return Ok(());
        }
        Some(Command::Keys(KeysCommand::Import { path })) => {
            let store = aries::config::CredManStore::default();
            let result = aries::cli::dispatch_keys_import(&store, &path)?;
            if cli.json {
                print_result_localized(&result, true, output_locale(&cli))?;
            } else {
                if let Some(entries) = result["keys"].as_array() {
                    for entry in entries {
                        let name = entry["name"].as_str().unwrap_or("?");
                        let status = entry["status"].as_str().unwrap_or("?");
                        println!("{name}: {status}");
                    }
                }
                let deleted = result["file_deleted"].as_bool().unwrap_or(false);
                if deleted {
                    println!("All keys verified. Deleted {}", path.display());
                } else {
                    println!("Not all keys verified. Kept {}", path.display());
                }
            }
            return Ok(());
        }
        Some(Command::Mode { action }) => {
            use aries::cli::ModeCommand;
            use aries::control::permission;
            match action.unwrap_or(ModeCommand::Status) {
                ModeCommand::Status => {
                    let mode = permission::load_authorized_mode();
                    if cli.json {
                        println!("{}", serde_json::json!({ "permission_mode": mode.as_str() }));
                    } else {
                        println!("{}", mode.as_str());
                    }
                }
                ModeCommand::Ask => {
                    permission::store_ask_mode()?;
                    aries::overlay::hud_snapshot::set_full_mode_indicator(false);
                    if cli.json {
                        println!("{}", serde_json::json!({ "permission_mode": "ask" }));
                    } else {
                        println!("Permission mode set to ask.");
                    }
                }
                ModeCommand::Full => {
                    let msg = "Full mode can only be enabled from the Aries main window (Settings -> Permission mode).";
                    if cli.json {
                        println!("{}", serde_json::json!({ "permission_mode": permission::load_authorized_mode().as_str(), "error": msg }));
                    } else {
                        eprintln!("{msg}");
                    }
                    std::process::exit(2);
                }
            }
            return Ok(());
        }
        Some(Command::Config(action)) => {
            let hud_locale = output_locale(&cli);
            let path = cli.config.map_or_else(default_toml_path, Ok)?;
            let value = dispatch_config(&path, action)?;
            if !cli.json
                && let Some(diff) = value["diff"].as_str()
            {
                print!("{diff}");
            } else {
                print_result_localized(&value, cli.json, hud_locale)?;
            }
            return Ok(());
        }
        Some(Command::Provider(action)) => {
            let hud_locale = output_locale(&cli);
            let path = cli.config.map_or_else(default_toml_path, Ok)?;
            print_result_localized(
                &dispatch_provider(&path, action).await?,
                cli.json,
                hud_locale,
            )?;
            return Ok(());
        }
        command => cli.command = command,
    }
    if let Some(Command::Doctor { auth, all_routes }) = cli.command {
        let app = cli_app_config(&cli)?;
        let hud = cli.hud_options(&app);
        return doctor::run(&app, all_routes, auth, cli.json, hud).await;
    }
    if matches!(cli.command, Some(Command::Ui)) {
        return Err("Command::Ui must be started from the main thread".into());
    }
    match cli.command {
        Some(Command::Events { after, .. }) => {
            let response = LocalIpcClient::connect_default()
                .request(IpcRequest::ReadSessionEvents { after })
                .await;
            let events = match response {
                Ok(IpcResponse::SessionEvents(events)) => events,
                other => {
                    return Err(Box::new(ExitCodeError {
                        code: ipc_output(other).err().unwrap_or(ExitStatusCode::Runtime),
                        announce: true,
                    }));
                }
            };
            let mut stdout = io::stdout().lock();
            for event in events {
                serde_json::to_writer(&mut stdout, &event)?;
                writeln!(stdout)?;
            }
            return Ok(());
        }
        Some(Command::Daemon(DaemonCommand::Logs)) => {
            let settings = management_app_config(&cli)
                .map(|(_, app)| app.logging)
                .unwrap_or_default();
            let logs =
                read_daemon_logs(settings, &log_overrides(&cli)?).map_err(|_| ExitCodeError {
                    code: ExitStatusCode::Runtime,
                    announce: true,
                })?;
            print_result_localized(
                &serde_json::json!({"logs": logs}),
                cli.json,
                output_locale(&cli),
            )?;
            return Ok(());
        }
        Some(
            Command::Daemon(DaemonCommand::Status | DaemonCommand::Stop)
            | Command::Session(_),
        ) => {
            let ipc = LocalIpcClient::connect_default();
            let result = match cli.command.take() {
                Some(Command::Daemon(DaemonCommand::Status)) => {
                    ipc.request(IpcRequest::StatusCurrent).await
                }
                Some(Command::Daemon(DaemonCommand::Stop)) => {
                    ipc.request(IpcRequest::Shutdown).await
                }
                Some(Command::Session(action)) => dispatch_session(&ipc, action).await,
                _ => unreachable!(),
            };
            let value = ipc_output(result).map_err(|code| ExitCodeError {
                code,
                announce: true,
            })?;
            print_result_localized(&value, cli.json, output_locale(&cli))?;
            return Ok(());
        }
        _ => {}
    }
    if matches!(
        cli.command,
        Some(
            Command::Daemon(_)
                | Command::Memory { .. }
                | Command::Connect { .. }
                | Command::Disconnect { .. }
                | Command::Usage { .. }
                | Command::History { .. }
                | Command::SelfCheck
        )
    ) {
        let (config_path, app) = match management_app_config(&cli) {
            // Let the child validate and report its own configuration.
            Err(_) if matches!(cli.command, Some(Command::Daemon(DaemonCommand::Start))) => (
                cli.config.clone().map_or_else(default_toml_path, Ok)?,
                AppConfig::default(),
            ),
            other => other.inspect_err(|e| bootstrap.fail(StartupStage::Config, e.as_ref()))?,
        };
        let config_root = default_config_dir().ok_or("Home directory unavailable")?;
        let ledger = JsonlLedger::new(config_root.join("telemetry"))?;
        let memory_store = MemoryStore::new(&config_root, &app.memory.profile)?;
        let ipc = LocalIpcClient::connect_default();
        let process = LocalDaemonProcess::from_cli(&cli, app.clone(), config_path);
        let hud_locale = process.hud.locale;
        if matches!(cli.command, Some(Command::Daemon(DaemonCommand::Run))) {
            let _daemon_cursor =
                cfg!(windows).then(aries::ui::cursor_win32::spawn_cursor_overlay);
            match process.run_until_signal(bootstrap).await {
                Ok(Some(code)) => {
                    return Err(Box::new(ExitCodeError {
                        code,
                        announce: false,
                    }));
                }
                Ok(None) => {
                    print_result_localized(
                        &serde_json::json!({"state":"stopped"}),
                        cli.json,
                        hud_locale,
                    )?;
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        match dispatch_management(&mut cli, &app, &ipc, &process, &ledger, &memory_store).await {
            Ok(Some(value)) => {
                print_result_localized(&value, cli.json, hud_locale)?;
                return Ok(());
            }
            Ok(None) => {}
            Err(err) => {
                let announce = err.json.is_none() && err.detail.is_none();
                if let Some(json) = err.json
                    && (cli.json || err.detail.is_none())
                {
                    print_result_localized(&json, true, hud_locale)?;
                    eprintln!("{}", machine_error(err.code));
                } else if !cli.json
                    && let Some(detail) = err.detail
                {
                    eprintln!("{detail}");
                }
                return Err(Box::new(ExitCodeError {
                    code: err.code,
                    announce,
                }));
            }
        }
    }
    let app = cli_app_config(&cli)?;
    let command = cli.command.take().ok_or("Missing command")?;
    let observe_only = matches!(command, Command::Bench { gui: false, .. });
    let attached = if observe_only {
        None
    } else {
        IpcHost::attach(Arc::new(LocalIpcClient::connect_default())).await?
    };
    if attached.is_some()
        && (cli.log.is_some() || cli.log_format.is_some() || cli.log_file.is_some())
    {
        eprintln!(
            "{}",
            I18nCatalog::new(cli.hud_options(&app).locale).text(MsgKey::LogClientOverrideNotice)
        );
    }
    if let Some(host) = &attached
        && !matches!(command, Command::Bench { .. })
    {
        if matches!(command, Command::Run { dev: true, .. }) {
            return Err("--dev requires a standalone session. A daemon is already running.".into());
        }
        if cli.hud.is_some() {
            let status = host.daemon_status().await?;
            if let Some(state) = status.session.supervision
                && !state.hud_visible
            {
                eprintln!(
                    "{}",
                    I18nCatalog::new(cli.hud_options(&app).locale).text(MsgKey::HudAutoHidden)
                );
            }
        }
        let work = async {
            match command {
                Command::Mcp { .. } => {
                    tracing::info!(target: "aries::cli", "MCP ready over resident daemon IPC");
                    Ok(mcp::serve_stdio_over_ipc(host).await?)
                }
                Command::Run { prompt, .. } => interactive::attached(host, prompt).await,
                _ => unreachable!(),
            }
        };
        return tokio::select! {
            result = work => result,
            signal = tokio::signal::ctrl_c() => {
                signal?;
                Err(interrupted())
            }
        };
    }
    let config_path = match &cli.config {
        Some(path) => std::path::absolute(path)?,
        None => default_toml_path()?,
    };
    let capture = control::ControlConfig::from(&app).capture;
    if matches!(command, Command::Run { .. }) && app.routing.brain.provider() == "disabled" {
        eprintln!(
            "No brain selected. Set DEEPSEEK_API_KEY or GEMINI_API_KEY, or choose a profile with --config."
        );
    }
    let hud = cli.hud_options(&app);
    let hud_locale = hud.locale;
    let DesktopRuntime {
        server,
        models,
        desktop,
        bridge_overlay,
    } = launch(
        &command,
        app,
        hud,
        config_path,
        attached.is_some(),
        cli.hud.is_some(),
    )
    .await?;
    let panel = server.as_ref().map(DaemonServer::run_background);
    let host = server.as_ref().map(DaemonServer::host);
    let work = async {
        match command {
            Command::Run { prompt, .. } => {
                let _cli_cursor = (cfg!(windows) && bridge_overlay.is_none())
                    .then(aries::ui::cursor_win32::spawn_cursor_overlay);
                interactive::run_with_bridge(
                    host.unwrap().control(),
                    prompt,
                    hud_locale,
                    bridge_overlay.as_deref(),
                )
                .await?;
            }
            Command::Bench { output, .. } => {
                let session = match (host, &attached) {
                    (Some(host), _) => bench::BenchSession::Local(host),
                    (_, Some(remote)) => bench::BenchSession::Attached(remote, capture),
                    _ => bench::BenchSession::Observe(capture),
                };
                bench::run_benchmarks(&output, &*desktop, &models, Some(session)).await?;
                if cli.json {
                    let mut report = std::fs::File::open(output.join(bench::SUMMARY_JSON))?;
                    let mut stdout = io::stdout().lock();
                    io::copy(&mut report, &mut stdout)?;
                    writeln!(stdout)?;
                } else {
                    print_result_localized(&serde_json::json!({"path":output}), false, hud_locale)?;
                }
            }
            Command::Mcp { headless, .. } => {
                let _mcp_cursor = (cfg!(windows) && !headless && bridge_overlay.is_none())
                    .then(aries::ui::cursor_win32::spawn_cursor_overlay);
                tracing::info!(target: "aries::cli", "MCP ready on standard I/O");
                mcp::serve_stdio(host.unwrap()).await?;
            }
            _ => unreachable!(),
        }
        Ok::<_, Error>(())
    };
    let cancel = server
        .as_ref()
        .map(DaemonServer::cancellation_token)
        .unwrap_or_default();
    let result = tokio::select! {
        result = work => result,
        signal = tokio::signal::ctrl_c() => {
            signal?;
            Err(interrupted())
        },
        _ = cancel.cancelled() => Ok(()),
    };
    if let Some(panel) = panel {
        cancel.cancel();
        panel.await?;
    }
    result
}

fn interrupted() -> Error {
    Box::new(ExitCodeError {
        code: ExitStatusCode::SigInt,
        announce: true,
    })
}

/// Initialize the guarded in-process control runtime and `LocalHost` for `aries ui`.
///
/// Missing config or provider credentials degrade gracefully to disabled routes so
/// the onboarding wizard and Settings window remain usable on first launch.
async fn launch_ui_runtime(
    cli: &Cli,
) -> Result<(Arc<dyn aries::host::Host>, aries::host::UiOverlayBridge), Error> {
    let mut app = match cli_app_config(cli) {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::warn!(target: "aries::cli", error = %err, "ui_config_fallback_default");
            AppConfig::default()
        }
    };
    let root = default_config_dir().ok_or("Home directory unavailable")?;
    let store = aries::config::LayeredCredentialsStore::new(
        aries::config::CredManStore::default(),
        EnvFileStore::new(root.join("env")),
    );
    let saved_prefs = aries::ui::state::UiPreferences::load_from(
        &aries::ui::state::UiPreferences::default_path(),
    );
    aries::ui::setup::set_hosted_screenshot_consent(saved_prefs.hosted_screenshot_consent);
    aries::control::physical_gate::set_pause_settings(
        saved_prefs.mouse_pauses,
        saved_prefs.keyboard_pauses,
    );
    let permission_mode = aries::control::permission::load_authorized_mode();
    aries::overlay::hud_snapshot::set_full_mode_indicator(permission_mode.is_full());

    let desktop: Arc<dyn DesktopBackend> = {
        #[cfg(debug_assertions)]
        if std::env::var_os("ARIES_TEST_FAKE_DESKTOP").is_some_and(|v| v == "1") {
            Arc::new(desktop::FakeDesktop::new())
        } else {
            desktop::platform_desktop()?
        }
        #[cfg(not(debug_assertions))]
        desktop::platform_desktop()?
    };
    desktop.configure_exclusions(&app.privacy.excluded_apps)?;

    let ledger = Arc::new(JsonlLedger::new(root.join("telemetry"))?);
    let models_toml_text = std::fs::read_to_string("config/models.toml")
        .unwrap_or_else(|_| include_str!("../config/models.toml").to_string());
    let custom_ep = {
        let ep = saved_prefs.custom_endpoint.trim();
        (!ep.is_empty()).then_some(ep)
    };
    let has_local_stt_route = |cfg: &AppConfig| {
        let speech_id = cfg.routing.speech.provider();
        speech_id != "disabled"
            && cfg.providers.get(speech_id).is_some_and(|p| {
                matches!(
                    p.kind.as_str(),
                    "openai-stt" | "openai-transcribe" | "openai-transcription"
                ) && p.endpoint.as_deref().is_some_and(|ep| {
                    matches!(
                        aries::ui::stt_models::resolve_local_stt_endpoint(Some(ep)),
                        Ok(Some(_))
                    )
                })
            })
    };
    let (models, mut control_runtime, _decision) = match saved_prefs.active_selection() {
        None => {
            app.routing.brain = "disabled".into();
            if !has_local_stt_route(&app) {
                app.routing.speech = "disabled".into();
            }
            app.routing.decide = "local".into();
            app.routing.motor = "direct".into();
            app.routing.verify = "os".into();
            bind_runtime(&app, &store, ledger)?
        }
        Some((pid, mid)) => {
            let mut ui_app = aries::ui::app::app_config_for_ui_selection_with_voice(
                &models_toml_text,
                Some(pid),
                Some(mid),
                custom_ep,
                saved_prefs.voice_stays_local,
                &saved_prefs.local_stt_model,
                None,
            )
            .unwrap_or_else(|err| {
                tracing::warn!(target: "aries::cli", error = %err, provider = pid, "ui_selection_config_invalid");
                let mut disabled = app.clone();
                disabled.routing.brain = "disabled".into();
                if !has_local_stt_route(&disabled) {
                    disabled.routing.speech = "disabled".into();
                }
                disabled
            });
            ui_app.control = app.control.clone();
            ui_app.privacy = app.privacy.clone();
            match bind_runtime(&ui_app, &store, ledger.clone()) {
                Ok(bound) => {
                    app = ui_app;
                    bound
                }
                Err(err) => {
                    tracing::warn!(target: "aries::cli", error = %err, provider = pid, "ui_bind_selected_model_disabled");
                    app.routing.brain = "disabled".into();
                    if !has_local_stt_route(&app) {
                        app.routing.speech = "disabled".into();
                    }
                    app.routing.decide = "local".into();
                    app.routing.motor = "direct".into();
                    app.routing.verify = "os".into();
                    bind_runtime(&app, &store, ledger)?
                }
            }
        }
    };
    control_runtime.handle_panel_locally = false;

    // Platform audio opens devices lazily on capture/playback, so keeping it
    // attached lets the user switch from no-model/HTTP to a live voice model mid-session.
    let audio = match audio::platform_audio_with_tap(Some(audio::AudioTap::new())) {
        Ok(audio) => Some(audio),
        Err(err) => {
            tracing::warn!(target: "aries::cli", error = %err, "ui_audio_unavailable");
            None
        }
    };

    let (overlay, overlay_bridge) = aries::host::UiOverlayBridge::new();
    let mut control_config = control::ControlConfig::from(&app);
    // Load permission mode ONLY from sealed local Credential Manager consent, never from config.toml.
    control_config.permission_mode = permission_mode;
    control_config.mouse_pauses = saved_prefs.mouse_pauses;
    control_config.keyboard_pauses = saved_prefs.keyboard_pauses;
    control_config.ui_memory_enabled = true;

    let control = ControlHandle::start_with_runtime(
        control_config,
        desktop,
        overlay,
        audio.clone(),
        models,
        control_runtime,
    )
    .await?;
    let host: Arc<dyn aries::host::Host> = Arc::new(
        aries::host::LocalHost::new(control)
            .with_monitor(app.control.monitor_id.clone())
            .with_audio(audio),
    );
    Ok((host, overlay_bridge))
}

fn start(cli: Cli, mut bootstrap: Bootstrap) -> Result<(), Error> {
    if matches!(cli.command, Some(Command::Ui)) {
        #[cfg(windows)]
        let Some(instance_guard) = aries::ui::app::acquire_default_ui_instance_guard() else {
            return Ok(());
        };
        let runtime = tokio::runtime::Runtime::new()
            .inspect_err(|e| bootstrap.fail(StartupStage::Runtime, e))?;
        let (host, overlay_bridge) = match runtime.block_on(launch_ui_runtime(&cli)) {
            Ok(pair) => pair,
            Err(e) => {
                bootstrap.fail(StartupStage::Runtime, e.as_ref());
                runtime.shutdown_background();
                aries::subprocess::shutdown();
                return Err(e);
            }
        };
        #[cfg(windows)]
        unsafe {
            // Detach the auto-allocated console only after the control runtime starts
            // cleanly, so startup diagnostics remain visible when launched from a terminal.
            windows_sys::Win32::System::Console::FreeConsole();
        }
        let result = aries::ui::app::launch_desktop_ui(
            host,
            overlay_bridge,
            runtime.handle().clone(),
            #[cfg(windows)]
            instance_guard,
        );
        if let Err(e) = &result {
            bootstrap.fail(StartupStage::Runtime, e.as_ref());
        }
        runtime.shutdown_background();
        aries::subprocess::shutdown();
        return result;
    }
    let runtime =
        tokio::runtime::Runtime::new().inspect_err(|e| bootstrap.fail(StartupStage::Runtime, e))?;
    let owns_shutdown = matches!(
        cli.command,
        Some(
            Command::Daemon(DaemonCommand::Run)
                | Command::Run { .. }
                | Command::Mcp { .. }
                | Command::Bench { .. }
        )
    );
    let result = runtime.block_on(async {
        tokio::select! {
            result = execute(cli, &mut bootstrap) => result,
            signal = tokio::signal::ctrl_c(), if !owns_shutdown => {
                signal?;
                Err(interrupted())
            }
        }
    });
    if let Err(e) = &result {
        bootstrap.fail(StartupStage::Runtime, e.as_ref());
    }
    // Tokio stdin may still have a blocking read in progress after SIGINT.
    runtime.shutdown_background();
    aries::subprocess::shutdown();
    result
}

fn dispatch(mut cli: Cli) -> Result<(), Error> {
    if cli.command.is_none() {
        cli.command = Some(bare_command().map_err(|code| -> Error {
            Box::new(ExitCodeError {
                code,
                announce: false,
            })
        })?);
    }
    // Printing a config must not start AppKit, initialize a desktop, or read credentials.
    if let Some(Command::Mcp {
        print_config: true,
        headless,
    }) = cli.command
    {
        #[cfg(target_os = "linux")]
        if cli.forget_session {
            // Printing changes nothing, so forgetting would silently not happen.
            return Err(
                "--forget-session cannot be combined with `mcp --print-config`, \
                 which only prints. Run `aries run --forget-session` on its own first."
                    .into(),
            );
        }
        let exe = std::env::current_exe()?.canonicalize()?;
        let exe_display = {
            let s = exe.to_string_lossy();
            #[cfg(windows)]
            {
                s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
            }
            #[cfg(not(windows))]
            {
                s.into_owned()
            }
        };
        let mut command = vec![
            PathBuf::from(exe_display),
            PathBuf::from("mcp"),
        ];
        if headless {
            command.push(PathBuf::from("--headless"));
        }
        // The MCP client starts the server later, with its own environment. A
        // session chosen here must travel with the command, or a mixed desktop
        // would quietly fall back to XWayland. An explicit flag wins over the
        // environment, matching session detection precedence.
        #[cfg(target_os = "linux")]
        if let Some(session) = cli
            .session
            .or_else(|| std::env::var("ARIES_SESSION").ok()?.parse().ok())
        {
            command.extend([PathBuf::from("--session"), PathBuf::from(session.id())]);
        }
        if let Some(file) = &cli.config {
            command.extend([PathBuf::from("--config"), std::path::absolute(file)?]);
        }
        command.extend(hud_override_args(&cli).into_iter().map(PathBuf::from));
        let config = serde_json::json!({"mcp":{"servers":{"aries":{
            "type":"local", "command":serde_json::to_value(command)?
        }}}});
        let mut stdout = io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &config)?;
        writeln!(stdout)?;
        return Ok(());
    }
    let daemon = matches!(cli.command, Some(Command::Daemon(DaemonCommand::Run)));
    let mut bootstrap = if daemon && std::env::var_os(BOOTSTRAP).is_some() {
        Bootstrap::detach()?
    } else {
        Bootstrap::default()
    };
    let settings = match management_app_config(&cli) {
        Ok((_, app)) => app.logging,
        Err(error) if daemon => {
            bootstrap.fail(StartupStage::Config, error.as_ref());
            return Err(error);
        }
        // IPC, config repair and onboarding must work even with an unreadable config.
        Err(_) => LoggingSettings::default(),
    };
    let guard = match install_logging(&cli, settings) {
        Ok(guard) => guard,
        Err(e) => {
            bootstrap.fail(StartupStage::Logging, &e);
            return Err(e.into());
        }
    };
    if let Some(warning) = guard.warning() {
        eprintln!("{warning}");
    }
    tracing::debug!(target: "aries::cli", "logging_started");
    #[cfg(target_os = "macos")]
    let result = if needs_appkit(&cli) {
        aries::overlay::run_with_appkit(move || start(cli, bootstrap))?
    } else {
        start(cli, bootstrap)
    };
    #[cfg(not(target_os = "macos"))]
    let result = start(cli, bootstrap);
    guard.shutdown();
    result
}

fn install_logging(
    cli: &Cli,
    mut settings: LoggingSettings,
) -> Result<logging::Guard, logging::InitError> {
    let role = match cli.command {
        Some(Command::Daemon(DaemonCommand::Run)) => ProcessRole::Daemon,
        Some(Command::Mcp { .. }) => ProcessRole::Mcp,
        Some(Command::Ui) => ProcessRole::Ui,
        _ => ProcessRole::Foreground,
    };
    let overrides = log_overrides(cli)?;
    match cli.command {
        // The launcher passes the file to the child. The reader never opens a writer.
        Some(Command::Daemon(DaemonCommand::Start | DaemonCommand::Logs)) => {
            settings.max_file_bytes = 0;
        }
        Some(
            Command::Ui
            | Command::Daemon(DaemonCommand::Stop | DaemonCommand::Status)
            | Command::Session(_)
            | Command::Mcp { .. },
        ) if overrides.file.is_none() => settings.file = None,
        _ => {}
    }
    let stopping = matches!(cli.command, Some(Command::Daemon(DaemonCommand::Stop)));
    match logging::install(&settings, &overrides, role) {
        Err(logging::InitError::Io(e))
            if stopping
                || (role != ProcessRole::Daemon && e.kind() == io::ErrorKind::AddrInUse) =>
        {
            if stopping {
                eprintln!("Could not open the log file. Using stderr for daemon stop.");
            }
            settings.max_file_bytes = 0;
            logging::install(&settings, &overrides, role)
        }
        result => result,
    }
}

fn main() -> ExitCode {
    #[cfg(windows)]
    if let Some(code) = desktop::semantic::uia::try_run_helper() {
        return code;
    }
    let cli = Cli::parse();
    let json = cli.json;
    // clap propagates a global --json before the subcommand after checking conflicts.
    if json && matches!(cli.command, Some(Command::Run { dev: true, .. })) {
        Cli::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "--dev cannot be used with --json",
            )
            .exit();
    }
    match dispatch(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let status = e.downcast_ref::<ExitCodeError>();
            let code = if let Some(status) = status {
                status.code
            } else if e.downcast_ref::<logging::InitError>().is_some_and(|e| {
                !matches!(
                    e,
                    logging::InitError::Io(_) | logging::InitError::AlreadyInstalled
                )
            }) {
                ExitStatusCode::Usage
            } else {
                match e.downcast_ref::<ModelError>() {
                    Some(ModelError::Config(_) | ModelError::MissingEnv { .. }) => {
                        ExitStatusCode::Config
                    }
                    Some(ModelError::Unavailable(_)) => ExitStatusCode::Unavailable,
                    _ if matches!(
                        e.downcast_ref::<control::ClaimError>(),
                        Some(control::ClaimError::Busy(_))
                    ) || matches!(
                        e.downcast_ref::<HostError>(),
                        Some(HostError::Blocked(_) | HostError::Busy(_))
                    ) =>
                    {
                        ExitStatusCode::Blocked
                    }
                    _ if e.is::<HostError>() => ExitStatusCode::Unavailable,
                    _ => ExitStatusCode::Runtime,
                }
            };
            if status.is_none_or(|s| s.announce) {
                if json {
                    println!(
                        "{}",
                        serde_json::json!({"ok":false,"error":code.name(),"detail":e.to_string()})
                    );
                }
                eprintln!("Aries: {e}");
            }
            code.into()
        }
    }
}

#[test]
fn appkit_only_starts_for_commands_that_use_the_hud() {
    let check = |args: &[&str]| needs_appkit(&Cli::try_parse_from(args).unwrap());
    assert!(check(&["aries", "mcp"]));
    assert!(!check(&["aries", "mcp", "--headless"]));
    assert!(!check(&["aries", "mcp", "--print-config"]));
    assert!(!check(&["aries", "run", "--headless"]));
    assert!(check(&["aries", "doctor"]));
    assert!(check(&["aries", "self-check"]));
    assert!(check(&["aries", "daemon", "run"]));
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use aries::session::{Control, How, Outcome, Session};

    use super::*;

    #[test]
    fn mcp_never_asks_even_on_a_terminal_but_interactive_commands_do() {
        let mcp = Command::Mcp {
            print_config: false,
            headless: false,
        };
        let run = Command::Run {
            prompt: None,
            text_only: false,
            dev: false,
            headless: false,
        };
        let bench = Command::Bench {
            output: PathBuf::new(),
            gui: false,
        };
        for (stdin, stderr) in [(true, true), (true, false), (false, true), (false, false)] {
            assert!(!may_ask(&mcp, stdin, stderr), "{stdin} {stderr}");
        }
        for command in [&run, &bench] {
            assert!(may_ask(command, true, true));
            assert!(!may_ask(command, false, true), "piped stdin cannot answer");
            assert!(
                !may_ask(command, true, false),
                "nowhere to show the question"
            );
        }
    }

    fn ready(session: Session, backend: Session, how: How) -> Outcome {
        Outcome::Ready {
            session,
            how,
            control: Control {
                backend,
                note: None,
            },
        }
    }

    fn unsupported(how: How) -> Outcome {
        Outcome::Unsupported {
            session: Session::Wayland,
            how,
            reason: "no wayland in this build".into(),
        }
    }

    fn unreachable() -> Outcome {
        Outcome::Unreachable {
            reason: "WAYLAND_DISPLAY=wayland-9 set, but nothing answers there".into(),
        }
    }

    fn disagree() -> Outcome {
        Outcome::NeedsChoice {
            reason: "they disagree".into(),
            fallback: Some(Session::X11),
        }
    }

    fn typo() -> Outcome {
        Outcome::NeedsChoice {
            reason: "ARIES_SESSION: 'mir' is not 'wayland' or 'x11'".into(),
            fallback: None,
        }
    }

    fn no_display(plan: &Plan) -> bool {
        matches!(plan, Plan::NoDisplay(_))
    }

    #[test]
    fn commands_that_work_without_a_desktop_keep_working_when_none_is_usable() {
        let detected = || How::Detected("WAYLAND_DISPLAY=wayland-1".into());
        // No display, a dead one, or a build that cannot drive the one found.
        for outcome in [
            Outcome::Headless,
            unreachable(),
            unsupported(detected()),
            unsupported(How::Remembered),
        ] {
            for may_ask in [false, true] {
                assert!(
                    no_display(&plan(&outcome, true, false, may_ask)),
                    "{outcome:?}"
                );
            }
            // Commands that need a desktop say why they cannot start.
            assert!(
                matches!(plan(&outcome, false, false, true), Plan::Fail(_)),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn naming_a_session_that_cannot_be_driven_is_an_error_even_for_mcp() {
        let named = unsupported(How::Requested("--session"));
        assert!(matches!(plan(&named, true, true, false), Plan::Fail(_)));
        // The same decision, reached by detection, is not.
        assert!(no_display(&plan(&named, true, false, false)));
    }

    #[test]
    fn a_mistyped_session_is_an_error_without_a_question_even_on_a_terminal() {
        for may_ask in [false, true] {
            for optional in [false, true] {
                let Plan::Fail(message) = plan(&typo(), optional, false, may_ask) else {
                    panic!("a typo must not be asked about");
                };
                assert!(message.contains("'mir'") && message.contains("--session"));
            }
        }
    }

    #[test]
    fn disagreeing_signals_are_asked_about_only_when_someone_can_answer() {
        assert!(matches!(
            plan(&disagree(), false, false, true),
            Plan::Ask(_)
        ));
        for optional in [false, true] {
            assert!(matches!(
                plan(&disagree(), optional, false, false),
                Plan::Assume(Session::X11, _)
            ));
        }
    }

    #[test]
    fn a_decision_that_can_be_driven_is_connected_to() {
        let wayland = ready(Session::Wayland, Session::Wayland, How::Remembered);
        for optional in [false, true] {
            assert_eq!(plan(&wayland, optional, true, false), Plan::Connect);
        }
    }

    #[test]
    fn only_native_wayland_is_forgiven_when_it_fails_to_start() {
        let detected = || How::Detected("x".into());
        assert!(needs_wayland(&ready(
            Session::Wayland,
            Session::Wayland,
            detected()
        )));
        assert!(needs_wayland(&unsupported(detected())));
        // XWayland driven as X11, plain X11 and everything else keep failing
        // loudly, as they always did.
        assert!(!needs_wayland(&ready(
            Session::Wayland,
            Session::X11,
            detected()
        )));
        assert!(!needs_wayland(&ready(
            Session::X11,
            Session::X11,
            detected()
        )));
        assert!(!needs_wayland(&Outcome::Headless));
        assert!(!needs_wayland(&unreachable()));
    }

    #[test]
    fn host_keeps_a_bare_vllm_route_without_cloud_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let store = EnvFileStore::new(dir.path().join("env"));
        let mut app = AppConfig::from_toml_str(
            "version=1\n[routing]\nbrain='peer'\n[providers.peer]\nkind='vllm'",
        )
        .unwrap();
        configure_host_roles(&mut app, &store, false).unwrap();
        assert_eq!(app.routing.brain.provider(), "peer");
        aries::models::routing::build_models_for_app(&app, &store).unwrap();
    }

    #[test]
    fn runtime_prices_the_catalog_default_and_shares_the_session_limit() {
        use aries::config::SecretValue;
        use aries::models::brain::Usage;
        let dir = tempfile::tempdir().unwrap();
        let store = EnvFileStore::new(dir.path().join("env"));
        store.store("fixture", &SecretValue::new("test")).unwrap();
        let app = AppConfig::from_toml_str(
            r#"
            version=1
            [routing]
            brain = "work"
            [providers.work]
            kind = "gemini"
            credential_name = "fixture"
            [control]
            max_session_micro_usd=10
        "#,
        )
        .unwrap();
        let ledger = Arc::new(JsonlLedger::new(dir.path().join("ledger")).unwrap());
        let (_, runtime, _) = bind_runtime(&app, &store, ledger).unwrap();
        let price = runtime.pricing.unwrap()(Usage {
            input_tokens: 1000,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(price, 750);
        let meter = runtime.session_meter.unwrap();
        assert!(!meter.exceeded());
        meter.record_micro_usd(price);
        assert!(meter.exceeded());
        let (_, provider, model) = runtime.telemetry.unwrap();
        assert_eq!(
            (provider.as_str(), model.as_str()),
            ("gemini", "gemini-live-1")
        );
    }
}
