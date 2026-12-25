//! True frameless, per-pixel transparent, always-on-top Win32 floating surface
//! for the Aries Orb / Pill / Panel (`WS_POPUP | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`).
//!
//! Uses `tiny_skia` + `cosmic_text` rendered into a premultiplied BGRA DIB and
//! presented via `UpdateLayeredWindow(ULW_ALPHA)` so:
//! - There is ZERO title bar, ZERO `— □ ×` buttons, and ZERO rectangle around rounded shapes.
//! - Rounded corners and soft ambient glow halos alpha-blend cleanly onto the real Windows desktop.
//! - Excluded from screen capture via `WDA_EXCLUDEFROMCAPTURE` so Aries never targets itself.
//! - Hovering the Orb morphs into the Pill WITHOUT stealing keyboard focus.
//! - `Ctrl+Alt+Space` opens the centered Pill with keyboard focus & blinking caret inside the input.
//! - Dragging the Orb persists `(orb_x, orb_y)` back to `ui_state.json`.
//! - Panel shows real recents only (zero fake data) and NEVER offers `Switch to Full`.

#[cfg(windows)]
mod win32_impl {
    use std::{
        cell::RefCell,
        ffi::c_void,
        ptr::{null, null_mut},
        sync::mpsc::{self, Sender},
        thread,
    };

    use cosmic_text::{Align, Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache, Weight};
    use tiny_skia::{
        FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
        Pixmap, Point, SpreadMode, Stroke, Transform,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            GetDC, HGDIOBJ, ReleaseDC, SelectObject,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::GetCurrentThreadId,
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                GetFocus, GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
                VK_BACK, VK_CONTROL, VK_DELETE, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN,
                VK_RIGHT,
            },
            WindowsAndMessaging::*,
        },
    };

    use crate::ui::{SurfaceForm, SurfaceState};

    const CLASS_NAME: &[u16] = &[
        b'A' as u16, b'r' as u16, b'i' as u16, b'e' as u16, b's' as u16, b'.' as u16,
        b'C' as u16, b'o' as u16, b'm' as u16, b'm' as u16, b'a' as u16, b'n' as u16,
        b'd' as u16, b'S' as u16, b'u' as u16, b'r' as u16, b'f' as u16, b'a' as u16,
        b'c' as u16, b'e' as u16, 0,
    ];
    const WM_APP_CMD: u32 = WM_APP + 41;
    const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
    const TIMER_CARET: usize = 1;
    const TIMER_LEAVE_COLLAPSE: usize = 2;
    const TIMER_HOVER_EXPAND: usize = 3;
    const WDA_EXCLUDEFROMCAPTURE_VAL: u32 = 0x11;
    const CF_UNICODETEXT_VAL: u32 = 13;

    #[derive(Clone, Debug)]
    pub struct SurfaceRecent {
        pub title: String,
        pub meta: String,
        pub zero_calls: bool,
    }

    #[derive(Clone, Debug)]
    pub enum SurfaceEvent {
        Submit { text: String, target_hwnd: Option<isize>, target_title: String },
        Stop,
        Resume,
        SwitchToAsk,
        ToggleDark(bool),
        OrbMoved { x: i32, y: i32 },
    }

    #[derive(Clone, Debug)]
    enum SurfaceCmd {
        OpenFromHotkey { target_hwnd: Option<isize>, target_title: String },
        CollapseToOrb,
        SetStatus {
            state: SurfaceState,
            title: String,
            detail: String,
        },
        SetModel { label: String, is_local: bool },
        SetDark(bool),
        SetFull(bool),
        SetRecents(Vec<SurfaceRecent>),
        Quit,
    }

    #[derive(Clone)]
    pub struct SurfaceHandle {
        hwnd: isize,
        tx: Sender<SurfaceCmd>,
    }

    impl SurfaceHandle {
        pub fn open_from_hotkey(&self, target_hwnd: Option<isize>, target_title: String) {
            let _ = self.tx.send(SurfaceCmd::OpenFromHotkey {
                target_hwnd,
                target_title,
            });
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_status(&self, state: SurfaceState, title: impl Into<String>, detail: impl Into<String>) {
            let _ = self.tx.send(SurfaceCmd::SetStatus {
                state,
                title: title.into(),
                detail: detail.into(),
            });
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_model(&self, label: impl Into<String>, is_local: bool) {
            let _ = self.tx.send(SurfaceCmd::SetModel {
                label: label.into(),
                is_local,
            });
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_dark(&self, dark: bool) {
            let _ = self.tx.send(SurfaceCmd::SetDark(dark));
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_full(&self, full: bool) {
            let _ = self.tx.send(SurfaceCmd::SetFull(full));
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_recents(&self, recents: Vec<SurfaceRecent>) {
            let _ = self.tx.send(SurfaceCmd::SetRecents(recents));
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        #[allow(dead_code)]
        pub fn collapse_to_orb(&self) {
            let _ = self.tx.send(SurfaceCmd::CollapseToOrb);
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn quit(&self) {
            let _ = self.tx.send(SurfaceCmd::Quit);
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
    }

    pub struct SurfaceInit {
        pub dark: bool,
        pub full_mode: bool,
        pub model_label: String,
        pub model_is_local: bool,
        pub orb_x: Option<i32>,
        pub orb_y: Option<i32>,
        pub recents: Vec<SurfaceRecent>,
    }

    #[derive(Clone, Copy)]
    struct BoxF {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    }
    impl BoxF {
        fn contains(&self, px: f32, py: f32) -> bool {
            px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
        }
    }

    struct SurfaceStateInner {
        hwnd: HWND,
        rx: mpsc::Receiver<SurfaceCmd>,
        events: Sender<SurfaceEvent>,
        fonts: FontSystem,
        swash: SwashCache,

        form: SurfaceForm,
        state: SurfaceState,
        dark: bool,
        full_mode: bool,
        model_label: String,
        model_is_local: bool,
        text: String,
        caret: usize,
        caret_visible: bool,
        focused: bool,
        pinned_open: bool,
        status_title: String,
        status_detail: String,
        target_hwnd: Option<isize>,
        target_title: String,
        recents: Vec<SurfaceRecent>,

        orb_pos: (i32, i32),
        dragging_orb: bool,
        drag_moved: bool,
        drag_start_cursor: (i32, i32),
        drag_start_win: (i32, i32),
        tracking_leave: bool,
        high_surrogate: Option<u16>,

        // Hit rects in logical px (populated during layout/render so clicks match pixels 1:1)
        hit_expand: Option<BoxF>,
        hit_stop: Option<BoxF>,
        hit_resume: Option<BoxF>,
        hit_theme: Option<BoxF>,
        hit_ask: Option<BoxF>,
        hit_input: Option<BoxF>,
        hit_recents: Vec<(BoxF, String)>,
        last_win_size: (i32, i32),
    }

    thread_local! {
        static SURFACE: RefCell<Option<SurfaceStateInner>> = const { RefCell::new(None) };
    }

    /// Borrow surface state safely using `take()` so synchronous Win32 callbacks
    /// (`WM_KILLFOCUS`, `WM_SIZE`, `WM_WINDOWPOSCHANGED`) can NEVER cause a `RefCell`
    /// `BorrowMutError` panic across the `extern "system"` window procedure boundary.
    fn with_state<R>(f: impl FnOnce(&mut SurfaceStateInner) -> R) -> Option<R> {
        let mut taken = SURFACE.with(|slot| slot.try_borrow_mut().ok()?.take())?;
        let res = f(&mut taken);
        SURFACE.with(|slot| {
            if let Ok(mut s) = slot.try_borrow_mut() {
                *s = Some(taken);
            }
        });
        Some(res)
    }

    fn dump_pixmap_if_requested(pix: &Pixmap, tag: &str) {
        let Some(dir) = std::env::var_os("ARIES_UI_DUMP_DIR") else {
            return;
        };
        let path = std::path::PathBuf::from(dir).join(format!("surface_{tag}.png"));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Un-premultiply RGBA for standard PNG viewing
        let mut raw = Vec::with_capacity(pix.data().len());
        for px in pix.data().as_chunks::<4>().0 {
            let a = px[3];
            if a == 0 {
                raw.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let af = a as f32 / 255.0;
                raw.push((px[0] as f32 / af).round().clamp(0.0, 255.0) as u8);
                raw.push((px[1] as f32 / af).round().clamp(0.0, 255.0) as u8);
                raw.push((px[2] as f32 / af).round().clamp(0.0, 255.0) as u8);
                raw.push(a);
            }
        }
        if let Some(img) = image::RgbaImage::from_raw(pix.width(), pix.height(), raw) {
            let _ = img.save(path);
        }
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn SetCapture(hwnd: HWND) -> HWND;
        fn ReleaseCapture() -> i32;
    }

    fn scale_for(hwnd: HWND) -> f32 {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
    }

    fn work_area() -> RECT {
        let mut r = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as *mut c_void, 0);
        }
        r
    }

    fn default_orb_pos() -> (i32, i32) {
        let wa = work_area();
        (wa.right - 96, wa.top + 96)
    }

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(r, g, b, a)
    }

    fn rounded_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let k = r * 0.552_284_8;
        let mut pb = PathBuilder::new();
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        pb.line_to(x + w, y + h - r);
        pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
        pb.line_to(x + r, y + h);
        pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        pb.close();
        pb.finish()
    }

    /// Crisp vector Aries logo matching `assets/aries.svg` silhouette.
    fn draw_aries_logo(pix: &mut Pixmap, x: f32, y: f32, size: f32, with_tile: bool) {
        let s = size / 64.0;
        if with_tile && let Some(tile) = rounded_path(x, y, size, size, 15.0 * s) {
            let mut p = Paint::default();
            p.set_color(rgba(0x0f, 0x6c, 0xbd, 0xff));
            p.anti_alias = true;
            pix.fill_path(&tile, &p, FillRule::Winding, Transform::identity(), None);
        }
        // Outer parabolic arch
        let mut outer = PathBuilder::new();
        outer.move_to(x + 17.5 * s, y + 46.0 * s);
        outer.quad_to(x + 32.0 * s, y + 2.0 * s, x + 46.5 * s, y + 46.0 * s);
        if let Some(path) = outer.finish() {
            let mut p = Paint::default();
            p.set_color(rgba(0xff, 0xff, 0xff, 0xff));
            p.anti_alias = true;
            let st = Stroke {
                width: 6.2 * s,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            pix.stroke_path(&path, &p, &st, Transform::identity(), None);
        }
        // Inner arch
        let mut inner = PathBuilder::new();
        inner.move_to(x + 24.5 * s, y + 45.0 * s);
        inner.quad_to(x + 32.0 * s, y + 20.0 * s, x + 39.5 * s, y + 45.0 * s);
        if let Some(path) = inner.finish() {
            let mut p = Paint::default();
            p.set_color(rgba(0xff, 0xff, 0xff, 0xd8));
            p.anti_alias = true;
            let st = Stroke {
                width: 3.6 * s,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            pix.stroke_path(&path, &p, &st, Transform::identity(), None);
        }
        // Center anchor dot
        let mut dot = PathBuilder::new();
        dot.push_circle(x + 32.0 * s, y + 44.5 * s, 3.3 * s);
        if let Some(path) = dot.finish() {
            let mut p = Paint::default();
            p.set_color(rgba(0xff, 0xff, 0xff, 0xff));
            p.anti_alias = true;
            pix.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }
    }

    fn blend_pixel(pix: &mut Pixmap, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
        if x < 0 || y < 0 || a == 0 {
            return;
        }
        let w = pix.width() as i32;
        let h = pix.height() as i32;
        if x >= w || y >= h {
            return;
        }
        let idx = ((y * w + x) * 4) as usize;
        let dst = pix.data_mut();
        let sa = a as f32 / 255.0;
        let inv = 1.0 - sa;
        let sr = r as f32 * sa;
        let sg = g as f32 * sa;
        let sb = b as f32 * sa;
        dst[idx] = (sr + dst[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        dst[idx + 1] = (sg + dst[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        dst[idx + 2] = (sb + dst[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        dst[idx + 3] = (a as f32 + dst[idx + 3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        pix: &mut Pixmap,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        text: &str,
        x: f32,
        y: f32,
        max_w: f32,
        font_px: f32,
        weight: Weight,
        color: Color,
    ) -> f32 {
        if text.is_empty() || max_w <= 2.0 {
            return 0.0;
        }
        let line_h = font_px * 1.32;
        let mut buf = Buffer::new_empty(Metrics::new(font_px, line_h));
        buf.set_size(Some(max_w), Some(line_h * 2.2));
        buf.set_text(
            text,
            &Attrs::new().family(cosmic_text::Family::SansSerif).weight(weight),
            Shaping::Advanced,
            Some(Align::Left),
        );
        buf.shape_until_scroll(fonts, false);
        let mut width_used = 0.0f32;
        for run in buf.layout_runs() {
            width_used = width_used.max(run.line_w);
        }
        let ox = x.round() as i32;
        let oy = y.round() as i32;
        buf.draw(fonts, swash, color, |gx, gy, gw, gh, c| {
            let ca = c.a();
            if ca == 0 {
                return;
            }
            for dy in 0..gh as i32 {
                for dx in 0..gw as i32 {
                    blend_pixel(pix, ox + gx + dx, oy + gy + dy, c.r(), c.g(), c.b(), ca);
                }
            }
        });
        width_used
    }

    fn measure_text(fonts: &mut FontSystem, text: &str, font_px: f32, weight: Weight) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let line_h = font_px * 1.32;
        let mut buf = Buffer::new_empty(Metrics::new(font_px, line_h));
        buf.set_size(Some(2000.0), Some(line_h * 1.5));
        buf.set_text(
            text,
            &Attrs::new().family(cosmic_text::Family::SansSerif).weight(weight),
            Shaping::Advanced,
            Some(Align::Left),
        );
        buf.shape_until_scroll(fonts, false);
        buf.layout_runs().fold(0.0f32, |acc, r| acc.max(r.line_w))
    }

    fn draw_stroke_icon_expand(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, collapse: bool, col: tiny_skia::Color) {
        let mut pb = PathBuilder::new();
        let d = 5.0 * s;
        if collapse {
            // Crisp two inward arrows meeting near center
            pb.move_to(cx + d, cy - d);
            pb.line_to(cx + 1.2 * s, cy - 1.2 * s);
            pb.move_to(cx + 1.2 * s, cy - 4.2 * s);
            pb.line_to(cx + 1.2 * s, cy - 1.2 * s);
            pb.line_to(cx + 4.2 * s, cy - 1.2 * s);
            pb.move_to(cx - d, cy + d);
            pb.line_to(cx - 1.2 * s, cy + 1.2 * s);
            pb.move_to(cx - 1.2 * s, cy + 4.2 * s);
            pb.line_to(cx - 1.2 * s, cy + 1.2 * s);
            pb.line_to(cx - 4.2 * s, cy + 1.2 * s);
        } else {
            // Outward diagonal arrow
            pb.move_to(cx - d, cy + d);
            pb.line_to(cx + d, cy - d);
            pb.move_to(cx + 1.0 * s, cy - d);
            pb.line_to(cx + d, cy - d);
            pb.line_to(cx + d, cy - 1.0 * s);
            pb.move_to(cx - 1.0 * s, cy + d);
            pb.line_to(cx - d, cy + d);
            pb.line_to(cx - d, cy + 1.0 * s);
        }
        if let Some(p) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(col);
            paint.anti_alias = true;
            pix.stroke_path(
                &p,
                &paint,
                &Stroke { width: 1.5 * s, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() },
                Transform::identity(),
                None,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_shell(
        pix: &mut Pixmap,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        s: f32,
        dark: bool,
        edge: tiny_skia::Color,
        glow: (u8, u8, u8, u8),
        full_mode: bool,
    ) {
        // Multi-layer soft ambient glow fading smoothly to alpha 0 (ZERO rectangle!)
        for (pad, alpha_mul) in [(11.0 * s, 0.28f32), (6.0 * s, 0.48), (2.5 * s, 0.72)] {
            if let Some(gp) = rounded_path(x - pad, y - pad + 1.5 * s, w + pad * 2.0, h + pad * 2.0, radius + pad) {
                let mut p = Paint::default();
                p.set_color(rgba(glow.0, glow.1, glow.2, ((glow.3 as f32) * alpha_mul) as u8));
                p.anti_alias = true;
                pix.fill_path(&gp, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
        // Subtle contact shadow
        if let Some(sp) = rounded_path(x + 1.0 * s, y + 4.0 * s, w - 2.0 * s, h, radius + 0.5 * s) {
            let mut p = Paint::default();
            p.set_color(rgba(0, 0, 0, if dark { 72 } else { 32 }));
            p.anti_alias = true;
            pix.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
        }
        // Liquid-glass body gradient
        if let Some(body) = rounded_path(x, y, w, h, radius) {
            let (top_c, bot_c) = if dark {
                (rgba(0x28, 0x2d, 0x36, 0xee), rgba(0x16, 0x1a, 0x21, 0xec))
            } else {
                (rgba(0xff, 0xff, 0xff, 0xf2), rgba(0xee, 0xf3, 0xfa, 0xee))
            };
            if let Some(shader) = LinearGradient::new(
                Point::from_xy(x, y),
                Point::from_xy(x + w * 0.25, y + h),
                vec![GradientStop::new(0.0, top_c), GradientStop::new(1.0, bot_c)],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let p = Paint {
                    shader,
                    anti_alias: true,
                    ..Default::default()
                };
                pix.fill_path(&body, &p, FillRule::Winding, Transform::identity(), None);
            }
            // Top specular sheen
            let sheen_h = (h * 0.44).min(30.0 * s);
            if let Some(sheen) = rounded_path(x + 1.0 * s, y + 1.0 * s, w - 2.0 * s, sheen_h, radius - 1.0 * s)
                && let Some(shader) = LinearGradient::new(
                    Point::from_xy(x, y),
                    Point::from_xy(x, y + sheen_h),
                    vec![
                        GradientStop::new(0.0, rgba(255, 255, 255, if dark { 30 } else { 155 })),
                        GradientStop::new(1.0, rgba(255, 255, 255, 0)),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                )
            {
                let p = Paint {
                    shader,
                    anti_alias: true,
                    ..Default::default()
                };
                pix.fill_path(&sheen, &p, FillRule::Winding, Transform::identity(), None);
            }
            // Crisp border rim
            let mut p = Paint::default();
            p.set_color(edge);
            p.anti_alias = true;
            pix.stroke_path(
                &body,
                &p,
                &Stroke { width: if full_mode { 2.0 * s } else { 1.2 * s }, ..Default::default() },
                Transform::identity(),
                None,
            );
            // Inner delicate specular rim
            if let Some(inner) = rounded_path(x + 1.4 * s, y + 1.4 * s, w - 2.8 * s, h - 2.8 * s, (radius - 1.4 * s).max(0.0)) {
                let mut ip = Paint::default();
                ip.set_color(rgba(255, 255, 255, if dark { 24 } else { 110 }));
                ip.anti_alias = true;
                pix.stroke_path(&inner, &ip, &Stroke { width: 0.9 * s, ..Default::default() }, Transform::identity(), None);
            }
        }
    }

    fn present_pixmap(hwnd: HWND, pix: &Pixmap, win_x: i32, win_y: i32) {
        let w = pix.width() as i32;
        let h = pix.height() as i32;
        unsafe {
            let screen_dc = GetDC(null_mut());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: (w * h * 4) as u32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = null_mut();
            let dib = CreateDIBSection(screen_dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if !dib.is_null() && !bits.is_null() {
                let out = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
                // Convert tiny_skia premultiplied RGBA -> Win32 premultiplied BGRA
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
                let dst_pt = POINT { x: win_x, y: win_y };
                let src_pt = POINT { x: 0, y: 0 };
                let size = SIZE { cx: w, cy: h };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                UpdateLayeredWindow(hwnd, screen_dc, &dst_pt, &size, mem_dc, &src_pt, 0, &blend, ULW_ALPHA);
                SelectObject(mem_dc, old);
                DeleteObject(dib as HGDIOBJ);
            }
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
        }
    }

    impl SurfaceStateInner {
        fn target_logical_size(&self) -> (f32, f32) {
            let pad = 14.0f32;
            match self.form {
                SurfaceForm::Orb => (58.0 + pad * 2.0, 58.0 + pad * 2.0),
                SurfaceForm::Pill => {
                    let has_status = !matches!(self.state, SurfaceState::Idle | SurfaceState::Typing);
                    let large = matches!(self.state, SurfaceState::Failed | SurfaceState::WaitingConfirmation);
                    let h = if large { 126.0 } else if has_status { 94.0 } else { 54.0 };
                    (620.0 + pad * 2.0, h + pad * 2.0)
                }
                SurfaceForm::Panel => {
                    let rows_h = (self.recents.len().max(1) as f32) * 44.0;
                    let h = (176.0 + rows_h).clamp(248.0, 340.0);
                    (620.0 + pad * 2.0, h + pad * 2.0)
                }
            }
        }

        fn desired_position(&self, phys_w: i32, phys_h: i32) -> (i32, i32) {
            let wa = work_area();
            match self.form {
                SurfaceForm::Orb => (
                    self.orb_pos.0.clamp(wa.left, (wa.right - phys_w).max(wa.left)),
                    self.orb_pos.1.clamp(wa.top, (wa.bottom - phys_h).max(wa.top)),
                ),
                SurfaceForm::Pill | SurfaceForm::Panel => {
                    let x = wa.left + ((wa.right - wa.left) - phys_w) / 2;
                    let y = wa.top + 88;
                    (x, y)
                }
            }
        }

        fn render_and_present(&mut self) {
            let s = scale_for(self.hwnd);
            let (lw, lh) = self.target_logical_size();
            let pw = (lw * s).round().max(1.0) as u32;
            let ph = (lh * s).round().max(1.0) as u32;
            let Some(mut pix) = Pixmap::new(pw, ph) else { return };

            self.hit_expand = None;
            self.hit_stop = None;
            self.hit_resume = None;
            self.hit_theme = None;
            self.hit_ask = None;
            self.hit_input = None;
            self.hit_recents.clear();

            let pad = 14.0 * s;
            let bx = pad;
            let by = pad;
            let bw = pw as f32 - pad * 2.0;
            let bh = ph as f32 - pad * 2.0;

            let (fg_primary, fg_secondary, fg_muted, accent_c) = if self.dark {
                (Color::rgb(0xf4, 0xf4, 0xf5), Color::rgb(0xc2, 0xc7, 0xd0), Color::rgb(0x9c, 0xa3, 0xaf), rgba(0x4c, 0xc2, 0xff, 0xff))
            } else {
                (Color::rgb(0x18, 0x18, 0x1b), Color::rgb(0x4b, 0x55, 0x63), Color::rgb(0x5f, 0x66, 0x72), rgba(0x0f, 0x6c, 0xbd, 0xff))
            };
            let glow = if self.full_mode || matches!(self.state, SurfaceState::Failed | SurfaceState::Stopped) {
                (0xdc, 0x26, 0x26, 95)
            } else if matches!(self.state, SurfaceState::WaitingConfirmation | SurfaceState::Paused) {
                (0xd9, 0x77, 0x06, 90)
            } else if self.state == SurfaceState::Done {
                (0x16, 0xa3, 0x4a, 82)
            } else if matches!(self.state, SurfaceState::Planning | SurfaceState::Acting | SurfaceState::Typing) || self.focused {
                (0x0f, 0x92, 0xef, 92)
            } else {
                (0x0f, 0x6c, 0xbd, 46)
            };
            let edge = if self.full_mode || self.state == SurfaceState::Failed {
                rgba(0xe0, 0x45, 0x45, 0xd8)
            } else if matches!(self.state, SurfaceState::WaitingConfirmation | SurfaceState::Paused) {
                rgba(0xf5, 0x9e, 0x0b, 0xd0)
            } else if self.state == SurfaceState::Done {
                rgba(0x22, 0xc5, 0x5e, 0xc8)
            } else if self.focused || matches!(self.state, SurfaceState::Planning | SurfaceState::Acting) {
                accent_c
            } else if self.dark {
                rgba(0x55, 0x60, 0x70, 0xa0)
            } else {
                rgba(0xcb, 0xd5, 0xe1, 0xc8)
            };

            match self.form {
                SurfaceForm::Orb => {
                    draw_shell(&mut pix, bx, by, bw, bh, bh * 0.5, s, self.dark, edge, glow, self.full_mode);
                    let ls = 30.0 * s;
                    draw_aries_logo(&mut pix, bx + (bw - ls) * 0.5, by + (bh - ls) * 0.5, ls, true);
                    if self.full_mode || self.state != SurfaceState::Idle {
                        let dot_col = if self.full_mode || self.state == SurfaceState::Failed {
                            rgba(0xef, 0x44, 0x44, 0xff)
                        } else if self.state == SurfaceState::Done {
                            rgba(0x22, 0xc5, 0x5e, 0xff)
                        } else if matches!(self.state, SurfaceState::Paused | SurfaceState::WaitingConfirmation) {
                            rgba(0xf5, 0x9e, 0x0b, 0xff)
                        } else {
                            accent_c
                        };
                        let mut pb = PathBuilder::new();
                        pb.push_circle(bx + bw - 10.0 * s, by + bh - 10.0 * s, 6.5 * s);
                        if let Some(p) = pb.finish() {
                            let mut pt = Paint::default();
                            pt.set_color(dot_col);
                            pt.anti_alias = true;
                            pix.fill_path(&p, &pt, FillRule::Winding, Transform::identity(), None);
                            let mut bp = Paint::default();
                            bp.set_color(if self.dark { rgba(0x1b, 0x1f, 0x26, 0xff) } else { rgba(0xff, 0xff, 0xff, 0xff) });
                            bp.anti_alias = true;
                            pix.stroke_path(&p, &bp, &Stroke { width: 1.8 * s, ..Default::default() }, Transform::identity(), None);
                        }
                    }
                }
                SurfaceForm::Pill | SurfaceForm::Panel => {
                    let has_status = !matches!(self.state, SurfaceState::Idle | SurfaceState::Typing);
                    let corner = if self.form == SurfaceForm::Pill && !has_status { bh * 0.5 } else { 22.0 * s };
                    draw_shell(&mut pix, bx, by, bw, bh, corner, s, self.dark, edge, glow, self.full_mode);

                    // Top row (always 54px logical)
                    let top_h = 54.0 * s;
                    let logo_sz = 26.0 * s;
                    draw_aries_logo(&mut pix, bx + 14.0 * s, by + (top_h - logo_sz) * 0.5, logo_sz, true);

                    // Expand / Collapse button on far right
                    let ex_sz = 30.0 * s;
                    let ex_x = bx + bw - 12.0 * s - ex_sz;
                    let ex_y = by + (top_h - ex_sz) * 0.5;
                    if let Some(ep) = rounded_path(ex_x, ex_y, ex_sz, ex_sz, ex_sz * 0.5) {
                        let mut p = Paint::default();
                        p.set_color(rgba(255, 255, 255, if self.dark { 18 } else { 110 }));
                        p.anti_alias = true;
                        pix.fill_path(&ep, &p, FillRule::Winding, Transform::identity(), None);
                    }
                    draw_stroke_icon_expand(
                        &mut pix,
                        ex_x + ex_sz * 0.5,
                        ex_y + ex_sz * 0.5,
                        s,
                        self.form == SurfaceForm::Panel,
                        if self.dark { rgba(0xd4, 0xd8, 0xe0, 0xff) } else { rgba(0x3f, 0x46, 0x52, 0xff) },
                    );
                    self.hit_expand = Some(BoxF { x: ex_x / s, y: ex_y / s, w: ex_sz / s, h: ex_sz / s });

                    let mut right_edge = ex_x - 8.0 * s;

                    // Quick Stop button in top deck when active
                    let show_stop = matches!(
                        self.state,
                        SurfaceState::Planning | SurfaceState::Acting | SurfaceState::WaitingConfirmation | SurfaceState::Paused | SurfaceState::Failed
                    );
                    if show_stop && self.form == SurfaceForm::Pill {
                        let sb_w = 58.0 * s;
                        let sb_h = 28.0 * s;
                        let sb_x = right_edge - sb_w;
                        let sb_y = by + (top_h - sb_h) * 0.5;
                        if let Some(sp) = rounded_path(sb_x, sb_y, sb_w, sb_h, sb_h * 0.5) {
                            let mut p = Paint::default();
                            p.set_color(if self.full_mode { rgba(0xdc, 0x26, 0x26, 0x45) } else { rgba(255, 255, 255, if self.dark { 22 } else { 180 }) });
                            p.anti_alias = true;
                            pix.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
                            let mut bp = Paint::default();
                            bp.set_color(if self.full_mode { rgba(0xf8, 0x71, 0x71, 0xff) } else { rgba(0x94, 0xa3, 0xb8, 0xb0) });
                            bp.anti_alias = true;
                            pix.stroke_path(&sp, &bp, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
                        }
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Stop", sb_x + 15.0 * s, sb_y + 6.0 * s, sb_w, 12.0 * s, Weight::SEMIBOLD, fg_primary);
                        self.hit_stop = Some(BoxF { x: sb_x / s, y: sb_y / s, w: sb_w / s, h: sb_h / s });
                        right_edge = sb_x - 8.0 * s;
                    }

                    // Model chip
                    let model_txt = if self.model_is_local { format!("{} · Local", self.model_label) } else { self.model_label.clone() };
                    let mw = measure_text(&mut self.fonts, &model_txt, 11.5 * s, Weight::NORMAL);
                    let mx = right_edge - mw - 8.0 * s;
                    draw_text(&mut pix, &mut self.fonts, &mut self.swash, &model_txt, mx, by + 19.0 * s, mw + 16.0 * s, 11.5 * s, Weight::NORMAL, fg_muted);
                    right_edge = mx - 8.0 * s;

                    // Full mode pill
                    if self.full_mode {
                        let fw = 48.0 * s;
                        let fh = 22.0 * s;
                        let fx = right_edge - fw;
                        let fy = by + (top_h - fh) * 0.5;
                        if let Some(fp) = rounded_path(fx, fy, fw, fh, fh * 0.5) {
                            let mut p = Paint::default();
                            p.set_color(rgba(0xdc, 0x26, 0x26, 0x38));
                            pix.fill_path(&fp, &p, FillRule::Winding, Transform::identity(), None);
                            let mut bp = Paint::default();
                            bp.set_color(rgba(0xf8, 0x71, 0x71, 0xff));
                            pix.stroke_path(&fp, &bp, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
                        }
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "FULL", fx + 10.0 * s, fy + 3.5 * s, fw, 10.5 * s, Weight::BOLD, Color::rgb(0xf8, 0x71, 0x71));
                        right_edge = fx - 8.0 * s;
                    }

                    // Text input region + live blinking caret!
                    let ix = bx + 50.0 * s;
                    let iw = (right_edge - ix).max(80.0 * s);
                    self.hit_input = Some(BoxF { x: ix / s, y: by / s, w: iw / s, h: top_h / s });
                    let iy = by + 16.5 * s;
                    if self.text.is_empty() {
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Ask Aries anything…", ix, iy, iw, 14.5 * s, Weight::NORMAL, fg_muted);
                    } else {
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, &self.text, ix, iy, iw, 14.5 * s, Weight::NORMAL, fg_primary);
                    }
                    if self.focused && self.caret_visible {
                        let byte_pos = char_to_byte(&self.text, self.caret);
                        let before = &self.text[..byte_pos];
                        let cx = ix + measure_text(&mut self.fonts, before, 14.5 * s, Weight::NORMAL);
                        if cx <= ix + iw + 2.0 * s {
                            let mut pb = PathBuilder::new();
                            pb.move_to(cx, by + 16.0 * s);
                            pb.line_to(cx, by + top_h - 16.0 * s);
                            if let Some(p) = pb.finish() {
                                let mut cp = Paint::default();
                                cp.set_color(accent_c);
                                pix.stroke_path(&p, &cp, &Stroke { width: 1.8 * s, ..Default::default() }, Transform::identity(), None);
                            }
                        }
                    }

                    // Status strip (Pill or Panel when not Idle/Typing)
                    let mut body_y = by + top_h;
                    if has_status {
                        let mut div = PathBuilder::new();
                        div.move_to(bx + 12.0 * s, body_y);
                        div.line_to(bx + bw - 12.0 * s, body_y);
                        if let Some(dp) = div.finish() {
                            let mut p = Paint::default();
                            p.set_color(rgba(255, 255, 255, if self.dark { 22 } else { 100 }));
                            pix.stroke_path(&dp, &p, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
                        }
                        let large = matches!(self.state, SurfaceState::Failed | SurfaceState::WaitingConfirmation);
                        let sh = if large { 68.0 * s } else { 38.0 * s };
                        let tint = if self.state == SurfaceState::Failed {
                            rgba(0xdc, 0x26, 0x26, if self.dark { 44 } else { 28 })
                        } else if matches!(self.state, SurfaceState::WaitingConfirmation | SurfaceState::Paused) {
                            rgba(0xf5, 0x9e, 0x0b, if self.dark { 36 } else { 28 })
                        } else if self.state == SurfaceState::Done {
                            rgba(0x16, 0xa3, 0x4a, if self.dark { 36 } else { 24 })
                        } else {
                            rgba(0x0f, 0x6c, 0xbd, if self.dark { 28 } else { 16 })
                        };
                        if let Some(sr) = rounded_path(bx + 10.0 * s, body_y + 4.0 * s, bw - 20.0 * s, sh - 8.0 * s, 12.0 * s) {
                            let mut p = Paint::default();
                            p.set_color(tint);
                            pix.fill_path(&sr, &p, FillRule::Winding, Transform::identity(), None);
                        }
                        let tx = bx + 20.0 * s;
                        let max_tw = bw - 110.0 * s;
                        if large {
                            draw_text(&mut pix, &mut self.fonts, &mut self.swash, &self.status_title, tx, body_y + 11.0 * s, max_tw, 12.5 * s, Weight::SEMIBOLD, fg_primary);
                            draw_text(&mut pix, &mut self.fonts, &mut self.swash, &self.status_detail, tx, body_y + 30.0 * s, max_tw, 11.5 * s, Weight::NORMAL, fg_secondary);
                        } else {
                            let line = if self.status_detail.is_empty() {
                                self.status_title.clone()
                            } else {
                                format!("{}  —  {}", self.status_title, self.status_detail)
                            };
                            draw_text(&mut pix, &mut self.fonts, &mut self.swash, &line, tx, body_y + 11.5 * s, max_tw, 12.0 * s, Weight::MEDIUM, fg_primary);
                        }
                        if self.state == SurfaceState::Paused {
                            let rb_w = 68.0 * s;
                            let rb_h = 24.0 * s;
                            let rb_x = bx + bw - 20.0 * s - rb_w;
                            let rb_y = body_y + (sh - rb_h) * 0.5;
                            if let Some(rp) = rounded_path(rb_x, rb_y, rb_w, rb_h, rb_h * 0.5) {
                                let mut p = Paint::default();
                                p.set_color(accent_c);
                                pix.fill_path(&rp, &p, FillRule::Winding, Transform::identity(), None);
                            }
                            draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Resume", rb_x + 12.0 * s, rb_y + 4.5 * s, rb_w, 11.5 * s, Weight::SEMIBOLD, Color::rgb(0xff, 0xff, 0xff));
                            self.hit_resume = Some(BoxF { x: rb_x / s, y: rb_y / s, w: rb_w / s, h: rb_h / s });
                        }
                        body_y += sh;
                    }

                    // Panel body: real Recents | Quick settings (NEVER "Switch to Full")
                    if self.form == SurfaceForm::Panel {
                        let py = body_y + 10.0 * s;
                        let left_x = bx + 16.0 * s;
                        let left_w = bw * 0.56 - 20.0 * s;
                        let right_x = left_x + left_w + 18.0 * s;
                        let right_w = bx + bw - 16.0 * s - right_x;

                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Recent requests", left_x, py, left_w, 11.5 * s, Weight::SEMIBOLD, fg_secondary);
                        let mut ry = py + 22.0 * s;
                        if self.recents.is_empty() {
                            draw_text(&mut pix, &mut self.fonts, &mut self.swash, "No recent commands recorded yet.", left_x, ry + 8.0 * s, left_w, 11.5 * s, Weight::NORMAL, fg_muted);
                        } else {
                            for item in self.recents.iter().take(4) {
                                let rh = 38.0 * s;
                                if let Some(rp) = rounded_path(left_x, ry, left_w, rh, 10.0 * s) {
                                    let mut p = Paint::default();
                                    p.set_color(rgba(255, 255, 255, if self.dark { 14 } else { 145 }));
                                    pix.fill_path(&rp, &p, FillRule::Winding, Transform::identity(), None);
                                }
                                draw_text(&mut pix, &mut self.fonts, &mut self.swash, &item.title, left_x + 10.0 * s, ry + 5.0 * s, left_w - 20.0 * s, 11.5 * s, Weight::SEMIBOLD, fg_primary);
                                let meta_c = if item.zero_calls { Color::rgb(0x4a, 0xde, 0x80) } else { fg_muted };
                                draw_text(&mut pix, &mut self.fonts, &mut self.swash, &item.meta, left_x + 10.0 * s, ry + 20.0 * s, left_w - 20.0 * s, 10.0 * s, Weight::NORMAL, meta_c);
                                self.hit_recents.push((BoxF { x: left_x / s, y: ry / s, w: left_w / s, h: rh / s }, item.title.clone()));
                                ry += rh + 6.0 * s;
                            }
                        }

                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Quick settings", right_x, py, right_w, 11.5 * s, Weight::SEMIBOLD, fg_secondary);
                        let card_y = py + 22.0 * s;
                        let card_h = 126.0 * s;
                        if let Some(cp) = rounded_path(right_x, card_y, right_w, card_h, 12.0 * s) {
                            let mut p = Paint::default();
                            p.set_color(rgba(255, 255, 255, if self.dark { 14 } else { 150 }));
                            pix.fill_path(&cp, &p, FillRule::Winding, Transform::identity(), None);
                        }
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Appearance", right_x + 12.0 * s, card_y + 14.0 * s, 100.0 * s, 11.5 * s, Weight::NORMAL, fg_primary);
                        let tb_w = 66.0 * s;
                        let tb_h = 26.0 * s;
                        let tb_x = right_x + right_w - 12.0 * s - tb_w;
                        let tb_y = card_y + 9.0 * s;
                        if let Some(tp) = rounded_path(tb_x, tb_y, tb_w, tb_h, tb_h * 0.5) {
                            let mut p = Paint::default();
                            p.set_color(rgba(255, 255, 255, if self.dark { 24 } else { 220 }));
                            pix.fill_path(&tp, &p, FillRule::Winding, Transform::identity(), None);
                        }
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, if self.dark { "Dark" } else { "Light" }, tb_x + 17.0 * s, tb_y + 5.0 * s, tb_w, 11.5 * s, Weight::SEMIBOLD, fg_primary);
                        self.hit_theme = Some(BoxF { x: tb_x / s, y: tb_y / s, w: tb_w / s, h: tb_h / s });

                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Mode", right_x + 12.0 * s, card_y + 52.0 * s, 70.0 * s, 11.5 * s, Weight::NORMAL, fg_primary);
                        if self.full_mode {
                            let ab_w = 96.0 * s;
                            let ab_h = 26.0 * s;
                            let ab_x = right_x + right_w - 12.0 * s - ab_w;
                            let ab_y = card_y + 46.0 * s;
                            if let Some(ap) = rounded_path(ab_x, ab_y, ab_w, ab_h, ab_h * 0.5) {
                                let mut p = Paint::default();
                                p.set_color(rgba(0xdc, 0x26, 0x26, 0x45));
                                pix.fill_path(&ap, &p, FillRule::Winding, Transform::identity(), None);
                            }
                            draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Switch to Ask", ab_x + 10.0 * s, ab_y + 5.0 * s, ab_w, 11.0 * s, Weight::SEMIBOLD, Color::rgb(0xf8, 0x71, 0x71));
                            self.hit_ask = Some(BoxF { x: ab_x / s, y: ab_y / s, w: ab_w / s, h: ab_h / s });
                        } else {
                            draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Ask (safe)", right_x + right_w - 72.0 * s, card_y + 52.0 * s, 70.0 * s, 11.5 * s, Weight::SEMIBOLD, Color::rgb(0x4a, 0xde, 0x80));
                        }
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Full mode can only be enabled in Settings.", right_x + 12.0 * s, card_y + 84.0 * s, right_w - 24.0 * s, 10.0 * s, Weight::NORMAL, fg_muted);
                        draw_text(&mut pix, &mut self.fonts, &mut self.swash, "Stop: Ctrl+Alt+S · Esc steps back", right_x + 12.0 * s, card_y + 101.0 * s, right_w - 24.0 * s, 10.0 * s, Weight::NORMAL, fg_muted);
                    }
                }
            }

            let (wx, wy) = self.desired_position(pw as i32, ph as i32);
            self.last_win_size = (pw as i32, ph as i32);
            let tag = match self.form {
                SurfaceForm::Orb => "orb",
                SurfaceForm::Pill => "pill",
                SurfaceForm::Panel => "panel",
            };
            dump_pixmap_if_requested(&pix, tag);
            present_pixmap(self.hwnd, &pix, wx, wy);
        }

        fn set_no_activate(&self, no_activate: bool) {
            unsafe {
                let mut ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
                if no_activate {
                    ex |= WS_EX_NOACTIVATE;
                } else {
                    ex &= !WS_EX_NOACTIVATE;
                }
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, ex as i32);
            }
        }

        fn focus_input(&mut self) {
            unsafe {
                KillTimer(self.hwnd, TIMER_LEAVE_COLLAPSE);
                KillTimer(self.hwnd, TIMER_HOVER_EXPAND);
            }
            self.set_no_activate(false);
            self.focused = true;
            self.caret_visible = true;
            self.pinned_open = true;
            self.render_and_present();
            unsafe {
                let (w, h) = self.last_win_size;
                let (wx, wy) = self.desired_position(w, h);
                ShowWindow(self.hwnd, SW_SHOW);
                SetWindowPos(self.hwnd, HWND_TOPMOST, wx, wy, w, h, SWP_SHOWWINDOW);
                let fg = GetForegroundWindow();
                let mut pid = 0u32;
                let fg_tid = GetWindowThreadProcessId(fg, &mut pid);
                let cur_tid = GetCurrentThreadId();
                if fg_tid != 0 && fg_tid != cur_tid {
                    AttachThreadInput(cur_tid, fg_tid, 1);
                    SetForegroundWindow(self.hwnd);
                    SetFocus(self.hwnd);
                    AttachThreadInput(cur_tid, fg_tid, 0);
                } else {
                    SetForegroundWindow(self.hwnd);
                    SetFocus(self.hwnd);
                }
                let _ = GetFocus();
                SetTimer(self.hwnd, TIMER_CARET, 530, None);
            }
        }

        fn show_no_activate(&mut self) {
            self.set_no_activate(true);
            self.render_and_present();
            unsafe {
                let (w, h) = self.last_win_size;
                let (wx, wy) = self.desired_position(w, h);
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(self.hwnd, HWND_TOPMOST, wx, wy, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }

        fn collapse_to_orb(&mut self, restore_focus: bool) {
            unsafe {
                KillTimer(self.hwnd, TIMER_CARET);
                KillTimer(self.hwnd, TIMER_LEAVE_COLLAPSE);
                KillTimer(self.hwnd, TIMER_HOVER_EXPAND);
            }
            let prev = self.target_hwnd;
            self.form = SurfaceForm::Orb;
            self.focused = false;
            self.caret_visible = false;
            self.pinned_open = false;
            self.show_no_activate();
            if restore_focus && let Some(raw) = prev {
                unsafe {
                    if IsWindow(raw as HWND) != 0 {
                        SetForegroundWindow(raw as HWND);
                    }
                }
            }
        }

        fn must_stay_open(&self) -> bool {
            self.pinned_open
                || !self.text.is_empty()
                || matches!(
                    self.state,
                    SurfaceState::Typing
                        | SurfaceState::Planning
                        | SurfaceState::Acting
                        | SurfaceState::WaitingConfirmation
                        | SurfaceState::Paused
                        | SurfaceState::Failed
                )
        }

        fn step_back(&mut self) {
            if self.form == SurfaceForm::Panel {
                self.form = SurfaceForm::Pill;
                self.render_and_present();
            } else if self.form == SurfaceForm::Pill {
                self.collapse_to_orb(true);
            }
        }

        fn submit_text(&mut self, text: String) {
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            let _ = self.events.send(SurfaceEvent::Submit {
                text: trimmed,
                target_hwnd: self.target_hwnd,
                target_title: self.target_title.clone(),
            });
            self.text.clear();
            self.caret = 0;
            self.state = SurfaceState::Planning;
            self.status_title = "Running…".into();
            self.status_detail = String::new();
            if self.form == SurfaceForm::Panel {
                self.form = SurfaceForm::Pill;
            }
            self.render_and_present();
        }
    }

    fn char_to_byte(s: &str, char_idx: usize) -> usize {
        s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
    }

    fn read_clipboard_text(hwnd: HWND) -> Option<String> {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn OpenClipboard(hwnd: HWND) -> i32;
            fn GetClipboardData(format: u32) -> *mut c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GlobalLock(hmem: *mut c_void) -> *mut c_void;
            fn GlobalUnlock(hmem: *mut c_void) -> i32;
        }
        unsafe {
            if OpenClipboard(hwnd) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT_VAL);
            let mut out = None;
            if !handle.is_null() {
                let ptr = GlobalLock(handle) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 && len < 4096 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    out = Some(String::from_utf16_lossy(slice).replace(['\r', '\n'], " "));
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            out
        }
    }

    fn process_pending_cmds() {
        let mut cmds = Vec::new();
        with_state(|st| {
            while let Ok(c) = st.rx.try_recv() {
                cmds.push(c);
            }
        });
        for cmd in cmds {
            with_state(|st| {
                match cmd {
                    SurfaceCmd::OpenFromHotkey { target_hwnd, target_title } => {
                        if target_hwnd.is_some() {
                            st.target_hwnd = target_hwnd;
                            st.target_title = target_title;
                        }
                        if matches!(st.state, SurfaceState::Done | SurfaceState::Stopped) {
                            st.state = SurfaceState::Idle;
                            st.status_title = "Ready".into();
                            st.status_detail.clear();
                        }
                        st.form = SurfaceForm::Pill;
                        st.focus_input();
                    }
                    SurfaceCmd::CollapseToOrb => st.collapse_to_orb(false),
                    SurfaceCmd::SetStatus { state, title, detail } => {
                        st.state = state;
                        st.status_title = title;
                        st.status_detail = detail;
                        if matches!(state, SurfaceState::Failed | SurfaceState::WaitingConfirmation | SurfaceState::Paused)
                            && st.form == SurfaceForm::Orb
                        {
                            st.form = SurfaceForm::Pill;
                        }
                        if st.form == SurfaceForm::Orb {
                            st.show_no_activate();
                        } else {
                            st.render_and_present();
                        }
                    }
                    SurfaceCmd::SetModel { label, is_local } => {
                        st.model_label = label;
                        st.model_is_local = is_local;
                        st.render_and_present();
                    }
                    SurfaceCmd::SetDark(d) => {
                        st.dark = d;
                        st.render_and_present();
                    }
                    SurfaceCmd::SetFull(f) => {
                        st.full_mode = f;
                        st.render_and_present();
                    }
                    SurfaceCmd::SetRecents(r) => {
                        st.recents = r;
                        if st.form == SurfaceForm::Panel {
                            st.render_and_present();
                        }
                    }
                    SurfaceCmd::Quit => unsafe {
                        PostQuitMessage(0);
                    },
                }
            });
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wnd_proc_inner(hwnd, msg, wp, lp)))
            .unwrap_or(0)
    }

    fn wnd_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_APP_CMD => {
                process_pending_cmds();
                0
            }
            WM_MOUSEACTIVATE => {
                let no_act = SURFACE
                    .with(|slot| {
                        slot.try_borrow()
                            .ok()
                            .and_then(|s| s.as_ref().map(|st| st.form == SurfaceForm::Orb))
                    })
                    .unwrap_or(true);
                if no_act { MA_NOACTIVATE as LRESULT } else { MA_ACTIVATE as LRESULT }
            }
            WM_MOUSEMOVE => {
                with_state(|st| {
                    if !st.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe { TrackMouseEvent(&mut tme) };
                        st.tracking_leave = true;
                    }
                    unsafe { KillTimer(hwnd, TIMER_LEAVE_COLLAPSE) };

                    if st.dragging_orb && st.form == SurfaceForm::Orb {
                        let mut pt = POINT::default();
                        unsafe { GetCursorPos(&mut pt) };
                        let dx = pt.x - st.drag_start_cursor.0;
                        let dy = pt.y - st.drag_start_cursor.1;
                        if dx.abs() > 3 || dy.abs() > 3 {
                            st.drag_moved = true;
                        }
                        st.orb_pos = (st.drag_start_win.0 + dx, st.drag_start_win.1 + dy);
                        unsafe {
                            SetWindowPos(hwnd, HWND_TOPMOST, st.orb_pos.0, st.orb_pos.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                        }
                    } else if st.form == SurfaceForm::Orb {
                        // Brief hover delay (180 ms) so grabbing & dragging the Orb is effortless.
                        unsafe { SetTimer(hwnd, TIMER_HOVER_EXPAND, 180, None) };
                    }
                });
                0
            }
            WM_MOUSELEAVE_MSG => {
                with_state(|st| {
                    st.tracking_leave = false;
                    unsafe { KillTimer(hwnd, TIMER_HOVER_EXPAND) };
                    if st.form == SurfaceForm::Pill && !st.must_stay_open() && !st.focused {
                        unsafe { SetTimer(hwnd, TIMER_LEAVE_COLLAPSE, 380, None) };
                    }
                });
                0
            }
            WM_LBUTTONDOWN => {
                let lx = (lp as i16) as f32;
                let ly = ((lp >> 16) as i16) as f32;
                with_state(|st| {
                    let s = scale_for(hwnd);
                    let px = lx / s;
                    let py = ly / s;
                    if st.form == SurfaceForm::Orb {
                        unsafe { KillTimer(hwnd, TIMER_HOVER_EXPAND) };
                        let mut pt = POINT::default();
                        unsafe { GetCursorPos(&mut pt) };
                        st.dragging_orb = true;
                        st.drag_moved = false;
                        st.drag_start_cursor = (pt.x, pt.y);
                        st.drag_start_win = st.orb_pos;
                        unsafe { SetCapture(hwnd) };
                        return;
                    }
                    if st.hit_expand.is_some_and(|b| b.contains(px, py)) {
                        st.form = if st.form == SurfaceForm::Panel { SurfaceForm::Pill } else { SurfaceForm::Panel };
                        st.pinned_open = true;
                        st.render_and_present();
                        return;
                    }
                    if st.hit_stop.is_some_and(|b| b.contains(px, py)) {
                        let _ = st.events.send(SurfaceEvent::Stop);
                        return;
                    }
                    if st.hit_resume.is_some_and(|b| b.contains(px, py)) {
                        let _ = st.events.send(SurfaceEvent::Resume);
                        return;
                    }
                    if st.hit_theme.is_some_and(|b| b.contains(px, py)) {
                        st.dark = !st.dark;
                        let _ = st.events.send(SurfaceEvent::ToggleDark(st.dark));
                        st.render_and_present();
                        return;
                    }
                    if st.hit_ask.is_some_and(|b| b.contains(px, py)) {
                        let _ = st.events.send(SurfaceEvent::SwitchToAsk);
                        return;
                    }
                    if let Some((_, title)) = st.hit_recents.iter().find(|(b, _)| b.contains(px, py)).cloned() {
                        st.submit_text(title);
                        return;
                    }
                    if st.hit_input.is_some_and(|b| b.contains(px, py)) {
                        st.focus_input();
                    }
                });
                0
            }
            WM_LBUTTONUP => {
                with_state(|st| {
                    if st.dragging_orb {
                        unsafe { ReleaseCapture() };
                        st.dragging_orb = false;
                        if st.drag_moved {
                            let _ = st.events.send(SurfaceEvent::OrbMoved { x: st.orb_pos.0, y: st.orb_pos.1 });
                        } else {
                            st.form = SurfaceForm::Pill;
                            st.focus_input();
                        }
                    }
                });
                0
            }
            WM_KEYDOWN => {
                with_state(|st| {
                    let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
                    match wp as u16 {
                        VK_ESCAPE => st.step_back(),
                        VK_RETURN => {
                            let t = st.text.clone();
                            st.submit_text(t);
                        }
                        VK_BACK => {
                            if st.caret > 0 {
                                let b0 = char_to_byte(&st.text, st.caret - 1);
                                let b1 = char_to_byte(&st.text, st.caret);
                                st.text.replace_range(b0..b1, "");
                                st.caret -= 1;
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        VK_DELETE => {
                            let len = st.text.chars().count();
                            if st.caret < len {
                                let b0 = char_to_byte(&st.text, st.caret);
                                let b1 = char_to_byte(&st.text, st.caret + 1);
                                st.text.replace_range(b0..b1, "");
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        VK_LEFT => {
                            if st.caret > 0 {
                                st.caret -= 1;
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        VK_RIGHT => {
                            if st.caret < st.text.chars().count() {
                                st.caret += 1;
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        VK_HOME => {
                            st.caret = 0;
                            st.caret_visible = true;
                            st.render_and_present();
                        }
                        VK_END => {
                            st.caret = st.text.chars().count();
                            st.caret_visible = true;
                            st.render_and_present();
                        }
                        b if ctrl && b == b'V' as u16 => {
                            if let Some(paste) = read_clipboard_text(hwnd) {
                                let bi = char_to_byte(&st.text, st.caret);
                                st.text.insert_str(bi, &paste);
                                st.caret += paste.chars().count();
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        b if ctrl && b == b'A' as u16 => {
                            st.text.clear();
                            st.caret = 0;
                            st.render_and_present();
                        }
                        _ => {}
                    }
                });
                0
            }
            WM_CHAR => {
                with_state(|st| {
                    let unit = wp as u16;
                    if (0xD800..=0xDBFF).contains(&unit) {
                        st.high_surrogate = Some(unit);
                        return;
                    }
                    let ch = char::decode_utf16(st.high_surrogate.take().into_iter().chain([unit]))
                        .find_map(Result::ok);
                    if let Some(c) = ch && !c.is_control() {
                        let bi = char_to_byte(&st.text, st.caret);
                        st.text.insert(bi, c);
                        st.caret += 1;
                        st.caret_visible = true;
                        st.pinned_open = true;
                        if matches!(st.state, SurfaceState::Idle | SurfaceState::Done | SurfaceState::Stopped) {
                            st.state = SurfaceState::Typing;
                        }
                        st.render_and_present();
                    }
                });
                0
            }
            WM_KILLFOCUS => {
                with_state(|st| {
                    st.focused = false;
                    st.caret_visible = false;
                    unsafe { KillTimer(hwnd, TIMER_CARET) };
                    if st.form != SurfaceForm::Orb {
                        st.render_and_present();
                    }
                });
                0
            }
            WM_TIMER => {
                with_state(|st| {
                    if wp == TIMER_CARET {
                        st.caret_visible = !st.caret_visible;
                        st.render_and_present();
                    } else if wp == TIMER_HOVER_EXPAND {
                        unsafe { KillTimer(hwnd, TIMER_HOVER_EXPAND) };
                        if st.form == SurfaceForm::Orb && !st.dragging_orb {
                            st.form = SurfaceForm::Pill;
                            st.show_no_activate();
                        }
                    } else if wp == TIMER_LEAVE_COLLAPSE {
                        unsafe { KillTimer(hwnd, TIMER_LEAVE_COLLAPSE) };
                        if st.form == SurfaceForm::Pill
                            && !st.must_stay_open()
                            && !st.focused
                            && !st.dragging_orb
                        {
                            st.collapse_to_orb(false);
                        }
                    }
                });
                0
            }
            WM_DESTROY => {
                unsafe {
                    KillTimer(hwnd, TIMER_CARET);
                    KillTimer(hwnd, TIMER_LEAVE_COLLAPSE);
                    KillTimer(hwnd, TIMER_HOVER_EXPAND);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    pub fn spawn_surface(init: SurfaceInit, events: Sender<SurfaceEvent>) -> Option<SurfaceHandle> {
        let (tx, rx) = mpsc::channel::<SurfaceCmd>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<isize>>(1);
        let _ = thread::Builder::new()
            .name("aries-surface".into())
            .spawn(move || unsafe {
                let trace = std::env::var_os("ARIES_UI_TRACE").is_some();
                let step = |msg: &str| {
                    if trace {
                        use std::io::Write;
                        let _ = writeln!(std::io::stderr(), "[aries-surface] {msg}");
                        let _ = std::io::stderr().flush();
                    }
                };
                step("thread start");
                let hmod = GetModuleHandleW(null());
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: hmod,
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    lpszClassName: CLASS_NAME.as_ptr(),
                    ..Default::default()
                };
                if RegisterClassExW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    eprintln!("[aries-surface] RegisterClassExW failed: {}", GetLastError());
                    let _ = ready_tx.send(None);
                    return;
                }
                step("class registered");
                let orb_pos = match (init.orb_x, init.orb_y) {
                    (Some(x), Some(y)) => (x, y),
                    _ => default_orb_pos(),
                };
                let hwnd = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    CLASS_NAME.as_ptr(),
                    [b'A' as u16, b'r' as u16, b'i' as u16, b'e' as u16, b's' as u16, 0].as_ptr(),
                    WS_POPUP,
                    orb_pos.0,
                    orb_pos.1,
                    86,
                    86,
                    null_mut(),
                    null_mut(),
                    hmod,
                    null(),
                );
                if hwnd.is_null() {
                    eprintln!("[aries-surface] CreateWindowExW failed: {}", GetLastError());
                    let _ = ready_tx.send(None);
                    return;
                }
                step("window created");
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE_VAL);
                step("affinity set");

                // Reply immediately so the main UI thread never blocks on font discovery!
                let _ = ready_tx.send(Some(hwnd as isize));

                let fonts = crate::overlay::render::font_system();
                step("fonts loaded");
                let mut inner = SurfaceStateInner {
                    hwnd,
                    rx,
                    events,
                    fonts,
                    swash: SwashCache::new(),
                    form: SurfaceForm::Orb,
                    state: SurfaceState::Idle,
                    dark: init.dark,
                    full_mode: init.full_mode,
                    model_label: init.model_label,
                    model_is_local: init.model_is_local,
                    text: String::new(),
                    caret: 0,
                    caret_visible: false,
                    focused: false,
                    pinned_open: false,
                    status_title: "Ready".into(),
                    status_detail: String::new(),
                    target_hwnd: None,
                    target_title: String::new(),
                    recents: init.recents,
                    orb_pos,
                    dragging_orb: false,
                    drag_moved: false,
                    drag_start_cursor: (0, 0),
                    drag_start_win: orb_pos,
                    tracking_leave: false,
                    high_surrogate: None,
                    hit_expand: None,
                    hit_stop: None,
                    hit_resume: None,
                    hit_theme: None,
                    hit_ask: None,
                    hit_input: None,
                    hit_recents: Vec::new(),
                    last_win_size: (86, 86),
                };
                inner.show_no_activate();
                SURFACE.with_borrow_mut(|slot| *slot = Some(inner));
                step("orb shown; entering message loop");

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                DestroyWindow(hwnd);
                SURFACE.with_borrow_mut(|slot| *slot = None);
            });

        ready_rx
            .recv_timeout(std::time::Duration::from_secs(4))
            .ok()
            .flatten()
            .map(|hwnd| SurfaceHandle { hwnd, tx })
    }
}

#[cfg(windows)]
pub use win32_impl::{SurfaceEvent, SurfaceHandle, SurfaceInit, SurfaceRecent, spawn_surface};
