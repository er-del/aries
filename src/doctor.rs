//! Public checks send no credentials. Only --auth opens authenticated realtime sessions.
use std::{
    collections::BTreeSet,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use aries::{
    config::{AppConfig, CredentialsStore, EnvFileStore},
    desktop::CaptureRequest,
    i18n::{I18nCatalog, Locale, MsgKey, MsgKey::*},
    models::ModelError,
    overlay,
};
use futures::{FutureExt, StreamExt};
use serde::Serialize;
use tokio::{process::Command, time::timeout};
use url::Url;

/// Only the original English text is part of the diagnostics wire format.
#[derive(Serialize)]
#[serde(transparent)]
struct CheckText {
    english: String,
    #[serde(skip)]
    key: Option<MsgKey>,
    #[serde(skip)]
    arg: Option<CheckArg>,
}

enum CheckArg {
    Slot(&'static str, String),
    Context(String),
}

impl CheckText {
    fn translated(english: impl Into<String>, key: MsgKey) -> Self {
        Self {
            english: english.into(),
            key: Some(key),
            arg: None,
        }
    }

    fn availability(english: impl Into<String>, ok: bool) -> Self {
        Self::translated(
            english,
            if ok {
                DoctorDetailAvailable
            } else {
                DoctorDetailUnavailable
            },
        )
    }

    fn with_arg(mut self, slot: &'static str, value: impl ToString) -> Self {
        self.arg = Some(CheckArg::Slot(slot, value.to_string()));
        self
    }

    fn with_context(mut self, value: impl Into<String>) -> Self {
        self.arg = Some(CheckArg::Context(value.into()));
        self
    }

    fn render(&self, catalog: I18nCatalog) -> String {
        let Some(key) = self.key else {
            return self.english.clone();
        };
        let text = catalog.text(key);
        match &self.arg {
            Some(CheckArg::Slot(slot, value)) => text.replace(slot, value),
            Some(CheckArg::Context(value)) => format!("{text} ({value})"),
            None if catalog.locale == Locale::En && key != DoctorCheckRealtimeAuth => {
                self.english.clone()
            }
            None => text.to_owned(),
        }
    }
}

impl From<MsgKey> for CheckText {
    fn from(key: MsgKey) -> Self {
        Self::translated(I18nCatalog::new(Locale::En).text(key), key)
    }
}

impl From<String> for CheckText {
    fn from(english: String) -> Self {
        Self {
            english,
            key: None,
            arg: None,
        }
    }
}

impl From<&str> for CheckText {
    fn from(english: &str) -> Self {
        Self::from(english.to_owned())
    }
}

#[derive(Serialize)]
struct Check {
    name: CheckText,
    ok: bool,
    detail: CheckText,
    fix: Option<String>,
}

#[derive(Default)]
pub(crate) struct Report(Vec<Check>);

impl Report {
    fn check(
        &mut self,
        name: impl Into<CheckText>,
        ok: bool,
        detail: impl Into<CheckText>,
        fix: impl Into<String>,
    ) {
        self.0.push(Check {
            name: name.into(),
            ok,
            detail: detail.into(),
            fix: (!ok).then(|| fix.into()),
        });
    }

    fn print(&self, json: bool, locale: Locale) -> io::Result<()> {
        let mut out = io::stdout().lock();
        if json {
            let mut next = Vec::new();
            for fix in self.0.iter().filter_map(|c| c.fix.as_deref()) {
                if !next.contains(&fix) {
                    next.push(fix);
                }
            }
            let status = if next.is_empty() { "ok" } else { "issues" };
            if next.is_empty() {
                next.push("aries run --text-only");
            }
            serde_json::to_writer(
                &mut out,
                &serde_json::json!({
                    "status":status, "checks":self.0, "next_steps":next
                }),
            )?;
            return writeln!(out);
        }
        let catalog = I18nCatalog::new(locale);
        writeln!(out, "{}", catalog.text(DoctorTitle))?;
        for check in &self.0 {
            let status = catalog.text(if check.ok {
                DoctorStatusOk
            } else {
                DoctorStatusMissing
            });
            writeln!(
                out,
                "[{status}] {} {}",
                check.name.render(catalog),
                check.detail.render(catalog)
            )?;
            if let Some(fix) = &check.fix {
                writeln!(
                    out,
                    "  {}",
                    catalog.text(DoctorFixPrefix).replace("{fix}", fix)
                )?;
            }
        }
        Ok(())
    }
}

async fn executable(command: &mut Command) -> bool {
    let probe = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    matches!(timeout(Duration::from_secs(3), probe).await, Ok(Ok(status)) if status.success())
}

fn worker_python(directory: &str, windows: bool) -> PathBuf {
    // Installed binaries must never probe paths on the build machine.
    if windows {
        // cmd treats a forward slash in the executable name as a switch.
        let base = directory.trim_end_matches(['/', '\\']).replace('/', "\\");
        if base.is_empty() {
            PathBuf::from(r"Scripts\python.exe")
        } else {
            PathBuf::from(format!(r"{base}\Scripts\python.exe"))
        }
    } else {
        Path::new(directory).join("bin/python")
    }
}

async fn worker(report: &mut Report, name: &str, minor: u8, modules: &str) {
    let directory = format!("engine/{name}/.venv");
    let python = worker_python(&directory, cfg!(windows));
    // Do not import CUDA or load weights in the diagnostic process.
    let check = format!(
        "import sys, importlib.util as u; sys.exit(0 if sys.version_info[:2] == (3,{minor}) and all(u.find_spec(m) for m in '{modules}'.split()) else 1)"
    );
    let ok = executable(Command::new(&python).args(["-I", "-c", &check])).await;
    let install = format!(
        "{} -m pip install -r engine/{name}/requirements.txt",
        python.display()
    );
    let fix = if python.exists() {
        install
    } else if cfg!(windows) {
        // Let cmd handle && even when pasted into Windows PowerShell 5.1.
        format!(r#"cmd.exe /d /c "py -3.{minor} -m venv {directory} && {install}""#)
    } else {
        format!("python3.{minor} -m venv {directory} && {install}")
    };
    report.check(
        directory,
        ok,
        CheckText::availability(format!("(optional Python 3.{minor} worker)"), ok)
            .with_context(format!("Python 3.{minor}")),
        fix,
    );
}

const DISPLAY_FIX: &str = "aries run --headless --text-only";

async fn display(
    report: &mut Report,
    hud: overlay::HudOptions,
    request: CaptureRequest,
    exclusions: &[String],
) -> Result<(), super::Error> {
    let desktop = aries::desktop::platform_desktop()?;
    desktop.configure_exclusions(exclusions)?;
    let caps = desktop.capabilities();
    let monitoring = caps.physical_input_monitoring
        && !matches!(
            desktop.events().next().now_or_never(),
            Some(None | Some(Err(_)))
        );
    report.check(
        CheckText::from(DoctorCheckInputMonitor),
        monitoring,
        if monitoring {
            DoctorDetailActive
        } else {
            DoctorDetailUnavailable
        },
        DISPLAY_FIX,
    );
    report.check(
        DoctorCheckInputInjection,
        caps.input_injection,
        if caps.input_injection {
            CheckText::from(DoctorDetailAvailable)
        } else {
            CheckText::from(DoctorDetailUnavailable)
        },
        DISPLAY_FIX,
    );
    let obs = desktop.observe(request.clone()).await?;
    for m in &obs.monitors {
        let b = m.bounds;
        report.check(
            CheckText::translated(format!("Monitor {}", m.id), DoctorCheckMonitor)
                .with_arg("{id}", &m.id),
            true,
            format!(
                "{}x{} at ({}, {}) · {:.1} DPI ({:.2}x){}",
                b.width,
                b.height,
                b.x,
                b.y,
                m.scale_factor * 96.,
                m.scale_factor,
                if m.primary { " primary" } else { "" }
            ),
            "",
        );
    }
    let clean = desktop.observe(request).await?;
    let mode = if caps.capture_exclusion {
        "OS capture exclusion available".to_owned()
    } else {
        "Desktop capture verified".to_owned()
    };
    let exclusion_ok = clean.bounds == obs.bounds && !clean.frame.is_empty();
    let _ = hud;
    report.check(DoctorCheckCaptureExclusion, exclusion_ok, mode, DISPLAY_FIX);
    Ok(())
}

fn key_fix(key: &str) -> String {
    if cfg!(windows) {
        format!(
            "Open 'aries ui' -> Models to save {key} in Windows Credential Manager, or pipe it via: aries credential set <name> --stdin"
        )
    } else {
        format!("read -rs -p '{key} ' {key} && export {key}")
    }
}

use aries::diagnostics::PROBE_TIMEOUT;
pub use aries::diagnostics::{ProbeFailure, probe};

fn probe_detail(error: &ProbeFailure) -> CheckText {
    let key = match error {
        ProbeFailure::Endpoint => ModelsInvalidEndpoint,
        ProbeFailure::Dns => ProbeDns,
        ProbeFailure::Tcp => ProbeTcp,
        ProbeFailure::Tls => ProbeTls,
        ProbeFailure::Http => ProbeHttp,
        ProbeFailure::WebSocket => ProbeWebSocket,
        ProbeFailure::Status(status) | ProbeFailure::WebSocketStatus(status) => {
            return CheckText::translated(error.to_string(), ProbeStatus)
                .with_arg("{status}", status);
        }
    };
    CheckText::translated(error.to_string(), key)
}

fn local(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn selected_providers(
    config: &AppConfig,
    all_routes: bool,
) -> Result<Vec<(&str, aries::config::ProviderConfig)>, ModelError> {
    let mut selected = Vec::new();
    for (role, route) in config.routing.iter() {
        if let Some(provider) = config.active_provider(role, route)? {
            let resolved = (route.provider(), provider);
            if !selected.contains(&resolved) {
                selected.push(resolved);
            }
        }
    }
    if all_routes {
        for (name, provider) in &config.providers {
            if !selected.iter().any(|(active, _)| active == name) {
                selected.push((name, provider.clone()));
            }
        }
    }
    Ok(selected)
}

pub(crate) async fn models(
    report: &mut Report,
    config: &AppConfig,
    store: &dyn CredentialsStore,
    all_routes: bool,
) -> Result<(), ModelError> {
    let selected = selected_providers(config, all_routes)?;
    let audio = all_routes || config.routing.speech.provider() != "disabled";
    let mut endpoints = BTreeSet::new();
    let mut dexter = false;
    let mut vlx = false;
    for (_, provider) in &selected {
        let profile = provider.profile();
        let key = profile.credential_env();
        let fix = key
            .map(key_fix)
            .unwrap_or_else(|| "Check provider credentials".into());
        let label = provider
            .credential_name
            .as_deref()
            .or(key)
            .map(CheckText::from)
            .unwrap_or_else(|| DoctorCheckCredentials.into());
        match store.resolve(provider) {
            Ok((Some(_), _)) => report.check(label, true, DoctorDetailPresent, ""),
            Ok((None, _)) => {}
            Err(ModelError::MissingEnv { .. }) => {
                report.check(label, false, DoctorDetailMissing, fix)
            }
            Err(_) => report.check(
                label,
                false,
                CheckText::translated("credentials file unavailable", DoctorDetailUnavailable),
                "Check credentials file ownership and permissions",
            ),
        }
        if matches!(
            profile.adapter.as_str(),
            "disabled" | "os" | "direct" | "passthrough"
        ) {
            continue;
        }
        let Ok(url) = profile.probe_url() else {
            report.check(
                DoctorCheckEndpoint,
                false,
                DoctorDetailMissing,
                "Configure the provider endpoint",
            );
            continue;
        };
        if local(&url) {
            dexter |= profile.adapter == "vla-msgpack";
            vlx |= matches!(provider.kind.as_str(), "vlx" | "os_then_vlx");
        }
        // Public probes intentionally exclude model query parameters.
        let mut url = url;
        url.set_query(None);
        endpoints.insert(url);
    }
    let _ = audio;
    if dexter {
        worker(
            report,
            "dexter",
            13,
            "torch transformers lerobot dexter_server vla_protocol msgpack websockets PIL",
        )
        .await;
    }
    if vlx {
        worker(
            report,
            "vlx",
            12,
            "torch transformers fla fastapi uvicorn PIL",
        )
        .await;
    }
    if dexter || vlx {
        let ok = executable(Command::new("nvidia-smi").arg("-L")).await;
        report.check(
            "nvidia-smi",
            ok,
            CheckText::availability("CUDA workers", ok).with_context("CUDA"),
            "Check local worker GPU drivers",
        );
    }
    let probes = endpoints.into_iter().map(|url| async move {
        let result = probe(&url).await;
        (url, result)
    });
    for (url, result) in futures::future::join_all(probes).await {
        let origin = url.origin().ascii_serialization();
        match result {
            Ok(()) => report.check(origin, true, DoctorDetailConnected, ""),
            Err(error) => {
                report.check(origin, false, probe_detail(&error), probe_fix(&url, &error))
            }
        }
    }
    Ok(())
}

fn probe_fix(url: &Url, error: &ProbeFailure) -> &'static str {
    match error {
        ProbeFailure::Status(401 | 403) | ProbeFailure::WebSocketStatus(401 | 403) => {
            "Authentication failed. Update the API key in 'aries ui' -> Models (Windows Credential Manager)."
        }
        _ if local(url) => {
            "Local provider is unreachable. Start your local server (for example Ollama or LM Studio) and verify the endpoint URL."
        }
        ProbeFailure::Dns => {
            "Could not resolve provider host. Check your internet connection, DNS settings, and the configured endpoint URL."
        }
        ProbeFailure::Tcp => {
            "Could not connect to provider endpoint. Check your firewall/proxy and confirm the server is reachable."
        }
        ProbeFailure::Tls => {
            "TLS certificate check failed. Check your system clock, VPN/proxy certificates, and the configured endpoint URL."
        }
        _ => {
            "Provider is unreachable. Check your network connection, firewall, and the configured endpoint URL."
        }
    }
}

fn desktop_error_fix(message: &str) -> &'static str {
    aries::control::permission::explain_elevated_or_uac_error(message).unwrap_or(DISPLAY_FIX)
}

fn elevation_note(report: &mut Report) {
    report.check(
        "Elevated windows & UAC",
        true,
        "Aries runs without administrator rights; elevated/admin windows and UAC prompts are blocked by Windows UIPI and reported plainly without retrying.",
        "",
    );
}

pub async fn run_with_options(
    config: &AppConfig,
    store: &dyn CredentialsStore,
    all_routes: bool,
    json: bool,
    hud: overlay::HudOptions,
) -> Result<(), super::Error> {
    config.validate()?;
    let locale = hud.locale;
    let mut report = Report::default();
    let request = CaptureRequest {
        monitor_id: config.control.monitor_id.clone(),
        ..Default::default()
    };
    if let Err(e) = display(&mut report, hud, request, &config.privacy.excluded_apps).await {
        let message = e.to_string();
        let fix = desktop_error_fix(&message);
        report.check(DoctorCheckDesktop, false, message, fix);
    }
    elevation_note(&mut report);
    models(&mut report, config, store, all_routes).await?;
    report.print(json, locale)?;
    Ok(())
}

pub async fn run(
    config: &AppConfig,
    all_routes: bool,
    auth: bool,
    json: bool,
    hud: overlay::HudOptions,
) -> Result<(), super::Error> {
    let path = aries::config::default_config_dir()
        .ok_or("Home directory unavailable")?
        .join("env");
    let all_routes = all_routes || std::env::var("ARIES_DOCTOR_ALL_ROUTES").as_deref() == Ok("1");
    let store = aries::config::LayeredCredentialsStore::new(
        aries::config::CredManStore::default(),
        EnvFileStore::new(path),
    );
    if auth {
        let selected = selected_providers(config, all_routes)?;
        let mut report = Report::default();
        for (name, provider) in selected {
            if !matches!(
                provider.profile().adapter.as_str(),
                "gemini-live" | "qwen-omni-realtime" | "openai-realtime"
            ) {
                continue;
            }
            let ok = timeout(
                PROBE_TIMEOUT,
                aries::models::routing::authenticate_realtime(&provider, &store),
            )
            .await
            .unwrap_or(false);
            report.check(
                CheckText::translated("realtime_auth", DoctorCheckRealtimeAuth),
                ok,
                if ok {
                    CheckText::translated(format!("{name} authenticated"), CheckPassed)
                        .with_context(name)
                } else {
                    CheckText::translated(format!("{name} handshake failed"), CheckAuthFailed)
                        .with_arg("{name}", name)
                },
                "Check the realtime model, endpoint and API key",
            );
        }
        if report.0.is_empty() {
            report.check(
                CheckText::translated("realtime_auth", DoctorCheckRealtimeAuth),
                false,
                CheckText::translated("No realtime route selected", DoctorDetailMissing),
                "Select a realtime provider",
            );
        }
        report.print(json, hud.locale)?;
        return Ok(());
    }
    run_with_options(config, &store, all_routes, json, hud).await
}

#[cfg(test)]
mod tests {
    use super::{Path, Url, local, worker_python};

    #[test]
    fn worker_python_uses_windows_scripts_and_unix_bin() {
        let directory = "engine/dexter/.venv";
        assert_eq!(
            worker_python(directory, true),
            Path::new(r"engine\dexter\.venv\Scripts\python.exe")
        );
        assert_eq!(
            worker_python(directory, false),
            Path::new("engine/dexter/.venv/bin/python")
        );
    }

    #[tokio::test]
    async fn missing_worker_only_installs_after_venv_creation() {
        let mut report = super::Report::default();
        super::worker(&mut report, "missing-worker", 13, "torch").await;
        let fix = report.0[0].fix.as_deref().unwrap();
        let expected = if cfg!(windows) {
            "cmd.exe /d /c \"py -3.13 -m venv engine/missing-worker/.venv && \
             engine\\missing-worker\\.venv\\Scripts\\python.exe -m pip install -r engine/missing-worker/requirements.txt\""
        } else {
            "python3.13 -m venv engine/missing-worker/.venv && \
             engine/missing-worker/.venv/bin/python -m pip install -r engine/missing-worker/requirements.txt"
        };
        assert_eq!(fix, expected);
    }

    #[test]
    fn only_loopback_endpoints_can_require_local_workers() {
        for (endpoint, expected) in [
            ("ws://localhost:8765/ws", true),
            ("http://127.0.0.1:8000", true),
            ("http://[::1]:8000", true),
            ("wss://dexter.example.org/ws", false),
            ("http://192.168.1.2:8000", false),
        ] {
            assert_eq!(
                local(&Url::parse(endpoint).unwrap()),
                expected,
                "{endpoint}"
            );
        }
    }

    #[test]
    fn key_fix_guides_user_to_credential_manager() {
        let fix = super::key_fix("GEMINI_API_KEY");
        if cfg!(windows) {
            assert!(fix.contains("Windows Credential Manager"), "{fix}");
            assert!(fix.contains("GEMINI_API_KEY"), "{fix}");
        }
    }

    #[test]
    fn probe_fix_distinguishes_local_remote_and_auth_failures() {
        let local_url = Url::parse("http://127.0.0.1:11434/api/tags").unwrap();
        let remote_url =
            Url::parse("https://generativelanguage.googleapis.com/v1beta/models").unwrap();
        let local_fix = super::probe_fix(&local_url, &super::ProbeFailure::Tcp);
        assert!(
            local_fix.contains("Ollama") && local_fix.contains("LM Studio"),
            "{local_fix}"
        );
        let auth_fix = super::probe_fix(&remote_url, &super::ProbeFailure::Status(401));
        assert!(auth_fix.contains("Credential Manager"), "{auth_fix}");
        let dns_fix = super::probe_fix(&remote_url, &super::ProbeFailure::Dns);
        assert!(
            dns_fix.contains("resolve") && dns_fix.contains("internet"),
            "{dns_fix}"
        );
    }

    #[test]
    fn desktop_error_fix_explains_elevated_or_uac_blocking() {
        let fix = super::desktop_error_fix("SendInput (0/1): Access is denied. (os error 5)");
        assert!(
            fix.contains("administrator") && fix.contains("UAC"),
            "{fix}"
        );
        assert_eq!(
            super::desktop_error_fix("unrelated error"),
            super::DISPLAY_FIX
        );
    }
}
