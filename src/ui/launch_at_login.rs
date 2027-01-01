//! Launch-at-login helper adapted from Benson's `LaunchAtLogin.cs`.
//!
//! Uses the current user's Windows Run key (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`)
//! without needing elevation or extra Cargo dependencies.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

pub const RUN_KEY_PATH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE_NAME: &str = "Aries";

/// Format the quoted command line written into the Windows Run registry value.
pub fn format_run_command(exe_path: &str) -> String {
    format!("\"{exe_path}\"")
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
pub fn is_enabled() -> bool {
    use std::os::windows::process::CommandExt;
    let Ok(out) = std::process::Command::new("reg")
        .args(["query", RUN_KEY_PATH, "/v", RUN_VALUE_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    out.status.success()
}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}

#[cfg(windows)]
pub fn set_enabled(enable: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if !enable {
        let out = std::process::Command::new("reg")
            .args(["delete", RUN_KEY_PATH, "/v", RUN_VALUE_NAME, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Could not update Windows startup setting: {e}"))?;
        // Missing value is already disabled.
        if out.status.success()
            || String::from_utf8_lossy(&out.stderr)
                .to_ascii_lowercase()
                .contains("unable to find")
        {
            return Ok(());
        }
        return Err("Windows refused to remove the startup entry.".into());
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not determine Aries executable path: {e}"))?;
    let cmd = format_run_command(&exe.display().to_string());
    let out = std::process::Command::new("reg")
        .args([
            "add",
            RUN_KEY_PATH,
            "/v",
            RUN_VALUE_NAME,
            "/t",
            "REG_SZ",
            "/d",
            &cmd,
            "/f",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Could not update Windows startup setting: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err("Windows refused to save the startup entry.".into())
    }
}

#[cfg(not(windows))]
pub fn set_enabled(_enable: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_exe_path_for_run_key() {
        assert_eq!(
            format_run_command(r"C:\Program Files\Aries\aries.exe"),
            r#""C:\Program Files\Aries\aries.exe""#
        );
    }
}
