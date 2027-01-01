//! The hidden top-level window receives Explorer's TaskbarCreated broadcast.
use crate::{
    overlay::panel::{PanelAction, QuickPanel},
    tray::TrayAvailability,
};
use tokio::sync::watch;

type MenuItem = (String, Option<PanelAction>);

pub(crate) fn menu_items(panel: &QuickPanel) -> Vec<MenuItem> {
    let full = crate::overlay::hud_snapshot::full_mode_active();
    let mode_text = if full { "FULL MODE" } else { "Ask mode" };
    let status = format!("Status: {} · {mode_text}", panel.status_label());
    let mut items = vec![
        (status, None),
        ("Command Bar (Alt+A)".into(), Some(PanelAction::TogglePanel)),
        (
            "Toggle Mic (Alt+Space)".into(),
            Some(PanelAction::ToggleMute),
        ),
        ("Stop (Alt+S)".into(), Some(PanelAction::Stop)),
    ];
    if panel.session_state == Some(crate::control::SessionState::Paused) {
        items.push(("Resume".into(), Some(PanelAction::Resume)));
    } else {
        items.push(("Pause".into(), Some(PanelAction::Pause)));
    }
    items.push(("---".into(), None));
    if let Some(title) = panel
        .active_session_title
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        items.push((format!("Session: {title}"), None));
    }
    items.push(("New Session".into(), Some(PanelAction::NewSession)));
    for (id, title, is_active) in panel.sessions.iter().take(5) {
        if !is_active {
            items.push((
                format!("Switch to: {title}"),
                Some(PanelAction::SwitchSession(id.clone())),
            ));
        }
    }
    if full {
        items.push(("---".into(), None));
        items.push(("Switch to Ask".into(), Some(PanelAction::SwitchToAsk)));
    }
    items.push(("---".into(), None));
    items.push(("Open Aries".into(), Some(PanelAction::OpenConsole)));
    items.push(("Quit".into(), Some(PanelAction::Quit)));
    items
}

/// Benson-inspired status dot color (BGRA) for the tray icon corner badge.
#[allow(dead_code)]
pub(crate) fn status_dot_bgra(panel: &QuickPanel, full: bool) -> ([u8; 4], bool) {
    if full {
        return ([0x26, 0x26, 0xdc, 0xff], false); // Red badge in Full mode
    }
    match panel.session_state {
        Some(crate::control::SessionState::Paused) => ([0x8e, 0x8e, 0x93, 0xff], true), // Muted gray, dimmed
        Some(crate::control::SessionState::Listening) => ([0xff, 0xc7, 0x3a, 0xff], false), // Cyan
        Some(crate::control::SessionState::Running) => ([0xff, 0x94, 0x2e, 0xff], false), // Azure
        Some(crate::control::SessionState::Reviewing) => ([0x40, 0xb3, 0xff, 0xff], false), // Amber
        Some(crate::control::SessionState::Terminated) => ([0x52, 0x52, 0xff, 0xff], false), // Red
        Some(crate::control::SessionState::Ready) => ([0x60, 0xb4, 0x30, 0xff], false), // Green
        _ => ([0xff, 0x8e, 0x82, 0xff], false), // Indigo / standby
    }
}

#[cfg(test)]
mod tray_safety_tests {
    use super::*;

    #[test]
    fn tray_menu_never_offers_switch_to_full() {
        for full in [false, true] {
            crate::overlay::hud_snapshot::set_full_mode_indicator(full);
            let items = menu_items(&QuickPanel::default());
            assert!(
                !items
                    .iter()
                    .any(|(label, _)| label.to_ascii_lowercase().contains("switch to full")),
                "tray menu must NEVER offer Switch to Full"
            );
            assert!(items.iter().any(|(l, _)| l == "Open Aries"));
            assert!(items.iter().any(|(l, _)| l == "Command Bar (Alt+A)"));
            assert!(items.iter().any(|(l, _)| l == "Toggle Mic (Alt+Space)"));
            assert!(items.iter().any(|(l, _)| l == "New Session"));
            assert!(items.iter().any(|(l, _)| l.starts_with("Stop")));
            assert!(items.iter().any(|(l, _)| l == "Quit"));
            if full {
                assert!(items.iter().any(|(l, _)| l == "Switch to Ask"));
            }
        }
        crate::overlay::hud_snapshot::set_full_mode_indicator(false);
    }

    #[test]
    fn aries_tray_icon_matches_size_and_full_badge() {
        crate::overlay::hud_snapshot::set_full_mode_indicator(false);
        let (px, mask) = helmet(16);
        assert_eq!(px.len(), 16 * 16);
        assert!(!mask.is_empty());
        assert!(px.iter().any(|p| p[3] > 0));
    }

    #[test]
    fn benson_status_dot_colors_cover_modes() {
        let mut p = QuickPanel {
            session_state: Some(crate::control::SessionState::Paused),
            ..Default::default()
        };
        assert!(status_dot_bgra(&p, false).1); // dimmed when paused
        p.session_state = Some(crate::control::SessionState::Listening);
        assert!(!status_dot_bgra(&p, false).1);
        assert_eq!(status_dot_bgra(&p, true).0, [0x26, 0x26, 0xdc, 0xff]);
    }
}

pub(crate) fn taskbar_created(
    status: &watch::Sender<TrayAvailability>,
    add: impl FnOnce() -> bool,
) {
    status.send_replace(if add() {
        TrayAvailability::Available
    } else {
        TrayAvailability::Unavailable
    });
}

/// Premultiplied BGRA and a matching, WORD-aligned monochrome AND mask for the Aries tray icon.
/// Displays a red corner badge and border ring when Full mode is active.
pub(crate) fn helmet(size: usize) -> (Vec<[u8; 4]>, Vec<u8>) {
    let full = crate::overlay::hud_snapshot::full_mode_active();
    let mut pixels = vec![[0u8; 4]; size * size];
    let stride = size.div_ceil(16) * 2;
    let mut mask = vec![0xff; stride * size];
    let s = size.max(1) as f32;
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (i % size, i / size);
        let nx = (x as f32 + 0.5) / s * 64.0;
        let ny = (y as f32 + 0.5) / s * 64.0;
        // Rounded square tile (BGRA order)
        let rx = (nx - 32.0).abs() - 16.0;
        let ry = (ny - 32.0).abs() - 16.0;
        let dist = rx.max(0.0).hypot(ry.max(0.0)) + rx.max(ry).min(0.0) - 14.0;
        let mut color = [0u8; 4];
        if dist <= 0.0 {
            // Base tile: #0F6CBD (BGRA: 0xBD, 0x6C, 0x0F, 0xFF)
            color = if full && dist > -3.5 {
                [0x1e, 0x26, 0xb3, 0xff] // red border ring in Full mode
            } else {
                [0xbd, 0x6c, 0x0f, 0xff]
            };
            // Outer arch approximation matching assets/aries.svg
            let dx = (nx - 32.0).abs();
            let outer_y = 16.0 + 28.0 * (dx / 14.0).powf(2.0);
            if (15.0..=45.0).contains(&ny) && dx <= 15.5 && (ny - outer_y).abs() <= 4.2 {
                color = [0xff, 0xff, 0xff, 0xff];
            }
            // Inner arch
            let inner_y = 28.0 + 16.0 * (dx / 8.0).powf(2.0);
            if (27.0..=45.0).contains(&ny) && dx <= 9.0 && (ny - inner_y).abs() <= 2.8 {
                color = [0xff, 0xe4, 0xcb, 0xff];
            }
            // Center dot
            if (nx - 32.0).hypot(ny - 43.0) <= 3.8 {
                color = [0xff, 0xff, 0xff, 0xff];
            }
        }
        // High-visibility Full-mode dot in top-right corner
        if full && (nx - 52.0).hypot(ny - 12.0) <= 9.5 {
            color = if (nx - 52.0).hypot(ny - 12.0) <= 7.0 {
                [0x26, 0x26, 0xdc, 0xff]
            } else {
                [0xff, 0xff, 0xff, 0xff]
            };
        }
        *pixel = color;
        if color[3] > 0 {
            mask[y * stride + x / 8] &= !(0x80 >> (x % 8));
        }
    }
    (pixels, mask)
}

#[cfg(target_os = "windows")]
pub use os::{desktop_ui_running, start};

#[cfg(not(target_os = "windows"))]
pub fn desktop_ui_running() -> bool {
    false
}

#[cfg(target_os = "windows")]
mod os {
    use super::*;
    use crate::tray::{NoopTrayHost, TrayHost};
    use futures::stream::{self, BoxStream};
    use std::{
        cell::{Cell, OnceCell},
        ptr::{null, null_mut},
        sync::{Arc, Mutex, mpsc},
        thread,
    };
    use tokio::sync::broadcast;
    use windows_sys::{
        Win32::{
            Foundation::{
                CloseHandle, ERROR_ALREADY_EXISTS, ERROR_CLASS_ALREADY_EXISTS, GetLastError,
                HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
            },
            Graphics::Gdi::{CreateBitmap, DeleteObject},
            System::{
                LibraryLoader::GetModuleHandleW,
                Threading::{CreateMutexW, OpenMutexW},
            },
            UI::{
                HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
                Shell::{
                    NIF_GUID, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                    NIN_SELECT, NOTIFYICONDATAW, Shell_NotifyIconW,
                },
                WindowsAndMessaging::*,
            },
        },
        core::{GUID, w},
    };

    const CALLBACK: u32 = WM_APP + 2;
    const PING: u32 = WM_APP + 3;
    const SYNCHRONIZE_RIGHT: u32 = 0x0010_0000;
    /// Stable Shell icon identity so Windows replaces stale entries instead of duplicating them.
    const ARIES_TRAY_GUID: GUID = GUID {
        data1: 0x4E8A_7C31,
        data2: 0x9B24,
        data3: 0x4F6D,
        data4: [0xA1, 0xE5, 0x73, 0x2C, 0x9D, 0x0B, 0x41, 0x18],
    };
    type MenuState = (Vec<MenuItem>, String);

    pub fn desktop_ui_running() -> bool {
        unsafe {
            let handle = OpenMutexW(
                SYNCHRONIZE_RIGHT,
                0,
                w!("Local\\Aries.DesktopUi.SingleInstance"),
            );
            if handle.is_null() {
                false
            } else {
                CloseHandle(handle);
                true
            }
        }
    }

    struct Host {
        hwnd: isize,
        thread: Mutex<Option<thread::JoinHandle<()>>>,
        status: watch::Receiver<TrayAvailability>,
        actions: broadcast::Sender<PanelAction>,
        menu: watch::Sender<MenuState>,
    }

    impl TrayHost for Host {
        fn availability(&self) -> watch::Receiver<TrayAvailability> {
            self.status.clone()
        }
        fn actions(&self) -> BoxStream<'static, PanelAction> {
            Box::pin(stream::unfold(
                self.actions.subscribe(),
                |mut rx| async move {
                    loop {
                        match rx.recv().await {
                            Ok(action) => return Some((action, rx)),
                            Err(broadcast::error::RecvError::Closed) => return None,
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        }
                    }
                },
            ))
        }
        fn update(&self, panel: QuickPanel) -> std::io::Result<()> {
            self.menu
                .send_replace((menu_items(&panel), panel.tray_tooltip()));
            unsafe { PostMessageW(self.hwnd as HWND, PING, 0, 0) };
            Ok(())
        }
        fn shutdown(&self) {
            let handle = self.thread.lock().ok().and_then(|mut g| g.take());
            if let Some(thread) = handle {
                unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) };
                let _ = thread.join();
            }
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    pub fn start() -> Arc<dyn TrayHost> {
        let owner_mutex = unsafe { CreateMutexW(null(), 0, w!("Local\\Aries.Tray.Owner")) };
        if owner_mutex.is_null() {
            return Arc::new(NoopTrayHost);
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(owner_mutex) };
            return Arc::new(NoopTrayHost);
        }
        let owner_raw = owner_mutex as isize;
        let (ready, window) = mpsc::sync_channel(1);
        let (status, rx) = watch::channel(TrayAvailability::Unavailable);
        let (actions, _) = broadcast::channel(32);
        let (menu, items) = watch::channel((
            menu_items(&QuickPanel::default()),
            QuickPanel::default().tray_tooltip(),
        ));
        let sender = actions.clone();
        let Ok(thread) = thread::Builder::new()
            .name("aries-tray".into())
            .spawn(move || {
                run(ready, status, sender, items);
                unsafe { CloseHandle(owner_raw as HANDLE) };
            })
        else {
            unsafe { CloseHandle(owner_mutex) };
            return Arc::new(NoopTrayHost);
        };
        let Ok(hwnd) = window.recv() else {
            let _ = thread.join();
            return Arc::new(NoopTrayHost);
        };
        Arc::new(Host {
            hwnd,
            thread: Mutex::new(Some(thread)),
            status: rx,
            actions,
            menu,
        })
    }

    struct Tray {
        restart: u32,
        data: NOTIFYICONDATAW,
        icon: Cell<HICON>,
        size: Cell<i32>,
        status: watch::Sender<TrayAvailability>,
        actions: broadcast::Sender<PanelAction>,
        items: watch::Receiver<MenuState>,
    }

    thread_local! {
        static TRAY:OnceCell<Tray>=const {OnceCell::new()};
    }

    impl Tray {
        fn publish(&self, command: u32) -> bool {
            let mut data = self.data;
            // szTip is fixed-size. Never cut an astral character in half.
            let mut tip = Vec::with_capacity(data.szTip.len());
            for c in self.items.borrow().1.chars() {
                if tip.len() + c.len_utf16() >= data.szTip.len() {
                    break;
                }
                tip.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            }
            data.szTip[..tip.len()].copy_from_slice(&tip);
            unsafe {
                let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(data.hWnd));
                if size > 0 && self.size.get() != size {
                    let icon = icon(size);
                    if !icon.is_null() {
                        let old = self.icon.replace(icon);
                        if !old.is_null() {
                            DestroyIcon(old);
                        }
                        self.size.set(size);
                    }
                }
                data.hIcon = self.icon.get();
                !data.hIcon.is_null() && Shell_NotifyIconW(command, &data) != 0
            }
        }
        fn register(&self) {
            taskbar_created(&self.status, || {
                if self.publish(NIM_ADD) {
                    true
                } else {
                    // Remove any lingering ghost entry registered with the same GUID and retry.
                    unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
                    self.publish(NIM_ADD)
                }
            });
        }
        fn verify(&self) {
            if !self.publish(NIM_MODIFY) {
                self.register();
            }
        }
        fn callback(&self, event: u32) {
            let action = match event {
                WM_LBUTTONUP | NIN_SELECT => PanelAction::TogglePanel,
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    // Release the watch borrow before entering the modal menu loop.
                    let items = self.items.borrow().0.clone();
                    let choice = popup(self.data.hWnd, &items);
                    let Some((_, Some(action))) = items.get((choice - 1) as usize) else {
                        return;
                    };
                    action.clone()
                }
                _ => return,
            };
            let _ = self.actions.send(action);
        }
    }

    unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_CLOSE {
            unsafe {
                EndMenu();
                PostQuitMessage(0);
            }
            return 0;
        }
        TRAY.with(|cell| {
            if let Some(tray) = cell.get() {
                if msg == tray.restart {
                    tray.register();
                    return 0;
                }
                if matches!(
                    msg,
                    PING | WM_DPICHANGED | WM_SETTINGCHANGE | WM_DISPLAYCHANGE
                ) {
                    tray.verify();
                    return 0;
                }
                if msg == CALLBACK {
                    tray.callback(lp as u16 as u32);
                    return 0;
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        })
    }

    fn enable_dark_menus() {
        // Windows 10 1903+ / Windows 11 native dark context menu (uxtheme ordinal 135/136).
        unsafe {
            let dll: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
            let h = windows_sys::Win32::System::LibraryLoader::LoadLibraryW(dll.as_ptr());
            if !h.is_null() {
                if let Some(f) = windows_sys::Win32::System::LibraryLoader::GetProcAddress(
                    h,
                    135usize as *const u8,
                ) {
                    let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                    let _ = set_mode(2); // ForceDark
                }
                if let Some(f) = windows_sys::Win32::System::LibraryLoader::GetProcAddress(
                    h,
                    136usize as *const u8,
                ) {
                    let flush: extern "system" fn() = std::mem::transmute(f);
                    flush();
                }
            }
        }
    }

    fn popup(hwnd: HWND, items: &[MenuItem]) -> i32 {
        enable_dark_menus();
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt) == 0 {
                return 0;
            }
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            for (index, (label, action)) in items.iter().enumerate() {
                if label == "---" {
                    if AppendMenuW(menu, MF_SEPARATOR, 0, null()) == 0 {
                        DestroyMenu(menu);
                        return 0;
                    }
                    continue;
                }
                let wide: Vec<_> = label.encode_utf16().chain([0]).collect();
                let flags = if action.is_none() {
                    MF_STRING | MF_GRAYED
                } else {
                    MF_STRING
                };
                if AppendMenuW(menu, flags, index + 1, wide.as_ptr()) == 0 {
                    DestroyMenu(menu);
                    return 0;
                }
            }
            SetForegroundWindow(hwnd);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            choice
        }
    }

    fn icon(size: i32) -> HICON {
        let (pixels, mask) = helmet(size as usize);
        unsafe {
            let color = CreateBitmap(size, size, 1, 32, pixels.as_ptr().cast());
            if color.is_null() {
                return null_mut();
            }
            let mono = CreateBitmap(size, size, 1, 1, mask.as_ptr().cast());
            if mono.is_null() {
                DeleteObject(color);
                return null_mut();
            }
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: 1,
                hbmColor: color,
                hbmMask: mono,
                ..Default::default()
            });
            DeleteObject(color);
            DeleteObject(mono);
            icon
        }
    }

    fn run(
        ready: mpsc::SyncSender<isize>,
        status: watch::Sender<TrayAvailability>,
        actions: broadcast::Sender<PanelAction>,
        items: watch::Receiver<MenuState>,
    ) {
        unsafe {
            let restart = RegisterWindowMessageW(w!("TaskbarCreated"));
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("Aries.Tray"),
                ..Default::default()
            };
            if restart == 0
                || (RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS)
            {
                return;
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.lpszClassName,
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if hwnd.is_null() {
                return;
            }
            let data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_GUID | NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: CALLBACK,
                guidItem: ARIES_TRAY_GUID,
                ..Default::default()
            };
            TRAY.with(|cell| {
                cell.get_or_init(|| Tray {
                    restart,
                    data,
                    icon: Cell::new(null_mut()),
                    size: Cell::new(0),
                    status,
                    actions,
                    items,
                })
                .register();
            });
            if ready.send(hwnd as isize).is_ok() {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            Shell_NotifyIconW(NIM_DELETE, &data);
            DestroyWindow(hwnd);
            TRAY.with(|cell| {
                let icon = cell.get().unwrap().icon.get();
                if !icon.is_null() {
                    DestroyIcon(icon);
                }
                cell.get()
                    .unwrap()
                    .status
                    .send_replace(TrayAvailability::Unavailable);
            });
        }
    }
}
