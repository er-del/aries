//! Standalone click-through Win32 layered window rendering the tilted Aries cursor
//! (`overlay::aries_cursor`) during active automation. Excluded from screenshots via
//! `WDA_EXCLUDEFROMCAPTURE`, never takes focus, never blocks mouse clicks, and sleeps
//! cleanly at ~0% CPU whenever idle/paused/stopped.

#[cfg(windows)]
mod win32_impl {
    use std::{
        collections::VecDeque,
        ffi::c_void,
        ptr::null_mut,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    use tiny_skia::{Pixmap, PixmapPaint, Transform};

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
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, RegisterClassW,
                SW_HIDE, SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, ShowWindow,
                SystemParametersInfoW, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    };

    use crate::overlay::{
        aries_cursor::{
            TRAIL_MAX_WIDTH, TrailPoint, composite_action_highlight, composite_motion_trail,
            cursor_screen_origin, proximity_alpha, push_trail_point, render_aries_cursor,
            tick_trail,
        },
        hud_snapshot::{
            ActionHighlight, AriesCursorSnapshot, MAX_CURSOR_GLIDE_MS, action_highlight,
            aries_cursor_for_overlay, borrowing_real_mouse, cursor_glide_ms,
            cursor_motion_trails_enabled,
        },
    };

    const CLASS_NAME: &[u16] = &[
        b'A' as u16, b'r' as u16, b'i' as u16, b'e' as u16, b's' as u16, b'.' as u16,
        b'C' as u16, b'u' as u16, b'r' as u16, b's' as u16, b'o' as u16, b'r' as u16, 0,
    ];
    const WDA_EXCLUDEFROMCAPTURE_VAL: u32 = 0x11;
    const SPI_GETCLIENTAREAANIMATION_VAL: u32 = 0x1042;
    const CLICK_HOLD_MS: u64 = 200;
    const MAX_CANVAS_W: i32 = 1280;
    const MAX_CANVAS_H: i32 = 960;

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
                let mut last_drawn: Option<(AriesCursorSnapshot, Option<ActionHighlight>, usize, u8)> = None;
                let mut current_pos: Option<(f32, f32)> = None;
                let mut target_pos: Option<(i32, i32)> = None;
                let mut glide_start: Option<(f32, f32, Instant)> = None;
                let mut click_until: Option<Instant> = None;
                let mut trail: VecDeque<TrailPoint> = VecDeque::new();
                let dpi_scale = system_scale_factor();

                while !stop_bg.load(Ordering::Acquire) {
                    match aries_cursor_for_overlay() {
                        Some(raw_snap) => {
                            let now = Instant::now();
                            let animate = animations_enabled();
                            let glide_ms = if animate {
                                cursor_glide_ms().min(MAX_CURSOR_GLIDE_MS) as f32
                            } else {
                                0.0
                            };
                            let trails_on = animate && cursor_motion_trails_enabled();
                            if raw_snap.clicking {
                                click_until = Some(now + Duration::from_millis(CLICK_HOLD_MS));
                            }
                            let clicking = click_until.is_some_and(|until| now < until);
                            let dest = (raw_snap.x, raw_snap.y);
                            if target_pos != Some(dest) {
                                target_pos = Some(dest);
                                if let Some((cx, cy)) = current_pos
                                    && glide_ms > 0.0
                                    && ((dest.0 as f32 - cx).hypot(dest.1 as f32 - cy) > 2.0)
                                {
                                    glide_start = Some((cx, cy, now));
                                } else {
                                    current_pos = Some((dest.0 as f32, dest.1 as f32));
                                    glide_start = None;
                                }
                            }
                            let (draw_x, draw_y) = if let Some((sx, sy, t0)) = glide_start {
                                let t = (t0.elapsed().as_secs_f32() * 1000.0 / glide_ms.max(1.0))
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
                            if trails_on {
                                push_trail_point(&mut trail, draw_x as f32, draw_y as f32, now);
                                tick_trail(&mut trail, now);
                            } else {
                                trail.clear();
                            }
                            let hl = action_highlight();
                            let snap = AriesCursorSnapshot {
                                x: draw_x,
                                y: draw_y,
                                clicking,
                                typing: raw_snap.typing,
                                scale_factor: dpi_scale,
                            };
                            let mut real_pt = POINT::default();
                            let has_real_pt = GetCursorPos(&mut real_pt) != 0;
                            let opacity = if borrowing_real_mouse() {
                                0.0
                            } else if has_real_pt {
                                proximity_alpha((draw_x, draw_y), (real_pt.x, real_pt.y), false)
                            } else {
                                1.0
                            };
                            if opacity <= 0.01 {
                                if visible {
                                    ShowWindow(hwnd, SW_HIDE);
                                    visible = false;
                                }
                                thread::sleep(Duration::from_millis(16));
                                continue;
                            }
                            let alpha_byte = (opacity * 255.0).round().clamp(0.0, 255.0) as u8;
                            let draw_key = (snap, hl, trail.len(), alpha_byte);
                            if last_drawn != Some(draw_key)
                                && let Some(pix) = render_aries_cursor(snap)
                            {
                                let (ox, oy, csize) = cursor_screen_origin(snap);
                                let mut min_x = ox;
                                let mut min_y = oy;
                                let mut max_x = ox + csize as i32;
                                let mut max_y = oy + csize as i32;

                                // Include tapered ice-blue trail points in the layered window bounds.
                                if trails_on && trail.len() >= 2 {
                                    let tpad = ((TRAIL_MAX_WIDTH * dpi_scale) / 2.0).ceil() as i32 + 2;
                                    for p in &trail {
                                        min_x = min_x.min(p.x.floor() as i32 - tpad);
                                        min_y = min_y.min(p.y.floor() as i32 - tpad);
                                        max_x = max_x.max(p.x.ceil() as i32 + tpad);
                                        max_y = max_y.max(p.y.ceil() as i32 + tpad);
                                    }
                                }

                                // Include ActionHighlight box when it fits inside the fast DIB budget.
                                let draw_hl = hl.filter(|h| {
                                    let hpad = (4.0 * dpi_scale).ceil() as i32 + 2;
                                    let u_min_x = min_x.min(h.rect.x - hpad);
                                    let u_min_y = min_y.min(h.rect.y - hpad);
                                    let u_max_x = max_x.max(h.rect.x + h.rect.width as i32 + hpad);
                                    let u_max_y = max_y.max(h.rect.y + h.rect.height as i32 + hpad);
                                    if (u_max_x - u_min_x) <= MAX_CANVAS_W
                                        && (u_max_y - u_min_y) <= MAX_CANVAS_H
                                    {
                                        min_x = u_min_x;
                                        min_y = u_min_y;
                                        max_x = u_max_x;
                                        max_y = u_max_y;
                                        true
                                    } else {
                                        false
                                    }
                                });

                                let w = (max_x - min_x).clamp(1, MAX_CANVAS_W);
                                let h = (max_y - min_y).clamp(1, MAX_CANVAS_H);
                                let Some(mut canvas) = Pixmap::new(w as u32, h as u32) else {
                                    thread::sleep(Duration::from_millis(16));
                                    continue;
                                };
                                if let Some(active_hl) = draw_hl {
                                    composite_action_highlight(
                                        &mut canvas,
                                        min_x,
                                        min_y,
                                        active_hl,
                                        dpi_scale,
                                    );
                                }
                                if trails_on && trail.len() >= 2 {
                                    composite_motion_trail(
                                        &mut canvas,
                                        min_x,
                                        min_y,
                                        &trail,
                                        dpi_scale,
                                    );
                                }
                                canvas.draw_pixmap(
                                    ox - min_x,
                                    oy - min_y,
                                    pix.as_ref(),
                                    &PixmapPaint {
                                        opacity,
                                        ..Default::default()
                                    },
                                    Transform::identity(),
                                    None,
                                );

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
                                    for (src, dst) in canvas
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
                                    let dst_pt = POINT { x: min_x, y: min_y };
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
                                last_drawn = Some(draw_key);
                            } else if trails_on && !trail.is_empty() {
                                tick_trail(&mut trail, now);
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
                                trail.clear();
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
