//! Safe ChatGPT / Codex CLI login detection (adapted from Freefall's `ChatGPTPlanOption.swift`).
//!
//! Only runs `codex login status` with a short timeout and drops the raw text immediately.
//! NEVER opens, parses, or logs any Codex credential file or token.
//!
//! Adapted from Freefall (MIT License, Copyright (c) 2026 Freefall contributors).

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const DEFAULT_CHATGPT_MODEL: &str = "gpt-6-luna";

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
            Self::Missing => "Codex CLI not installed on this PC",
            Self::SignedIn => "Signed in with your ChatGPT plan (no API key needed)",
            Self::ApiKeyOnly => "Codex is using an API key, not a ChatGPT sign-in",
            Self::SignedOut => "Codex CLI found, not signed in yet",
            Self::Unknown => "Could not check Codex sign-in status",
        }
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

/// Locate the `codex` CLI executable on `PATH` (supports `.exe`, `.cmd`, `.bat`, `.ps1` on Windows).
pub fn find_codex_binary() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let candidates = ["codex.exe", "codex.cmd", "codex.bat", "codex.ps1", "codex"];
    #[cfg(not(windows))]
    let candidates = ["codex"];

    for dir in std::env::split_paths(&path_var) {
        for name in candidates {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn build_codex_command(bin: &PathBuf, args: &[&str]) -> Command {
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

/// Check Codex CLI status without reading any credential files.
pub fn check_codex_status() -> CodexStatus {
    let Some(bin) = find_codex_binary() else {
        return CodexStatus::Missing;
    };
    let mut child = match build_codex_command(&bin, &["login", "status"])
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

/// Spawn `codex login` so Codex opens the user's browser for ChatGPT sign-in.
/// Returns immediately with a status message; Aries never sees any token.
pub fn launch_codex_login() -> Result<String, String> {
    let Some(bin) = find_codex_binary() else {
        return Err("Codex CLI is not installed. Install it first, then try again.".into());
    };
    build_codex_command(&bin, &["login"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start codex login: {e}"))?;
    Ok("Browser sign-in started via Codex CLI. Click Check again once finished.".into())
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
}
