//! Safe ChatGPT / Codex CLI login detection & sign-in (adapted from Freefall's `ChatGPTPlanOption.swift`).
//!
//! Only runs `codex --version`, `codex login status`, and `codex login`, dropping raw output
//! immediately. NEVER opens, parses, or logs any Codex credential file (`auth.json`) or token.
//!
//! Adapted from Freefall (MIT License, Copyright (c) 2026 Freefall contributors).

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const DEFAULT_CHATGPT_MODEL: &str = "gpt-6-luna";
pub const CODEX_NOT_INSTALLED_MSG: &str = "Codex is not installed. Install it, then try again.";

/// Branded offline sign-in confirmation page (logo from `assets/aries.ico.svg` inlined).
pub const AUTH_SUCCESS_HTML: &str = include_str!("../../assets/auth_success.html");

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexStatus {
    Unchecked,
    Missing,
    SignedIn,
    ApiKeyOnly,
    SignedOut,
    Unknown,
}

impl CodexStatus {
    pub fn usable(self) -> bool {
        matches!(self, Self::SignedIn)
    }

    pub fn can_sign_in(self) -> bool {
        matches!(self, Self::SignedOut | Self::ApiKeyOnly)
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Unchecked => "Not checked yet",
            Self::Missing => CODEX_NOT_INSTALLED_MSG,
            Self::SignedIn => "Signed in with CodexOAuth (no API key needed)",
            Self::ApiKeyOnly => "Codex is using an API key, not a CodexOAuth sign-in",
            Self::SignedOut => "Codex CLI found, not signed in yet",
            Self::Unknown => "Could not check Codex sign-in status",
        }
    }
}

/// Outcome of the full `codex --version` -> `codex login status` -> `codex login` -> re-check flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodexCliSignInOutcome {
    /// `codex login status` reported already signed in; do NOT open the success page.
    AlreadySignedIn,
    /// `codex login` ran and subsequent `codex login status` succeeded; open the success page.
    SignedInNow,
    /// Codex CLI was not found or `codex --version` failed.
    NotInstalled,
    /// User cancelled while waiting for `codex login`.
    Cancelled,
    /// Login or verification failed (message never contains tokens or raw CLI output).
    Failed(String),
}

impl CodexCliSignInOutcome {
    pub fn should_open_success_page(&self) -> bool {
        matches!(self, Self::SignedInNow)
    }
}

/// Pure classifier for `codex login status` output (never keeps the raw text).
pub fn classify_login_status(exit_ok: bool, output: &str) -> CodexStatus {
    let lower = output.to_ascii_lowercase();
    if lower.contains("logged in using chatgpt") || (exit_ok && lower.contains("chatgpt")) {
        return CodexStatus::SignedIn;
    }
    if lower.contains("api key") || lower.contains("api_key") {
        return CodexStatus::ApiKeyOnly;
    }
    if lower.contains("not logged in") || lower.contains("logged out") || !exit_ok {
        return CodexStatus::SignedOut;
    }
    CodexStatus::Unknown
}

/// Locate the `codex` CLI executable on `PATH` (and `%APPDATA%\npm` on Windows).
/// Supports npm-installed `codex.cmd` as well as `codex.exe`, `codex.bat`, `codex.ps1`, and `codex`.
pub fn find_codex_binary() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();

    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let npm_dir = PathBuf::from(appdata).join("npm");
        if !dirs.contains(&npm_dir) {
            dirs.push(npm_dir);
        }
    }

    #[cfg(windows)]
    let candidates = ["codex.exe", "codex.cmd", "codex.bat", "codex.ps1", "codex"];
    #[cfg(not(windows))]
    let candidates = ["codex"];

    for dir in dirs {
        for name in candidates {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn build_codex_command(bin: &Path, args: &[&str]) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let ext = bin
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut cmd = if ext == "ps1" {
            let mut c = Command::new("powershell.exe");
            c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(bin)
                .args(args);
            c
        } else if ext == "cmd" || ext == "bat" {
            let mut c = Command::new("cmd.exe");
            c.args(["/D", "/C"]).arg(bin).args(args);
            c
        } else {
            let mut c = Command::new(bin);
            c.args(args);
            c
        };
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(bin);
        cmd.args(args);
        cmd
    }
}

fn wait_with_timeout(
    mut child: std::process::Child,
    timeout: Duration,
    is_cancelled: &impl Fn() -> bool,
) -> Option<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        if is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Some(false);
            }
        }
    }
}

/// Verify Codex CLI is runnable via `codex --version` (drops stdout/stderr immediately).
fn check_codex_version(bin: &Path) -> bool {
    let Ok(child) = build_codex_command(bin, &["--version"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    matches!(wait_with_timeout(child, Duration::from_secs(6), &|| false), Some(true))
}

fn check_codex_status_with_bin(bin: &Path) -> CodexStatus {
    let mut child = match build_codex_command(bin, &["login", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return CodexStatus::Unknown,
    };

    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return CodexStatus::Unknown;
            }
        }
    }
    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(_) => return CodexStatus::Unknown,
    };
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    combined.push('\n');
    combined.push_str(&String::from_utf8_lossy(&output.stderr));
    classify_login_status(output.status.success(), &combined)
}

/// Check Codex CLI status without reading any credential files.
pub fn check_codex_status() -> CodexStatus {
    let Some(bin) = find_codex_binary() else {
        return CodexStatus::Missing;
    };
    check_codex_status_with_bin(&bin)
}

/// Full blocking Codex CLI sign-in flow (must be called off the UI thread):
/// 1. Verify Codex is installed (`codex --version`).
/// 2. Run `codex login status`. If already signed in, return `AlreadySignedIn`.
/// 3. Run `codex login` (opens the browser) and wait for completion or cancellation.
/// 4. Re-run `codex login status`. Only if signed in, return `SignedInNow`.
pub fn run_codex_cli_sign_in(
    on_progress: impl Fn(&str),
    is_cancelled: impl Fn() -> bool,
) -> CodexCliSignInOutcome {
    on_progress("Checking Codex installation…");
    let Some(bin) = find_codex_binary() else {
        return CodexCliSignInOutcome::NotInstalled;
    };
    if !check_codex_version(&bin) {
        return CodexCliSignInOutcome::NotInstalled;
    }

    on_progress("Checking Codex sign-in status…");
    let initial = check_codex_status_with_bin(&bin);
    if initial == CodexStatus::SignedIn {
        return CodexCliSignInOutcome::AlreadySignedIn;
    }

    if is_cancelled() {
        return CodexCliSignInOutcome::Cancelled;
    }

    on_progress("Opening browser via Codex CLI… Complete sign-in there, then return here.");
    let child = match build_codex_command(&bin, &["login"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return CodexCliSignInOutcome::Failed(format!("Could not start codex login: {e}"));
        }
    };

    match wait_with_timeout(child, Duration::from_secs(300), &is_cancelled) {
        None => return CodexCliSignInOutcome::Cancelled,
        Some(false) => {
            return CodexCliSignInOutcome::Failed(
                "Codex sign-in did not complete. Please try again.".into(),
            );
        }
        Some(true) => {}
    }

    on_progress("Verifying Codex sign-in status…");
    match check_codex_status_with_bin(&bin) {
        CodexStatus::SignedIn => CodexCliSignInOutcome::SignedInNow,
        status => CodexCliSignInOutcome::Failed(format!(
            "Codex sign-in did not finish ({}). Please try again.",
            status.summary()
        )),
    }
}

/// Write the embedded branded sign-in success HTML page to the temp folder.
pub fn write_auth_success_page() -> Result<PathBuf, String> {
    let path = std::env::temp_dir().join("aries_auth_success.html");
    std::fs::write(&path, AUTH_SUCCESS_HTML)
        .map_err(|e| format!("Could not write sign-in success page: {e}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_codex_login_status_without_keeping_output() {
        assert_eq!(
            classify_login_status(true, "Logged in using ChatGPT"),
            CodexStatus::SignedIn
        );
        assert_eq!(
            classify_login_status(true, "Logged in using an API key"),
            CodexStatus::ApiKeyOnly
        );
        assert_eq!(
            classify_login_status(false, "Not logged in"),
            CodexStatus::SignedOut
        );
        assert_eq!(
            classify_login_status(true, "unexpected text"),
            CodexStatus::Unknown
        );
    }

    #[test]
    fn success_page_only_opens_after_fresh_login() {
        assert!(CodexCliSignInOutcome::SignedInNow.should_open_success_page());
        assert!(!CodexCliSignInOutcome::AlreadySignedIn.should_open_success_page());
        assert!(!CodexCliSignInOutcome::NotInstalled.should_open_success_page());
        assert!(!CodexCliSignInOutcome::Cancelled.should_open_success_page());
        assert!(!CodexCliSignInOutcome::Failed("err".into()).should_open_success_page());
    }

    #[test]
    fn embedded_auth_success_html_has_inlined_svg_logo() {
        assert!(!AUTH_SUCCESS_HTML.contains("{{LOGO}}"));
        assert!(AUTH_SUCCESS_HTML.contains("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        let path = write_auth_success_page().expect("write temp auth success page");
        let content = std::fs::read_to_string(&path).expect("read temp auth success page");
        assert!(content.contains("Aries is now connected through CodexOAuth."));
    }
}
