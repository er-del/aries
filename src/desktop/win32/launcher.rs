//! Resolve a literal application and let the Windows shell report launch status.
//! The optional PowerShell helper only enumerates registered Start entries.
use std::{
    env,
    ffi::{OsStr, OsString, c_void},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Stdio,
    ptr::{null, null_mut},
};

use tokio::{process::Command, sync::OnceCell};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{VK_CONTROL, VK_RETURN, VK_SHIFT},
    WindowsAndMessaging::SW_SHOWNORMAL,
};

use super::{
    DesktopError, focus, input,
    win32_plan::{
        AppTarget, NewSurfaceKind, StartApp, app_target, executable, installed_browser,
        new_surface_kind, pick_most_recent_browser_window, pick_most_recent_window,
        resolve_start_app, resolve_target_exe, shell_worker, start_path, web_url,
    },
};
use crate::control::DispatchDisposition;

/// Maximum time `reuse_open_browser_for_url` waits for focus/idle before aborting.
const BROWSER_REUSE_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

fn should_send_new_surface_chord(
    cancelled: bool,
    user_typing: bool,
    target_focused: bool,
) -> Result<bool, DesktopError> {
    if cancelled {
        return Err(DesktopError::Cancelled);
    }
    Ok(target_focused && !user_typing)
}

fn wait_until_safe_with(
    deadline: std::time::Instant,
    mut is_cancelled: impl FnMut() -> bool,
    mut is_safe: impl FnMut() -> bool,
    mut set_waiting: impl FnMut(bool),
    mut sleep: impl FnMut(std::time::Duration),
) -> Result<(), DesktopError> {
    let mut notified = false;
    loop {
        if is_cancelled() {
            if notified {
                set_waiting(false);
            }
            return Err(DesktopError::Cancelled);
        }
        if is_safe() {
            if notified {
                set_waiting(false);
            }
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            if notified {
                set_waiting(false);
            }
            return Err(DesktopError::Unavailable(
                "Timed out waiting for browser window to become idle and focused.".into(),
            ));
        }
        if !notified {
            notified = true;
            set_waiting(true);
        }
        sleep(std::time::Duration::from_millis(100));
    }
}

fn open_new_surface_in_window(
    hwnd_id: &str,
    exe: &str,
    cancel: &CancellationToken,
) -> Result<(), DesktopError> {
    let Some(kind) = new_surface_kind(exe) else {
        return Ok(());
    };
    let focused = focus::foreground_identity().is_some_and(|(_, live)| {
        live.id.eq_ignore_ascii_case(hwnd_id) && !focus::is_own_window_id(&live.id)
    });
    let user_typing = crate::control::physical_gate::is_user_typing_within(
        crate::control::physical_gate::USER_TYPING_QUIET_MS,
    );
    if !should_send_new_surface_chord(cancel.is_cancelled(), user_typing, focused)? {
        return Ok(());
    }
    let chord: &[u16] = match kind {
        NewSurfaceKind::NewTab => &[VK_CONTROL, b'T' as u16],
        NewSurfaceKind::NewTerminalTab => &[VK_CONTROL, VK_SHIFT, b'T' as u16],
        NewSurfaceKind::NewDocument => &[VK_CONTROL, b'N' as u16],
    };
    input::send_vk_chord(chord)
}

fn reuse_open_app_if_present(
    target: &str,
    cancel: &CancellationToken,
) -> Result<bool, DesktopError> {
    let Some(exe) = resolve_target_exe(target) else {
        return Ok(false);
    };
    if cancel.is_cancelled() {
        return Err(DesktopError::Cancelled);
    }
    let Ok(windows) = focus::find_open_windows() else {
        return Ok(false);
    };
    let Some(existing) = pick_most_recent_window(&windows, &exe) else {
        return Ok(false);
    };
    let id = existing.id.clone();
    if focus::is_own_window_id(&id) {
        return Ok(false);
    }
    if !focus::restore_and_focus_sync(&id)? {
        return Ok(false);
    }
    if cancel.is_cancelled() {
        return Err(DesktopError::Cancelled);
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    open_new_surface_in_window(&id, &exe, cancel)?;
    Ok(true)
}

fn reuse_open_browser_for_url(url: &str, cancel: &CancellationToken) -> Result<bool, DesktopError> {
    let Ok(windows) = focus::find_open_windows() else {
        return Ok(false);
    };
    let Some(existing) = pick_most_recent_browser_window(&windows) else {
        return Ok(false);
    };
    let id = existing.id.clone();
    let exe = existing.app.clone().unwrap_or_default();
    if focus::is_own_window_id(&id) || !is_safe_browser_reuse(&exe) {
        return Ok(false);
    }
    if !focus::restore_and_focus_sync(&id)? {
        return Ok(false);
    }
    if cancel.is_cancelled() {
        return Err(DesktopError::Cancelled);
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    // Verify the browser window is still focused before opening a new tab.
    let is_target_focused = || {
        focus::foreground_identity().is_some_and(|(_, live)| {
            live.id.eq_ignore_ascii_case(&id) && !focus::is_own_window_id(&live.id)
        })
    };
    if !is_target_focused() {
        return Ok(false);
    }
    // Open a NEW TAB so the user's current tab is never replaced or closed.
    input::send_vk_chord(&[VK_CONTROL, b'T' as u16])?;
    std::thread::sleep(std::time::Duration::from_millis(180));
    if cancel.is_cancelled() {
        return Err(DesktopError::Cancelled);
    }
    // Wait briefly (bounded by BROWSER_REUSE_WAIT_TIMEOUT) if the user started typing
    // or switched away before typing the URL.
    let deadline = std::time::Instant::now() + BROWSER_REUSE_WAIT_TIMEOUT;
    let wait_until_safe = || -> Result<(), DesktopError> {
        wait_until_safe_with(
            deadline,
            || cancel.is_cancelled(),
            || {
                let user_typing = crate::control::physical_gate::is_user_typing_within(
                    crate::control::physical_gate::USER_TYPING_QUIET_MS,
                );
                is_target_focused() && !user_typing
            },
            crate::control::physical_gate::set_waiting_for_user,
            std::thread::sleep,
        )
    };
    for ch in url.chars() {
        wait_until_safe()?;
        input::type_char(ch)?;
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    wait_until_safe()?;
    input::send_vk_chord(&[VK_RETURN])?;
    Ok(true)
}

fn is_safe_browser_reuse(exe: &str) -> bool {
    super::win32_plan::is_browser_exe(exe)
}

pub(super) struct Launcher {
    search: Vec<PathBuf>,
    powershell: Option<PathBuf>,
    apps: OnceCell<Vec<StartApp>>,
}

enum Destination {
    File(PathBuf),
    Start(String),
    Url(String),
}

pub(super) async fn dispatch_url(
    url: &str,
    cancel: CancellationToken,
) -> Result<DispatchDisposition, DesktopError> {
    let url = web_url(url)?;
    let url_reuse = url.clone();
    let cancel_reuse = cancel.clone();
    let reused =
        tokio::task::spawn_blocking(move || reuse_open_browser_for_url(&url_reuse, &cancel_reuse))
            .await
            .map_err(|e| DesktopError::Backend(e.to_string()))?;
    match reused {
        Ok(true) => return Ok(DispatchDisposition::Dispatched),
        Err(DesktopError::Cancelled) => return Err(DesktopError::Cancelled),
        Err(e) => return Err(e),
        Ok(false) => {}
    }
    shell_worker(cancel, move |ready| {
        shell_execute(Destination::Url(url), ready)
    })
    .await
}

impl Launcher {
    pub(super) fn discover() -> Self {
        let search = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();
        let mut buffer = [0; 260];
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        let powershell = (0 < len && len < buffer.len())
            .then(|| {
                PathBuf::from(OsString::from_wide(&buffer[..len]))
                    .join(r"WindowsPowerShell\v1.0\powershell.exe")
            })
            .filter(|path| path.is_file());
        Self {
            search,
            powershell,
            apps: OnceCell::new(),
        }
    }

    pub(super) async fn launch(&self, target: &str) -> Result<(), DesktopError> {
        self.launch_with_cancel(target, CancellationToken::new())
            .await
    }

    pub(super) async fn launch_with_cancel(
        &self,
        target: &str,
        cancel: CancellationToken,
    ) -> Result<(), DesktopError> {
        let missing =
            || DesktopError::Unavailable(format!("Cannot resolve application {target:?}"));
        let reuse_target = target.to_owned();
        let cancel_reuse = cancel.clone();
        let reused = tokio::task::spawn_blocking(move || {
            reuse_open_app_if_present(&reuse_target, &cancel_reuse)
        })
        .await
        .map_err(|e| DesktopError::Backend(e.to_string()))?;
        if reused? {
            return Ok(());
        }
        let destination =
            match app_target(target)? {
                AppTarget::Executable(path) => {
                    if !Path::new(path).is_file() {
                        return Err(missing());
                    }
                    Destination::File(path.into())
                }
                AppTarget::Name(name) => {
                    let roots = [
                        "LOCALAPPDATA",
                        "ProgramFiles",
                        "ProgramFiles(x86)",
                        "ProgramW6432",
                    ]
                    .into_iter()
                    .filter_map(env::var_os)
                    .map(PathBuf::from);
                    let file = executable(name, &self.search, app_path)
                        .or_else(|| installed_browser(name, roots));
                    // A bare Copilot request can also name a packaged app or Edge
                    // shortcut even when a standalone executable is installed.
                    let start = if file.is_none() || name.eq_ignore_ascii_case("copilot") {
                        let helper = self.powershell.as_deref().ok_or_else(|| {
                            DesktopError::Unavailable("Cannot enumerate Windows Start apps".into())
                        })?;
                        let apps = self.apps.get_or_try_init(|| start_apps(helper)).await?;
                        resolve_start_app(name, apps)?
                    } else {
                        None
                    };
                    match (file, start) {
                        (Some(path), None) => Destination::File(path),
                        (None, Some(id)) => Destination::Start(start_path(id)),
                        (None, None) => {
                            if launch_browser_profile(name).is_ok() {
                                return Ok(());
                            }
                            return Err(missing());
                        }
                        (Some(_), Some(_)) => return Err(DesktopError::InvalidInput(
                            "Ambiguous Copilot application. Specify an executable path or AppID."
                                .into(),
                        )),
                    }
                }
            };
        match shell_worker(cancel, move |ready| shell_execute(destination, ready)).await? {
            DispatchDisposition::Dispatched => Ok(()),
            _ => Err(DesktopError::Backend(
                "Windows application launch uncertain".into(),
            )),
        }
    }
}

async fn start_apps(powershell: &Path) -> Result<Vec<StartApp>, DesktopError> {
    const LIST: &str = r#"$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
ConvertTo-Json -Compress -InputObject @(Get-StartApps | Select-Object Name,AppID)"#;
    let output = Command::new(powershell)
        .env_remove("PSModulePath")
        .args(["-NoProfile", "-NonInteractive", "-Command", LIST])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| DesktopError::Backend(format!("Get-StartApps: {error}")))?;
    if !output.status.success() {
        return Err(DesktopError::Backend(format!(
            "Get-StartApps: {}",
            output.status
        )));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|err| DesktopError::Backend(format!("Get-StartApps: {err}")))
}

/// Strip common phrases like `"my smart chrome profile"` -> `("smart", Some("chrome"))`.
fn parse_browser_profile_query(raw: &str) -> (String, Option<&'static str>) {
    let lower = raw.trim().to_ascii_lowercase();
    let browser = if lower.contains("edge") {
        Some("edge")
    } else if lower.contains("chrome") {
        Some("chrome")
    } else {
        None
    };
    let mut cleaned = lower;
    for phrase in [
        "google chrome",
        "microsoft edge",
        "chrome",
        "edge",
        "profile",
        "browser",
        "my ",
        "the ",
    ] {
        cleaned = cleaned.replace(phrase, " ");
    }
    let name = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    (name, browser)
}

/// Allow only simple Chromium profile directory names (reject traversal, slashes,
/// leading dashes/dots, control characters, and Windows-reserved filename characters).
fn is_valid_chromium_profile_dir(dir_name: &str) -> bool {
    if dir_name.is_empty() || dir_name.len() > 128 {
        return false;
    }
    if dir_name.trim() != dir_name
        || dir_name.starts_with('-')
        || dir_name.starts_with('.')
        || dir_name.contains("..")
    {
        return false;
    }
    !dir_name.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
    })
}

/// Match a browser profile display name (e.g. `"Smart"`) inside a Chromium `Local State` JSON file.
fn match_profile_in_local_state(
    local_state_json: &str,
    wanted_name: &str,
) -> Option<(String, String)> {
    let wanted = wanted_name.trim().to_ascii_lowercase();
    if wanted.is_empty() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(local_state_json).ok()?;
    let cache = val.pointer("/profile/info_cache")?.as_object()?;
    for (dir_name, meta) in cache {
        if !is_valid_chromium_profile_dir(dir_name) {
            continue;
        }
        let display = meta
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let gaia = meta
            .get("gaia_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let shortcut = meta
            .get("shortcut_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if display.eq_ignore_ascii_case(&wanted)
            || gaia.eq_ignore_ascii_case(&wanted)
            || shortcut.eq_ignore_ascii_case(&wanted)
            || dir_name.eq_ignore_ascii_case(&wanted)
        {
            let shown = if display.is_empty() {
                dir_name
            } else {
                display
            };
            return Some((dir_name.clone(), shown.to_string()));
        }
    }
    None
}

/// Locate and launch a Google Chrome or Microsoft Edge profile by display name.
pub(super) fn launch_browser_profile(raw_target: &str) -> Result<String, DesktopError> {
    let (wanted, preferred_browser) = parse_browser_profile_query(raw_target);
    if wanted.is_empty() {
        return Err(DesktopError::Unavailable("Empty profile name".into()));
    }
    let local_app = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| DesktopError::Unavailable("LOCALAPPDATA unavailable".into()))?;
    let candidates: &[(&str, &str, &str)] = match preferred_browser {
        Some("edge") => &[(
            "Microsoft Edge",
            "msedge.exe",
            r"Microsoft\Edge\User Data\Local State",
        )],
        Some("chrome") => &[(
            "Google Chrome",
            "chrome.exe",
            r"Google\Chrome\User Data\Local State",
        )],
        _ => &[
            (
                "Google Chrome",
                "chrome.exe",
                r"Google\Chrome\User Data\Local State",
            ),
            (
                "Microsoft Edge",
                "msedge.exe",
                r"Microsoft\Edge\User Data\Local State",
            ),
        ],
    };
    let roots: Vec<PathBuf> = [
        "LOCALAPPDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
    ]
    .into_iter()
    .filter_map(env::var_os)
    .map(PathBuf::from)
    .collect();
    let search: Vec<PathBuf> = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();

    for (label, exe_name, state_rel) in candidates {
        let state_path = local_app.join(state_rel);
        let Ok(raw_state) = std::fs::read_to_string(&state_path) else {
            continue;
        };
        let Some((dir_name, display_name)) = match_profile_in_local_state(&raw_state, &wanted)
        else {
            continue;
        };
        if !is_valid_chromium_profile_dir(&dir_name) {
            return Err(DesktopError::InvalidInput(format!(
                "Rejected invalid {label} profile directory name"
            )));
        }
        let browser_key = if *exe_name == "chrome.exe" {
            "chrome"
        } else {
            "edge"
        };
        let exe_path = executable(exe_name, &search, app_path)
            .or_else(|| installed_browser(browser_key, roots.clone()))
            .ok_or_else(|| DesktopError::Unavailable(format!("{label} executable not found")))?;
        std::process::Command::new(exe_path)
            .arg(format!("--profile-directory={dir_name}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| DesktopError::Backend(format!("Failed to launch {label} profile: {e}")))?;
        return Ok(format!("{label} profile '{display_name}'"));
    }
    Err(DesktopError::Unavailable(format!(
        "No Chrome/Edge profile matched {raw_target:?}"
    )))
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn app_path(exe: &str) -> Option<PathBuf> {
    const HKCU: isize = -2147483647;
    const HKLM: isize = -2147483646;
    // RegGetValue expands REG_EXPAND_SZ unless RRF_NOEXPAND is set.
    const STRINGS: u32 = 0x02 | 0x04;
    let key = wide(format!(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}"
    ));
    let mut value = vec![0u16; 32768];
    for hive in [HKCU, HKLM] {
        let mut bytes = (value.len() * size_of::<u16>()) as u32;
        let result = unsafe {
            RegGetValueW(
                hive as *mut _,
                key.as_ptr(),
                null(),
                STRINGS,
                null_mut(),
                value.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if result == 0
            && let Ok(raw) = String::from_utf16(&value[..bytes as usize / 2])
            && let Ok(AppTarget::Executable(path)) = app_target(raw.trim_end_matches('\0'))
            && Path::new(path).is_file()
        {
            return Some(path.into());
        }
    }
    None
}

fn shell_execute(destination: Destination, ready: &dyn Fn() -> bool) -> io::Result<()> {
    const COINIT_APARTMENTTHREADED: u32 = 2;
    const SEE_MASK_NOASYNC: u32 = 0x100;
    const SEE_MASK_FLAG_NO_UI: u32 = 0x400;
    const SEE_MASK_INVOKEIDLIST: u32 = 0x0c;
    let result = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED) };
    if result < 0 {
        return Err(io::Error::other(format!("CoInitializeEx: {result:#x}")));
    }
    let mut info = ShellExecuteInfo {
        size: size_of::<ShellExecuteInfo>() as u32,
        mask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        show: SW_SHOWNORMAL,
        ..Default::default()
    };
    let name = match destination {
        Destination::File(path) => wide(path),
        Destination::Url(url) => wide(url),
        Destination::Start(id) => {
            let name = wide(id);
            info.mask |= SEE_MASK_INVOKEIDLIST;
            let mut item = null_mut();
            let result =
                unsafe { SHParseDisplayName(name.as_ptr(), null_mut(), &mut item, 0, null_mut()) };
            if result < 0 || item.is_null() {
                unsafe { CoUninitialize() };
                return Err(io::Error::other(format!("SHParseDisplayName: {result:#x}")));
            }
            info.item = item;
            name
        }
    };
    if info.item.is_null() {
        info.file = name.as_ptr();
    }
    if !ready() {
        unsafe {
            CoTaskMemFree(info.item);
            CoUninitialize();
        }
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    // The shell can reuse a running process. Success confirms dispatch only.
    // Foreground verification needs a separate observation of the target HWND.
    let ok = unsafe { ShellExecuteExW(&mut info) };
    let error = (ok == 0).then(io::Error::last_os_error);
    drop(name);
    unsafe {
        CoTaskMemFree(info.item);
        CoUninitialize();
    }
    error.map_or(Ok(()), Err)
}

// shellapi.h SHELLEXECUTEINFOW. The shell and registry bindings are not
// part of this crate's windows-sys feature set.
#[repr(C)]
#[cfg_attr(target_arch = "x86", repr(packed(1)))]
#[derive(Default)]
struct ShellExecuteInfo {
    size: u32,
    mask: u32,
    owner: *mut c_void,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: *mut c_void,
    item: *mut c_void,
    class: *const u16,
    class_key: *mut c_void,
    hot_key: u32,
    icon: *mut c_void,
    process: *mut c_void,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteExW(info: *mut ShellExecuteInfo) -> i32;
    fn SHParseDisplayName(
        name: *const u16,
        context: *mut c_void,
        item: *mut *mut c_void,
        mask: u32,
        attrs: *mut u32,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *const c_void, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(ptr: *mut c_void);
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        hive: *mut c_void,
        key: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        bytes: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, capacity: u32) -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bare_copilot_requires_start_app_discovery_even_with_a_path_match() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Copilot.exe"), []).unwrap();
        let launcher = Launcher {
            search: vec![dir.path().to_owned()],
            powershell: None,
            apps: OnceCell::new(),
        };
        assert!(matches!(
            launcher.launch("Copilot").await,
            Err(DesktopError::Unavailable(reason)) if reason.contains("Start apps")
        ));
    }

    #[test]
    fn shell_reports_failed_activation_for_a_missing_executable() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("Missing Application.exe");
        let error = shell_execute(Destination::File(missing), &|| true).unwrap_err();
        assert!(error.raw_os_error().is_some(), "{error}");
    }

    #[test]
    fn wait_until_safe_with_times_out_cancels_and_clears_waiting_flag() {
        let mut waiting_events = Vec::new();
        let err = wait_until_safe_with(
            std::time::Instant::now(),
            || false,
            || false,
            |w| waiting_events.push(w),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, DesktopError::Unavailable(_)));
        assert!(waiting_events.is_empty());

        let mut cancelled_events = Vec::new();
        let mut checks = 0;
        let err = wait_until_safe_with(
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            || {
                checks += 1;
                checks >= 2
            },
            || false,
            |w| cancelled_events.push(w),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, DesktopError::Cancelled));
        assert_eq!(cancelled_events, vec![true, false]);

        let mut safe_events = Vec::new();
        let mut safe_checks = 0;
        wait_until_safe_with(
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            || false,
            || {
                safe_checks += 1;
                safe_checks >= 2
            },
            |w| safe_events.push(w),
            |_| {},
        )
        .unwrap();
        assert_eq!(safe_events, vec![true, false]);
    }

    #[test]
    fn should_send_new_surface_chord_respects_cancel_typing_and_focus() {
        assert!(matches!(
            should_send_new_surface_chord(true, false, true),
            Err(DesktopError::Cancelled)
        ));
        assert!(!should_send_new_surface_chord(false, true, true).unwrap());
        assert!(!should_send_new_surface_chord(false, false, false).unwrap());
        assert!(should_send_new_surface_chord(false, false, true).unwrap());
    }

    #[test]
    fn chromium_profile_dir_validation_rejects_traversal_and_flags() {
        for ok in ["Default", "Profile 1", "Guest Profile", "Work_2"] {
            assert!(is_valid_chromium_profile_dir(ok), "expected valid: {ok}");
        }
        for bad in [
            "",
            " ",
            "Default ",
            ".",
            "..",
            "../evil",
            "Profile 1/../../evil",
            r"Profile\1",
            "--remote-debugging-port=9222",
            "-flag",
            ".hidden",
            "a\0b",
            "a\nb",
            "Profile:1",
        ] {
            assert!(
                !is_valid_chromium_profile_dir(bad),
                "expected invalid: {bad:?}"
            );
        }
        let poisoned = r#"{"profile":{"info_cache":{"--evil":{"name":"Smart"},"Profile 2":{"name":"Smart"}}}}"#;
        assert_eq!(
            match_profile_in_local_state(poisoned, "Smart"),
            Some(("Profile 2".into(), "Smart".into()))
        );
    }
}
