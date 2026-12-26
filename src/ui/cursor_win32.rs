//! Standalone click-through Win32 layered window rendering the tilted Aries cursor
//! (`overlay::aries_cursor`) during active automation. Excluded from screenshots via
//! `WDA_EXCLUDEFROMCAPTURE`, never takes focus, never blocks mouse clicks, and sleeps
//! cleanly at ~0% CPU whenever idle/paused/stopped.

#[cfg(windows)]
mod win32_impl {
    use std::{
        ffi::c_void,
        ptr::null_mut,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    use windows_sys::Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            GetDC, HGDIOBJ, ReleaseDC, SelectObject,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForSystem,
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SW_HIDE,
                SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, ShowWindow, SystemParametersInfoW,
                ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    };

    use crate::overlay::{
        aries_cursor::{cursor_screen_origin, render_aries_cursor},
        hud_snapshot::{AriesCursorSnapshot, aries_cursor},
    };

    const CLASS_NAME: &[u16] = &[
        b'A' as u16, b'r' as u16, b'i' as u16, b'e' as u16, b's' as u16, b'.' as u16,
        b'C' as u16, b'u' as u16, b'r' as u16, b's' as u16, b'o' as u16, b'r' as u16, 0,
    ];
    const WDA_EXCLUDEFROMCAPTURE_VAL: u32 = 0x11;
    const SPI_GETCLIENTAREAANIMATION_VAL: u32 = 0x1042;
    const GLIDE_DURATION_MS: f32 = 120.0;
    const CLICK_HOLD_MS: u64 = 200;

    fn system_scale_factor() -> f32 {
        let dpi = unsafe { GetDpiForSystem() };
        if dpi > 0 {
            (dpi as f32 / 96.0).max(1.0)
        } else {
            1.0
        }
    }

    fn animations_enabled() -> bool {
        let mut enabled: i32 = 1;
        unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION_VAL,
                0,
                &mut enabled as *mut _ as *mut c_void,
                0,
            );
        }
        enabled != 0
    }

    pub struct CursorOverlayHandle {
        stop: Arc<AtomicBool>,
    }

    impl CursorOverlayHandle {
        pub fn quit(&self) {
            self.stop.store(true, Ordering::Release);
        }
    }

    impl Drop for CursorOverlayHandle {
        fn drop(&mut self) {
            self.quit();
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    pub fn spawn_cursor_overlay() -> CursorOverlayHandle {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let _ = thread::Builder::new()
            .name("aries-cursor-overlay".into())
            .spawn(move || unsafe {
                let hinst = GetModuleHandleW(null_mut());
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: hinst,
                    lpszClassName: CLASS_NAME.as_ptr(),
                    ..Default::default()
                };
                if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    return;
                }
                let hwnd = CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE,
                    CLASS_NAME.as_ptr(),
                    CLASS_NAME.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    hinst,
                    null_mut(),
                );
                if hwnd.is_null() {
                    return;
                }
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE_VAL);

                let mut visible = false;
                let mut last_drawn: Option<AriesCursorSnapshot> = None;
                let mut current_pos: Option<(f32, f32)> = None;
                let mut target_pos: Option<(i32, i32)> = None;
                let mut glide_start: Option<(f32, f32, Instant)> = None;
                let mut click_until: Option<Instant> = None;
                let dpi_scale = system_scale_factor();

                while !stop_bg.load(Ordering::Acquire) {
                    match aries_cursor() {
                        Some(raw_snap) => {
                            let now = Instant::now();
                            let animate = animations_enabled();
                            if raw_snap.clicking {
                                click_until = Some(now + Duration::from_millis(CLICK_HOLD_MS));
                            }
                            let clicking = click_until.is_some_and(|until| now < until);
                            let dest = (raw_snap.x, raw_snap.y);
                            if target_pos != Some(dest) {
                                target_pos = Some(dest);
                                if let Some((cx, cy)) = current_pos
                                    && animate
                                    && ((dest.0 as f32 - cx).hypot(dest.1 as f32 - cy) > 2.0)
                                {
                                    glide_start = Some((cx, cy, now));
                                } else {
                                    current_pos = Some((dest.0 as f32, dest.1 as f32));
                                    glide_start = None;
                                }
                            }
                            let (draw_x, draw_y) = if let Some((sx, sy, t0)) = glide_start {
                                let t = (t0.elapsed().as_secs_f32() * 1000.0 / GLIDE_DURATION_MS)
                                    .clamp(0.0, 1.0);
                                // Cubic ease-out for lively, instant-feeling arrival.
                                let e = 1.0 - (1.0 - t).powi(3);
                                let cx = sx + (dest.0 as f32 - sx) * e;
                                let cy = sy + (dest.1 as f32 - sy) * e;
                                current_pos = Some((cx, cy));
                                if t >= 1.0 {
                                    glide_start = None;
                                }
                                (cx.round() as i32, cy.round() as i32)
                            } else {
                                (dest.0, dest.1)
                            };
                            let snap = AriesCursorSnapshot {
                                x: draw_x,
                                y: draw_y,
                                clicking,
                                typing: raw_snap.typing,
                                scale_factor: dpi_scale,
                            };
                            if last_drawn != Some(snap)
                                && let Some(pix) = render_aries_cursor(snap)
                            {
                                let (ox, oy, _) = cursor_screen_origin(snap);
                                let w = pix.width() as i32;
                                let h = pix.height() as i32;
                                let screen_dc = GetDC(null_mut());
                                let mem_dc = CreateCompatibleDC(screen_dc);
                                let bi = BITMAPINFO {
                                    bmiHeader: BITMAPINFOHEADER {
                                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                        biWidth: w,
                                        biHeight: -h,
                                        biPlanes: 1,
                                        biBitCount: 32,
                                        biCompression: BI_RGB,
                                        biSizeImage: (w * h * 4) as u32,
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                };
                                let mut bits: *mut c_void = null_mut();
                                let dib = CreateDIBSection(
                                    screen_dc,
                                    &bi,
                                    DIB_RGB_COLORS,
                                    &mut bits,
                                    null_mut(),
                                    0,
                                );
                                if !dib.is_null() && !bits.is_null() {
                                    let out = std::slice::from_raw_parts_mut(
                                        bits as *mut u8,
                                        (w * h * 4) as usize,
                                    );
                                    for (src, dst) in pix
                                        .data()
                                        .as_chunks::<4>()
                                        .0
                                        .iter()
                                        .zip(out.as_chunks_mut::<4>().0.iter_mut())
                                    {
                                        dst[0] = src[2];
                                        dst[1] = src[1];
                                        dst[2] = src[0];
                                        dst[3] = src[3];
                                    }
                                    let old: HGDIOBJ = SelectObject(mem_dc, dib as HGDIOBJ);
                                    let dst_pt = POINT { x: ox, y: oy };
                                    let src_pt = POINT { x: 0, y: 0 };
                                    let size = SIZE { cx: w, cy: h };
                                    let blend = BLENDFUNCTION {
                                        BlendOp: AC_SRC_OVER as u8,
                                        BlendFlags: 0,
                                        SourceConstantAlpha: 255,
                                        AlphaFormat: AC_SRC_ALPHA as u8,
                                    };
                                    UpdateLayeredWindow(
                                        hwnd,
                                        screen_dc,
                                        &dst_pt,
                                        &size,
                                        mem_dc,
                                        &src_pt,
                                        0,
                                        &blend,
                                        ULW_ALPHA,
                                    );
                                    SelectObject(mem_dc, old);
                                    DeleteObject(dib as HGDIOBJ);
                                }
                                DeleteDC(mem_dc);
                                ReleaseDC(null_mut(), screen_dc);
                                if !visible {
                                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                                    visible = true;
                                }
                                last_drawn = Some(snap);
                            }
                            thread::sleep(Duration::from_millis(16));
                        }
                        None => {
                            if visible {
                                ShowWindow(hwnd, SW_HIDE);
                                visible = false;
                                last_drawn = None;
                                current_pos = None;
                                target_pos = None;
                                glide_start = None;
                                click_until = None;
                            }
                            thread::sleep(Duration::from_millis(60));
                        }
                    }
                }
                DestroyWindow(hwnd);
            });
        CursorOverlayHandle { stop }
    }
}

#[cfg(windows)]
pub use win32_impl::{CursorOverlayHandle, spawn_cursor_overlay};

#[cfg(not(windows))]
pub struct CursorOverlayHandle;
#[cfg(not(windows))]
impl CursorOverlayHandle {
    pub fn quit(&self) {}
}
#[cfg(not(windows))]
pub fn spawn_cursor_overlay() -> CursorOverlayHandle {
    CursorOverlayHandle
}
