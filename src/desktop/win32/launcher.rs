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

fn open_new_surface_in_window(hwnd_id: &str, exe: &str) -> Result<(), DesktopError> {
    let Some(kind) = new_surface_kind(exe) else {
        return Ok(());
    };
    let focused = focus::foreground_identity()
        .is_some_and(|(_, live)| live.id.eq_ignore_ascii_case(hwnd_id) && !focus::is_own_window_id(&live.id));
    if !focused {
        return Ok(());
    }
    let chord: &[u16] = match kind {
        NewSurfaceKind::NewTab => &[VK_CONTROL, b'T' as u16],
        NewSurfaceKind::NewTerminalTab => &[VK_CONTROL, VK_SHIFT, b'T' as u16],
        NewSurfaceKind::NewDocument => &[VK_CONTROL, b'N' as u16],
    };
    input::send_vk_chord(chord)
}

fn reuse_open_app_if_present(target: &str) -> Result<bool, DesktopError> {
    let Some(exe) = resolve_target_exe(target) else {
        return Ok(false);
    };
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
    std::thread::sleep(std::time::Duration::from_millis(80));
    open_new_surface_in_window(&id, &exe)?;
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
        focus::foreground_identity()
            .is_some_and(|(_, live)| live.id.eq_ignore_ascii_case(&id) && !focus::is_own_window_id(&live.id))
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
    // Wait briefly if the user started typing or switched away before typing the URL.
    let wait_until_safe = || -> Result<(), DesktopError> {
        let mut notified = false;
        loop {
            if cancel.is_cancelled() {
                if notified {
                    crate::control::physical_gate::set_waiting_for_user(false);
                }
                return Err(DesktopError::Cancelled);
            }
            let user_typing = crate::control::physical_gate::is_user_typing_within(
                crate::control::physical_gate::USER_TYPING_QUIET_MS,
            );
            if is_target_focused() && !user_typing {
                if notified {
                    crate::control::physical_gate::set_waiting_for_user(false);
                }
                return Ok(());
            }
            if !notified {
                notified = true;
                crate::control::physical_gate::set_waiting_for_user(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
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
    let reused = tokio::task::spawn_blocking(move || reuse_open_browser_for_url(&url_reuse, &cancel_reuse))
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
        let missing =
            || DesktopError::Unavailable(format!("Cannot resolve application {target:?}"));
        let reuse_target = target.to_owned();
        let reused = tokio::task::spawn_blocking(move || reuse_open_app_if_present(&reuse_target))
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
                        (None, None) => return Err(missing()),
                        (Some(_), Some(_)) => return Err(DesktopError::InvalidInput(
                            "Ambiguous Copilot application. Specify an executable path or AppID."
                                .into(),
                        )),
                    }
                }
            };
        match shell_worker(CancellationToken::new(), move |ready| {
            shell_execute(destination, ready)
        })
        .await?
        {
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
}
