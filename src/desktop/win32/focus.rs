//! Win32 visible-window enumeration and exact-HWND activation.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HWND, LPARAM, POINT, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{COLOR_WINDOW, GetSysColor},
    },
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            EnumWindows, GA_ROOT, GWL_EXSTYLE, GetAncestor, GetForegroundWindow, GetPropW,
            GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
            SW_MINIMIZE, SW_RESTORE, SetForegroundWindow, ShowWindowAsync, WM_CLOSE,
            WS_EX_TRANSPARENT, WindowFromPoint,
        },
    },
};

use super::{DesktopError, PILL_PROPERTY, PhysicalPixels, rect, win32_plan, window_class};
use crate::desktop::{
    AppCoverage, CheckResult, Rect, SurfaceEvidence, TargetBinding, WindowGeometry, WindowIdentity,
    focus::{FocusCandidate, executable_basename},
    viewport::ResolvedPoint,
};

const FOREGROUND_SETTLE_TIMEOUT: Duration = Duration::from_millis(150);
const FOREGROUND_SETTLE_POLL: Duration = Duration::from_millis(10);
const CURSOR_OVERLAY_CLASS: &str = "aries.cursor";

static LAST_EXTERNAL_HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Pure guard helper: return true only when a hit window belongs to Aries
/// and is **not** a click-through `Aries.Cursor` overlay.
pub(crate) fn should_block_own_point(is_own: bool, is_transparent_cursor: bool) -> bool {
    is_own && !is_transparent_cursor
}

/// Resolve own-point blocking when the topmost hit may be Aries's own transparent
/// cursor overlay. If so, inspect the underlying non-cursor window(s) in Z-order
/// so a cursor hovering over `MainWindow` still blocks input.
fn resolve_own_point_hit(
    top_is_own: bool,
    top_is_transparent_cursor: bool,
    underlying_is_own: impl FnOnce() -> bool,
) -> bool {
    if top_is_transparent_cursor {
        underlying_is_own()
    } else {
        should_block_own_point(top_is_own, false)
    }
}

fn point_in_rect(x: i32, y: i32, bounds: Rect) -> bool {
    x >= bounds.x
        && x < bounds.x.saturating_add(bounds.width as i32)
        && y >= bounds.y
        && y < bounds.y.saturating_add(bounds.height as i32)
}

/// Return true if `hwnd` belongs to Aries and is the click-through `Aries.Cursor`
/// layered overlay (`WS_EX_TRANSPARENT` + class `Aries.Cursor`). `MainWindow`,
/// `ConfirmPromptWindow`, `SetupWizardWindow`, and `Surface` are never matched here.
pub(crate) fn is_transparent_cursor_overlay(hwnd: HWND) -> bool {
    if hwnd.is_null() || !is_own_hwnd(hwnd) {
        return false;
    }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TRANSPARENT) == 0 {
        return false;
    }
    window_class(hwnd).is_some_and(|class| class.eq_ignore_ascii_case(CURSOR_OVERLAY_CLASS))
}

/// Inspect visible, non-iconic, non-cloaked top-level windows in Z-order behind
/// Aries's transparent cursor overlay at `(x, y)`.
fn underlying_point_is_own(x: i32, y: i32) -> bool {
    struct Probe {
        x: i32,
        y: i32,
        hit_own: Option<bool>,
    }

    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        let probe = unsafe { &mut *(data as *mut Probe) };
        if unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 } || is_window_cloaked(hwnd) {
            return 1;
        }
        if is_transparent_cursor_overlay(hwnd) {
            return 1;
        }
        let Some(bounds) = outer_bounds(hwnd) else {
            return 1;
        };
        if !point_in_rect(probe.x, probe.y, bounds) {
            return 1;
        }
        probe.hit_own = Some(is_own_hwnd(hwnd));
        0
    }

    let mut probe = Probe {
        x,
        y,
        hit_own: None,
    };
    let complete = unsafe { EnumWindows(Some(collect), (&raw mut probe) as LPARAM) };
    // Fail closed if EnumWindows aborted unexpectedly before finding a window.
    probe.hit_own.unwrap_or(complete == 0)
}

/// Record a non-Aries foreground HWND so Aries can restore it before acting
/// if one of Aries's own windows temporarily took focus.
pub(crate) fn record_external_foreground(hwnd: HWND) {
    if !hwnd.is_null() && !is_own_hwnd(hwnd) && unsafe { IsWindow(hwnd) != 0 } {
        LAST_EXTERNAL_HWND.store(hwnd as usize, Ordering::Release);
    }
}

/// Return the last recorded valid non-Aries foreground HWND, if still open.
#[allow(dead_code)]
pub(crate) fn last_external_foreground() -> Option<HWND> {
    let raw = LAST_EXTERNAL_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return None;
    }
    let hwnd = raw as HWND;
    if unsafe { IsWindow(hwnd) != 0 } && !is_own_hwnd(hwnd) {
        Some(hwnd)
    } else {
        LAST_EXTERNAL_HWND
            .compare_exchange(raw, 0, Ordering::AcqRel, Ordering::Acquire)
            .ok();
        None
    }
}

/// Restore focus to the last non-Aries foreground window when Aries is in front.
/// Returns a plain-English `"Aries window was in front"` error if no external
/// window is available or focus could not be restored.
#[allow(dead_code)]
pub(crate) fn restore_last_external_foreground() -> Result<bool, DesktopError> {
    if !is_own_foreground() {
        let fg = unsafe { GetForegroundWindow() };
        record_external_foreground(fg);
        return Ok(false);
    }
    let Some(target) = last_external_foreground() else {
        return Err(DesktopError::Backend(
            "Aries window was in front and no previous app window was available to restore.".into(),
        ));
    };
    let id = format!("{target:p}");
    match activate_hwnd(target as usize, &id, &AtomicBool::new(false)) {
        Ok(true) => Ok(true),
        Ok(false) => Err(DesktopError::Backend(
            "Aries window was in front and could not restore focus to the previous app.".into(),
        )),
        Err(_) => Err(DesktopError::Backend(
            "Aries window was in front and could not restore focus to the previous app.".into(),
        )),
    }
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    hr == 0 && cloaked != 0
}

fn process_id(hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (thread != 0 && pid != 0).then_some(pid)
}

fn process_image_path(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; 1024];
    let mut len = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 || len == 0 {
        return None;
    }
    String::from_utf16(&buffer[..len as usize]).ok()
}

fn process_name(pid: u32) -> Option<String> {
    executable_basename(&process_image_path(pid)?)
}

/// Return true if `pid` matches `ARIES_PARENT_PID` or runs the same Aries executable
/// path as this process, ensuring child runners can never control parent UI windows
/// (such as Slint `MainWindow`, `ConfirmPromptWindow`, or `SetupWizardWindow`).
pub(crate) fn is_own_process_id(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    if let Some(parent_pid) = std::env::var(crate::overlay::bridge::PARENT_PID_ENV)
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        && pid == parent_pid
    {
        return true;
    }
    if let (Ok(me), Some(other)) = (std::env::current_exe(), process_image_path(pid)) {
        let me_str = me.to_string_lossy().to_ascii_lowercase();
        let other_str = other.to_ascii_lowercase();
        if me_str == other_str {
            return true;
        }
    }
    false
}

/// Return true if `hwnd` belongs to Aries itself (own PID, parent Aries UI PID,
/// same executable path, `PILL_PROPERTY`, or an `Aries.*` window class).
pub(crate) fn is_own_hwnd(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    if process_id(hwnd).is_some_and(is_own_process_id) {
        return true;
    }
    if unsafe { !GetPropW(hwnd, PILL_PROPERTY).is_null() } {
        return true;
    }
    window_class(hwnd).is_some_and(|class| {
        let lower = class.to_ascii_lowercase();
        lower == "aries" || lower.starts_with("aries.")
    })
}

/// Return true if the window id string refers to one of Aries's own windows.
pub(crate) fn is_own_window_id(id: &str) -> bool {
    parse_hwnd_id(id).is_some_and(|raw| is_own_hwnd(raw as HWND))
}

/// Return true if the physical screen point `(x, y)` lies on one of Aries's own windows.
/// Click-through `Aries.Cursor` overlays (`WS_EX_TRANSPARENT`) owned by Aries are skipped,
/// and the underlying window(s) at `(x, y)` are checked in Z-order.
pub(crate) fn is_own_point(x: i32, y: i32) -> bool {
    let child = unsafe { WindowFromPoint(POINT { x, y }) };
    if child.is_null() {
        return false;
    }
    let root = unsafe { GetAncestor(child, GA_ROOT) };
    let transparent_cursor =
        is_transparent_cursor_overlay(child) || is_transparent_cursor_overlay(root);
    resolve_own_point_hit(
        is_own_hwnd(root) || is_own_hwnd(child),
        transparent_cursor,
        || underlying_point_is_own(x, y),
    )
}

/// Return true if the currently focused foreground window belongs to Aries.
pub(crate) fn is_own_foreground() -> bool {
    is_own_hwnd(unsafe { GetForegroundWindow() })
}

/// Return true if the current cursor position lies over one of Aries's own windows.
pub(crate) fn is_own_cursor() -> bool {
    let Ok(pixels) = PhysicalPixels::enter() else {
        return false;
    };
    let Ok(pt) = pixels.cursor() else {
        return false;
    };
    is_own_point(pt.x, pt.y)
}

/// Minimize a window directly via Win32 without clicking its title bar button.
pub(crate) fn minimize_window(id: &str) -> Result<(), DesktopError> {
    let raw = parse_hwnd_id(id)
        .ok_or_else(|| DesktopError::InvalidInput(format!("invalid window id {id:?}")))?;
    let hwnd = raw as HWND;
    if is_own_hwnd(hwnd) {
        return Err(DesktopError::Backend(
            "Blocked: Aries cannot minimize its own window.".into(),
        ));
    }
    unsafe {
        if IsWindow(hwnd) == 0 {
            return Err(DesktopError::Backend(format!(
                "window {id} is no longer open"
            )));
        }
        if ShowWindowAsync(hwnd, SW_MINIMIZE) == 0 {
            return Err(DesktopError::Backend(format!(
                "ShowWindowAsync(SW_MINIMIZE) failed for {id}"
            )));
        }
    }
    Ok(())
}

/// Request a graceful window close via `WM_CLOSE` without clicking the close button.
pub(crate) fn close_window(id: &str) -> Result<(), DesktopError> {
    let raw = parse_hwnd_id(id)
        .ok_or_else(|| DesktopError::InvalidInput(format!("invalid window id {id:?}")))?;
    let hwnd = raw as HWND;
    if is_own_hwnd(hwnd) {
        return Err(DesktopError::Backend(
            "Blocked: Aries cannot close its own window.".into(),
        ));
    }
    unsafe {
        if IsWindow(hwnd) == 0 {
            return Err(DesktopError::Backend(format!(
                "window {id} is no longer open"
            )));
        }
        if PostMessageW(hwnd, WM_CLOSE, 0, 0) == 0 {
            return Err(DesktopError::Backend(format!(
                "PostMessageW(WM_CLOSE) failed for {id}"
            )));
        }
    }
    Ok(())
}

/// Win32 window class name for a window id.
pub(crate) fn window_class_by_id(id: &str) -> Option<String> {
    window_class(parse_hwnd_id(id)? as HWND)
}

/// Effective DPI for a window id (96 at 100% scaling).
pub(crate) fn window_dpi_by_id(id: &str) -> Option<u32> {
    let dpi = unsafe { GetDpiForWindow(parse_hwnd_id(id)? as HWND) };
    (dpi > 0).then_some(dpi)
}

/// Lightweight version fingerprint (executable size and mtime) for invalidating saved coordinates on app updates.
pub(crate) fn app_version_by_id(id: &str) -> Option<String> {
    let pid = process_id(parse_hwnd_id(id)? as HWND)?;
    let path = process_image_path(pid)?;
    let meta = std::fs::metadata(path).ok()?;
    let mtime_s = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(format!("{}:{mtime_s}", meta.len()))
}

/// Approximate system light/dark polarity via `GetSysColor(COLOR_WINDOW)` luminance (zero-spawn, no registry).
pub(crate) fn system_uses_light_theme() -> bool {
    let color = unsafe { GetSysColor(COLOR_WINDOW) };
    let r = color & 0xFF;
    let g = (color >> 8) & 0xFF;
    let b = (color >> 16) & 0xFF;
    (r * 299 + g * 587 + b * 114) / 1000 >= 128
}

fn process_start(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut start = FILETIME::default();
        let ok = GetProcessTimes(
            process,
            &mut start,
            &mut FILETIME::default(),
            &mut FILETIME::default(),
            &mut FILETIME::default(),
        );
        CloseHandle(process);
        (ok != 0).then(|| {
            ((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime)).to_string()
        })
    }
}

pub(super) fn hit((x, y): (i32, i32)) -> Option<WindowIdentity> {
    let child = unsafe { WindowFromPoint(POINT { x, y }) };
    identity(unsafe { GetAncestor(child, GA_ROOT) })
}

pub(crate) fn excluded_class(hwnd: HWND, apps: &[String]) -> bool {
    !apps.is_empty()
        && window_class(hwnd)
            .is_some_and(|class| crate::desktop::semantic::app_excluded(apps, || Some(class)))
}

fn identity(hwnd: HWND) -> Option<WindowIdentity> {
    let pid = process_id(hwnd)?;
    Some(WindowIdentity {
        id: format!("{hwnd:p}"),
        app: process_name(pid),
        process_id: Some(pid),
        lifetime: process_start(pid),
    })
}

pub(crate) fn foreground_identity() -> Option<(HWND, WindowIdentity)> {
    let hwnd = unsafe { GetForegroundWindow() };
    record_external_foreground(hwnd);
    Some((hwnd, identity(hwnd)?))
}

pub(super) fn window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buf = vec![0; len as usize + 1];
    let written = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..written as usize])
}

pub(super) fn outer_bounds(hwnd: HWND) -> Option<Rect> {
    let mut raw = RECT::default();
    (unsafe { GetWindowRect(hwnd, &mut raw) } != 0
        && raw.left <= raw.right
        && raw.top <= raw.bottom)
        .then(|| rect(raw))
}

fn visible_frame(hwnd: HWND) -> Option<Rect> {
    let mut raw = RECT::default();
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut raw).cast(),
            size_of::<RECT>() as u32,
        )
    };
    (hr == 0 && raw.left < raw.right && raw.top < raw.bottom).then(|| rect(raw))
}

pub(super) fn visible_frame_bounds(id: &str) -> Option<Rect> {
    visible_frame(parse_hwnd_id(id)? as HWND)
}

pub(super) fn app_coverage(source: Rect, apps: &[String]) -> AppCoverage {
    if apps.is_empty() {
        return AppCoverage::Covered;
    }
    let Ok(_pixels) = PhysicalPixels::enter() else {
        return AppCoverage::Uncertain;
    };
    struct Probe<'a> {
        source: Rect,
        apps: &'a [String],
        result: AppCoverage,
    }

    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        // EnumWindows is synchronous. Do not use the title-filtered focus list
        // here: even a nameless tool window can contribute captured pixels.
        let probe = unsafe { &mut *(data as *mut Probe<'_>) };
        if unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 } || is_window_cloaked(hwnd) {
            return 1;
        }
        let coverage =
            win32_plan::window_coverage(probe.source, outer_bounds(hwnd), probe.apps, || {
                if excluded_class(hwnd, probe.apps) {
                    return window_class(hwnd);
                }
                process_id(hwnd).and_then(process_name)
            });
        if coverage != AppCoverage::Covered {
            probe.result = coverage;
        }
        i32::from(coverage != AppCoverage::Excluded)
    }

    let mut probe = Probe {
        source,
        apps,
        result: AppCoverage::Covered,
    };
    let complete = unsafe { EnumWindows(Some(collect), (&raw mut probe) as LPARAM) };
    if complete == 0 && probe.result != AppCoverage::Excluded {
        return AppCoverage::Uncertain;
    }
    probe.result
}

/// Only sample the pinned foreground, its geometry and the intended hit.
/// No title, editable-control, UIA or current-cursor queries at the edge.
pub(super) fn preflight(target: &TargetBinding) -> CheckResult {
    let Ok(_pixels) = PhysicalPixels::enter() else {
        return CheckResult::Unavailable;
    };
    let Some((hwnd, foreground)) = foreground_identity() else {
        return CheckResult::Unavailable;
    };
    let original = &target.evidence;
    // WindowInfo supplies an HWND and app. Compare a PID only if the
    // observation actually pinned one, as a semantic sample can.
    let scoped = |mut live: WindowIdentity, pin: &Option<WindowIdentity>| {
        if pin.as_ref().is_none_or(|w| w.process_id.is_none()) {
            live.process_id = None;
        }
        if pin.as_ref().is_none_or(|w| w.lifetime.is_none()) {
            live.lifetime = None;
        }
        live
    };
    let geometry = outer_bounds(hwnd).map(|outer_bounds| WindowGeometry {
        outer_bounds,
        visible_frame_bounds: visible_frame(hwnd),
    });
    let sampled = target.anchor.map(|anchor| ResolvedPoint {
        anchor,
        region: None,
    });
    let hit = target.anchor.and_then(|(x, y)| {
        let child = unsafe { WindowFromPoint(POINT { x, y }) };
        let root = unsafe { GetAncestor(child, GA_ROOT) };
        let live = if root == hwnd {
            foreground.clone()
        } else {
            identity(root)?
        };
        Some(scoped(live, &original.hit))
    });
    if unsafe { GetForegroundWindow() } != hwnd {
        return CheckResult::Changed;
    }
    let live = SurfaceEvidence {
        foreground: Some(scoped(foreground, &original.foreground)),
        geometry,
        hit,
        ..*original
    };
    target.check(
        crate::surface::SurfaceKind::Native,
        None,
        &live,
        sampled.as_ref(),
    )
}

fn enumerate_visible_windows() -> Result<Vec<FocusCandidate>, DesktopError> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) == 0 || is_window_cloaked(hwnd) {
                return 1;
            }
            if !GetPropW(hwnd, PILL_PROPERTY).is_null() {
                return 1;
            }
            let title = window_title(hwnd);
            if title.is_empty() {
                return 1;
            }
            let app = process_id(hwnd).and_then(process_name);
            let class = window_class(hwnd);
            let out = &mut *(data as *mut Vec<FocusCandidate>);
            out.push(FocusCandidate {
                id: format!("{hwnd:p}"),
                title,
                app,
                class,
            });
        }
        1
    }

    win32_plan::enumerate_windows(|out| unsafe {
        EnumWindows(Some(collect), std::ptr::from_mut(out) as LPARAM)
    })
}

fn parse_hwnd_id(id: &str) -> Option<usize> {
    let trimmed = id.trim();
    let value = if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        usize::from_str_radix(hex, 16).ok()?
    } else {
        trimmed.parse::<usize>().ok()?
    };
    (value != 0).then_some(value)
}

fn activate_hwnd(raw: usize, id: &str, cancelled: &AtomicBool) -> Result<bool, DesktopError> {
    let hwnd = raw as HWND;
    if is_own_hwnd(hwnd) {
        return Err(DesktopError::Backend(
            "Blocked: Aries cannot focus its own window.".into(),
        ));
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(DesktopError::Cancelled);
    }
    unsafe {
        if IsWindow(hwnd) == 0 {
            return Err(DesktopError::Backend(format!(
                "focus_window failed: window {id} is no longer open"
            )));
        }
        if IsIconic(hwnd) != 0 && ShowWindowAsync(hwnd, SW_RESTORE) == 0 {
            return Err(DesktopError::Backend(format!(
                "ShowWindowAsync failed to restore window {id}"
            )));
        }
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(DesktopError::Cancelled);
    }
    // The shell or the restore may have activated the target in the meantime.
    if unsafe { GetForegroundWindow() } == hwnd {
        return Ok(true);
    }
    // Restore or an independent shell activation can still settle after a
    // rejected request. Never retry activation or accept a title match.
    let accepted = unsafe { SetForegroundWindow(hwnd) } != 0;
    let deadline = Instant::now() + FOREGROUND_SETTLE_TIMEOUT;
    let mut foreground = unsafe { GetForegroundWindow() };
    while foreground != hwnd && Instant::now() < deadline {
        if cancelled.load(Ordering::Acquire) {
            return Err(DesktopError::Cancelled);
        }
        std::thread::sleep(FOREGROUND_SETTLE_POLL);
        foreground = unsafe { GetForegroundWindow() };
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(DesktopError::Cancelled);
    }
    win32_plan::activation_result(raw, accepted, foreground as usize)
}

pub(crate) fn find_open_windows() -> Result<Vec<FocusCandidate>, DesktopError> {
    let _pixels = PhysicalPixels::enter().map_err(|e| DesktopError::Backend(e.to_string()))?;
    enumerate_visible_windows()
}

pub(crate) fn restore_and_focus_sync(id: &str) -> Result<bool, DesktopError> {
    let raw = parse_hwnd_id(id)
        .ok_or_else(|| DesktopError::InvalidInput(format!("Invalid Windows window ID: {id}")))?;
    activate_hwnd(raw, id, &AtomicBool::new(false))
}

pub(super) async fn list_windows() -> Result<Option<Vec<FocusCandidate>>, DesktopError> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let _guard = CancelOnDrop(cancelled.clone());
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        if !tx.is_closed() && !cancelled.load(Ordering::Acquire) {
            let _ = tx.send(enumerate_visible_windows());
        }
    });
    let windows = rx
        .await
        .map_err(|error| DesktopError::Backend(error.to_string()))??;
    Ok(Some(windows))
}

pub(super) async fn focus_window_by_id(id: &str) -> Result<bool, DesktopError> {
    let raw = parse_hwnd_id(id)
        .ok_or_else(|| DesktopError::InvalidInput(format!("Invalid Windows window ID: {id}")))?;
    let id_owned = id.to_owned();
    let cancelled = Arc::new(AtomicBool::new(false));
    let _guard = CancelOnDrop(cancelled.clone());
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        if !tx.is_closed() && !cancelled.load(Ordering::Acquire) {
            let _ = tx.send(activate_hwnd(raw, &id_owned, &cancelled));
        }
    });
    rx.await
        .map_err(|error| DesktopError::Backend(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_overlay_excluded_from_own_point_check() {
        assert!(!should_block_own_point(true, true));
        assert!(should_block_own_point(true, false));
        assert!(!should_block_own_point(false, false));
        assert!(!should_block_own_point(false, true));

        use std::ptr::{null, null_mut};
        use windows_sys::Win32::{
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        };
        unsafe extern "system" fn nop_wndproc(
            hwnd: HWND,
            msg: u32,
            wp: windows_sys::Win32::Foundation::WPARAM,
            lp: windows_sys::Win32::Foundation::LPARAM,
        ) -> windows_sys::Win32::Foundation::LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        let class_name: Vec<u16> = "Aries.Cursor\0".encode_utf16().collect();
        let hinst = unsafe { GetModuleHandleW(null()) };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(nop_wndproc),
            hInstance: hinst,
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                class_name.as_ptr(),
                WS_POPUP,
                -32_000,
                -32_000,
                8,
                8,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            )
        };
        assert!(!hwnd.is_null());
        assert!(is_transparent_cursor_overlay(hwnd));
        assert!(!is_transparent_cursor_overlay(null_mut()));
        unsafe {
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn resolve_own_point_hit_checks_window_under_transparent_cursor() {
        // Cursor overlay over Aries MainWindow must still block.
        assert!(resolve_own_point_hit(true, true, || true));
        // Cursor overlay over foreign app allows input.
        assert!(!resolve_own_point_hit(true, true, || false));
        // Non-cursor own window blocks without querying underlying windows.
        assert!(resolve_own_point_hit(true, false, || panic!(
            "underlying check must not run for non-cursor own window"
        )));
        // Non-cursor foreign window allows without querying underlying windows.
        assert!(!resolve_own_point_hit(false, false, || panic!(
            "underlying check must not run for foreign window"
        )));

        let r = Rect {
            x: 100,
            y: 200,
            width: 50,
            height: 40,
        };
        assert!(point_in_rect(100, 200, r));
        assert!(point_in_rect(149, 239, r));
        assert!(!point_in_rect(150, 200, r));
        assert!(!point_in_rect(100, 240, r));
        assert!(!point_in_rect(99, 200, r));
    }

    #[test]
    fn foreground_aries_restores_last_external_window_with_plain_reason() {
        LAST_EXTERNAL_HWND.store(0, Ordering::Release);
        assert!(last_external_foreground().is_none());
        // If our own window happens to be foreground in a test, restore must
        // return a plain-English reason mentioning "Aries window was in front".
        if is_own_foreground() {
            let err = restore_last_external_foreground().unwrap_err().to_string();
            assert!(
                err.contains("Aries window was in front"),
                "unexpected error: {err}"
            );
        } else {
            assert!(!restore_last_external_foreground().unwrap());
        }
    }

    #[test]
    fn cross_process_own_window_guard_blocks_self_and_parent_pid() {
        assert!(is_own_process_id(std::process::id()));
        let sentinel = 4_000_007u32;
        unsafe {
            std::env::set_var(crate::overlay::bridge::PARENT_PID_ENV, sentinel.to_string());
        }
        let blocked = is_own_process_id(sentinel);
        unsafe {
            std::env::remove_var(crate::overlay::bridge::PARENT_PID_ENV);
        }
        assert!(
            blocked,
            "parent Aries UI PID must always be blocked cross-process"
        );
    }

    #[test]
    fn parse_hwnd_id_accepts_pointer_hex_and_rejects_zero_or_garbage() {
        assert_eq!(parse_hwnd_id("0x1a2b"), Some(0x1a2b));
        assert_eq!(parse_hwnd_id("0x0000000000010204"), Some(0x10204));
        assert_eq!(parse_hwnd_id("42"), Some(42));
        assert_eq!(parse_hwnd_id("0x0"), None);
        assert_eq!(parse_hwnd_id("not-a-handle"), None);
    }

    #[test]
    fn windows_enumeration_produces_process_and_class_names_for_own_window() {
        use std::ptr::{null, null_mut};
        use windows_sys::{
            Win32::Foundation::HANDLE,
            Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SetPropW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_POPUP, WS_VISIBLE,
            },
            core::w,
        };

        struct TempWindow(HWND);
        impl Drop for TempWindow {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        DestroyWindow(self.0);
                    }
                }
            }
        }

        let create_window = |title: &str| -> TempWindow {
            let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    wide.as_ptr(),
                    WS_POPUP | WS_VISIBLE,
                    if title.is_empty() { -31_000 } else { -32_000 },
                    -32_000,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(
                !hwnd.is_null(),
                "CreateWindowExW failed: {}",
                std::io::Error::last_os_error()
            );
            TempWindow(hwnd)
        };

        let pid = std::process::id();
        let own_title = format!("* AriesFocusEnumTest-{pid}");
        let pill_title = format!("AriesFocusPillTest-{pid}");
        let own = create_window(&own_title);
        let untitled = create_window("");
        let second = create_window(&own_title);
        let pill = create_window(&pill_title);
        unsafe {
            assert_ne!(
                SetPropW(pill.0, PILL_PROPERTY, 1usize as HANDLE),
                0,
                "SetPropW failed: {}",
                std::io::Error::last_os_error()
            );
        }

        let candidates = enumerate_visible_windows().expect("EnumWindows should succeed");
        let own_id = format!("{:p}", own.0);
        let second_id = format!("{:p}", second.0);
        assert_ne!(own_id, second_id);
        assert!(
            candidates
                .iter()
                .any(|c| c.id == second_id && c.title == own_title)
        );
        let found = candidates
            .iter()
            .find(|c| c.id == own_id)
            .unwrap_or_else(|| {
                panic!("expected own test window {own_id} ({own_title}) in {candidates:?}")
            });
        let expected_exe = std::env::current_exe()
            .ok()
            .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .expect("current test executable should have a filename");
        assert_eq!(found.title, own_title);
        assert!(
            found
                .app
                .as_deref()
                .is_some_and(|app| app.eq_ignore_ascii_case(&expected_exe)),
            "expected executable basename {expected_exe:?}, got {:?}",
            found.app
        );
        assert_eq!(found.class.as_deref(), Some("Static"));
        assert!(window_title(untitled.0).is_empty());
        assert_eq!(
            app_coverage(outer_bounds(untitled.0).unwrap(), &[expected_exe]),
            AppCoverage::Excluded
        );

        let pill_id = format!("{:p}", pill.0);
        assert!(
            !candidates.iter().any(|c| c.id == pill_id),
            "PILL_PROPERTY window {pill_id} must be excluded from enumeration"
        );

        // Aries must refuse to act on its own real Win32 windows.
        assert!(is_own_window_id(&own_id));
        assert!(is_own_window_id(&pill_id));
        assert!(minimize_window(&own_id).is_err());
        assert!(close_window(&own_id).is_err());
        assert!(activate_hwnd(own.0 as usize, &own_id, &AtomicBool::new(false)).is_err());
    }
}
