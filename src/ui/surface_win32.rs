//! Frameless, per-pixel transparent, always-on-top Win32 single morphing surface
//! for the Aries Orb / Pill / Panel (`WS_POPUP | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`).
//!
//! Architecture (zero flicker, zero teleport, zero resize jitter):
//! - ONE fixed-size `UpdateLayeredWindow(ULW_ALPHA)` canvas with a persistent cached DIB.
//! - Empty `alpha == 0` pixels natively pass mouse clicks straight through to windows behind.
//! - Orb (`48×48 px`) stretches smoothly (`200 ms` eased cubic) into Pill (`420×52 px`) and
//!   Panel (`420×320 px`) anchored to the Orb's own position, expanding **inward** near edges.
//! - Hover adds ONLY a subtle glow (never opens on hover).
//! - Click Orb → morph to Pill with input focused. Collapse button or `Esc` → shrink back.
//! - Drag anywhere on Orb or Pill (`> 4 px` movement = drag; `<= 4 px` = click); persists pos.
//! - Zero animation while idle; respects Windows `SPI_GETCLIENTAREAANIMATION` (reduce motion).
//! - Excluded from screen capture via `WDA_EXCLUDEFROMCAPTURE`. Never offers `Switch to Full`.

#[cfg(windows)]
mod win32_impl {
    use std::{
        cell::RefCell,
        ffi::c_void,
        ptr::{null, null_mut},
        sync::mpsc::{self, Sender},
        thread,
        time::Instant,
    };

    use cosmic_text::{Align, Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache, Weight};
    use tiny_skia::{
        FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
        Pixmap, Point, RadialGradient, SpreadMode, Stroke, Transform,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
            WPARAM,
        },
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            GetDC, HDC, HGDIOBJ, ReleaseDC, SelectObject,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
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
    const TIMER_ANIM: usize = 2;
    const WDA_EXCLUDEFROMCAPTURE_VAL: u32 = 0x11;
    const CF_UNICODETEXT_VAL: u32 = 13;
    const SPI_GETCLIENTAREAANIMATION_VAL: u32 = 0x1042;

    // Exact logical sizes (matching approved Stitch workspace mockups)
    const ORB_SIZE: f32 = 48.0;
    const PILL_W: f32 = 420.0;
    const PILL_H: f32 = 52.0;
    const PANEL_H: f32 = 320.0;
    const PAD: f32 = 18.0;
    const CANVAS_W: f32 = PILL_W + PAD * 2.0; // 456 px logical (fixed!)
    const CANVAS_H: f32 = PANEL_H + 68.0 + PAD * 2.0; // 424 px logical (fixed, fits status + Panel)
    const MORPH_MS: f32 = 200.0;
    const DRAG_THRESHOLD_PX: i32 = 4;

    #[derive(Clone, Debug)]
    pub struct SurfaceRecent {
        pub title: String,
        pub meta: String,
        pub zero_calls: bool,
    }

    #[derive(Clone, Debug)]
    pub enum SurfaceEvent {
        Submit {
            text: String,
            target_hwnd: Option<isize>,
            target_title: String,
        },
        Stop,
        Resume,
        SwitchToAsk,
        ToggleDark(bool),
        OrbMoved {
            x: i32,
            y: i32,
        },
    }

    #[derive(Clone, Debug)]
    enum SurfaceCmd {
        OpenFromHotkey {
            target_hwnd: Option<isize>,
            target_title: String,
        },
        CollapseToOrb,
        SetStatus {
            state: SurfaceState,
            title: String,
            detail: String,
        },
        SetModel {
            label: String,
            is_local: bool,
        },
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
        pub fn set_status(
            &self,
            state: SurfaceState,
            title: impl Into<String>,
            detail: impl Into<String>,
        ) {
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

    /// Persistent GDI DIB + premultiplied RGBA Pixmap reused across every frame (zero churn).
    struct FrameCache {
        screen_dc: HDC,
        mem_dc: HDC,
        dib: HGDIOBJ,
        old_obj: HGDIOBJ,
        bits: *mut u8,
        pix: Pixmap,
        w: i32,
        h: i32,
    }

    impl FrameCache {
        fn new(w: i32, h: i32) -> Option<Self> {
            unsafe {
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
                let dib = CreateDIBSection(screen_dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if dib.is_null() || bits.is_null() {
                    DeleteDC(mem_dc);
                    ReleaseDC(null_mut(), screen_dc);
                    return None;
                }
                let old_obj = SelectObject(mem_dc, dib as HGDIOBJ);
                let pix = Pixmap::new(w as u32, h as u32)?;
                Some(Self {
                    screen_dc,
                    mem_dc,
                    dib: dib as HGDIOBJ,
                    old_obj,
                    bits: bits as *mut u8,
                    pix,
                    w,
                    h,
                })
            }
        }

        fn present(&mut self, hwnd: HWND, win_x: i32, win_y: i32) {
            unsafe {
                let out = std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize);
                for (src, dst) in self
                    .pix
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
                let dst_pt = POINT { x: win_x, y: win_y };
                let src_pt = POINT { x: 0, y: 0 };
                let size = SIZE {
                    cx: self.w,
                    cy: self.h,
                };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                UpdateLayeredWindow(
                    hwnd,
                    self.screen_dc,
                    &dst_pt,
                    &size,
                    self.mem_dc,
                    &src_pt,
                    0,
                    &blend,
                    ULW_ALPHA,
                );
            }
        }
    }

    impl Drop for FrameCache {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.mem_dc, self.old_obj);
                DeleteObject(self.dib);
                DeleteDC(self.mem_dc);
                ReleaseDC(null_mut(), self.screen_dc);
            }
        }
    }

    struct SurfaceStateInner {
        hwnd: HWND,
        rx: mpsc::Receiver<SurfaceCmd>,
        events: Sender<SurfaceEvent>,
        fonts: FontSystem,
        swash: SwashCache,
        cache: Option<FrameCache>,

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
        hovered: bool,
        status_title: String,
        status_detail: String,
        target_hwnd: Option<isize>,
        target_title: String,
        recents: Vec<SurfaceRecent>,

        // Single morph progress (0.0 = Orb, 1.0 = Pill, 2.0 = Panel)
        morph: f32,
        morph_from: f32,
        morph_to: f32,
        morph_start: Option<Instant>,
        animating: bool,

        // Anchored Orb position (top-left in physical screen coords)
        orb_pos: (i32, i32),
        dragging: bool,
        drag_moved: bool,
        drag_start_cursor: (i32, i32),
        drag_start_orb: (i32, i32),
        tracking_leave: bool,
        high_surrogate: Option<u16>,

        // Hit rects in physical px inside the fixed canvas
        hit_orb: Option<BoxF>,
        hit_shell: Option<BoxF>,
        hit_collapse: Option<BoxF>,
        hit_expand: Option<BoxF>,
        hit_stop: Option<BoxF>,
        hit_resume: Option<BoxF>,
        hit_theme: Option<BoxF>,
        hit_ask: Option<BoxF>,
        hit_input: Option<BoxF>,
        hit_recents: Vec<(BoxF, String)>,
    }

    thread_local! {
        static SURFACE: RefCell<Option<SurfaceStateInner>> = const { RefCell::new(None) };
    }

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

    fn work_area() -> RECT {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as *mut c_void, 0);
        }
        r
    }

    fn default_orb_pos() -> (i32, i32) {
        let wa = work_area();
        (wa.right - 92, wa.bottom - 96)
    }

    fn lerp(a: f32, b: f32, t: f32) -> f32 {
        a + (b - a) * t
    }

    fn ease_out_cubic(t: f32) -> f32 {
        let u = 1.0 - t.clamp(0.0, 1.0);
        1.0 - u * u * u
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

    /// Transparent stacked-depth Aries logo (no blue background tile — matches user's Stitch tweak).
    fn draw_aries_logo_transparent(pix: &mut Pixmap, x: f32, y: f32, size: f32, dark_fg: bool) {
        let s = size / 64.0;
        let xf = Transform::from_scale(s, s).post_translate(x, y);

        let mut inner_pb = PathBuilder::new();
        inner_pb.move_to(24.0, 44.0);
        inner_pb.cubic_to(24.0, 36.0, 27.0, 31.0, 32.0, 28.0);
        inner_pb.cubic_to(37.0, 31.0, 40.0, 36.0, 40.0, 44.0);
        if let Some(inner) = inner_pb.finish() {
            let mut sh = Paint::default();
            sh.set_color(rgba(0x03, 0x1d, 0x38, if dark_fg { 48 } else { 110 }));
            sh.anti_alias = true;
            pix.stroke_path(
                &inner,
                &sh,
                &Stroke {
                    width: 4.5,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                xf.post_translate(0.0, 1.4 * s),
                None,
            );

            let mut p = Paint::default();
            p.set_color(if dark_fg {
                rgba(0x33, 0x41, 0x55, 0xe8)
            } else {
                rgba(0xd4, 0xe8, 0xff, 0xf0)
            });
            p.anti_alias = true;
            pix.stroke_path(
                &inner,
                &p,
                &Stroke {
                    width: 4.0,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                xf,
                None,
            );
        }

        let mut outer_pb = PathBuilder::new();
        outer_pb.move_to(18.0, 44.0);
        outer_pb.cubic_to(18.0, 30.0, 23.0, 21.0, 32.0, 16.0);
        outer_pb.cubic_to(41.0, 21.0, 46.0, 30.0, 46.0, 44.0);
        if let Some(outer) = outer_pb.finish() {
            let mut sh = Paint::default();
            sh.set_color(rgba(0x02, 0x17, 0x2e, if dark_fg { 55 } else { 130 }));
            sh.anti_alias = true;
            pix.stroke_path(
                &outer,
                &sh,
                &Stroke {
                    width: 6.4,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                xf.post_translate(0.0, 2.0 * s),
                None,
            );

            let mut p = Paint::default();
            if dark_fg {
                p.set_color(rgba(0x1e, 0x29, 0x3b, 0xff));
            } else if let Some(shader) = LinearGradient::new(
                Point::from_xy(32.0, 15.0),
                Point::from_xy(32.0, 45.0),
                vec![
                    GradientStop::new(0.0, rgba(0xff, 0xff, 0xff, 0xff)),
                    GradientStop::new(0.7, rgba(0xf2, 0xf7, 0xff, 0xff)),
                    GradientStop::new(1.0, rgba(0xd4, 0xe6, 0xff, 0xff)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                p.shader = shader;
            } else {
                p.set_color(rgba(0xff, 0xff, 0xff, 0xff));
            }
            p.anti_alias = true;
            pix.stroke_path(
                &outer,
                &p,
                &Stroke {
                    width: 6.0,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                xf,
                None,
            );
        }

        let mut dot_pb = PathBuilder::new();
        dot_pb.push_circle(32.0, 43.0, 3.5);
        if let Some(dot) = dot_pb.finish() {
            let mut p = Paint::default();
            if dark_fg {
                p.set_color(rgba(0x1e, 0x29, 0x3b, 0xff));
            } else if let Some(shader) = RadialGradient::new(
                Point::from_xy(31.2, 42.0),
                0.0,
                Point::from_xy(32.0, 43.0),
                3.8,
                vec![
                    GradientStop::new(0.0, rgba(0xff, 0xff, 0xff, 0xff)),
                    GradientStop::new(1.0, rgba(0xb8, 0xd8, 0xff, 0xff)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                p.shader = shader;
            } else {
                p.set_color(rgba(0xff, 0xff, 0xff, 0xff));
            }
            p.anti_alias = true;
            pix.fill_path(&dot, &p, FillRule::Winding, xf, None);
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
        buf.set_size(Some(max_w), Some(line_h * 2.0));
        buf.set_text(
            text,
            &Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .weight(weight),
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
            &Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .weight(weight),
            Shaping::Advanced,
            Some(Align::Left),
        );
        buf.shape_until_scroll(fonts, false);
        buf.layout_runs().fold(0.0f32, |acc, r| acc.max(r.line_w))
    }

    fn draw_icon_expand(
        pix: &mut Pixmap,
        cx: f32,
        cy: f32,
        s: f32,
        is_panel: bool,
        col: tiny_skia::Color,
    ) {
        let mut pb = PathBuilder::new();
        let d = 4.2 * s;
        if is_panel {
            // Chevron up (back to Pill)
            pb.move_to(cx - d, cy + d * 0.45);
            pb.line_to(cx, cy - d * 0.55);
            pb.line_to(cx + d, cy + d * 0.45);
        } else {
            // Chevron down (open Panel)
            pb.move_to(cx - d, cy - d * 0.45);
            pb.line_to(cx, cy + d * 0.55);
            pb.line_to(cx + d, cy - d * 0.45);
        }
        if let Some(p) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(col);
            paint.anti_alias = true;
            pix.stroke_path(
                &p,
                &paint,
                &Stroke {
                    width: 1.6 * s,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    fn draw_icon_collapse(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, col: tiny_skia::Color) {
        let mut pb = PathBuilder::new();
        let d = 4.2 * s;
        pb.move_to(cx - d, cy);
        pb.line_to(cx + d, cy);
        if let Some(p) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(col);
            paint.anti_alias = true;
            pix.stroke_path(
                &p,
                &paint,
                &Stroke {
                    width: 1.6 * s,
                    line_cap: LineCap::Round,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glass_shell(
        pix: &mut Pixmap,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        s: f32,
        dark: bool,
        is_orb: bool,
        hovered: bool,
        edge: tiny_skia::Color,
        glow: (u8, u8, u8, u8),
        full_mode: bool,
    ) {
        // Soft ambient glow halo (gentle when idle, slightly stronger on hover)
        let hover_boost = if hovered { 1.45 } else { 1.0 };
        for (pad, alpha_mul) in [(10.0 * s, 0.22f32), (5.5 * s, 0.42), (2.2 * s, 0.65)] {
            if let Some(gp) = rounded_path(
                x - pad,
                y - pad + 1.5 * s,
                w + pad * 2.0,
                h + pad * 2.0,
                radius + pad,
            ) {
                let mut p = Paint::default();
                let a = ((glow.3 as f32) * alpha_mul * hover_boost).min(200.0) as u8;
                p.set_color(rgba(glow.0, glow.1, glow.2, a));
                p.anti_alias = true;
                pix.fill_path(&gp, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
        // Subtle contact shadow
        if let Some(sp) = rounded_path(x + 0.5 * s, y + 3.5 * s, w - 1.0 * s, h, radius + 0.5 * s) {
            let mut p = Paint::default();
            p.set_color(rgba(0, 0, 0, if dark { 78 } else { 28 }));
            p.anti_alias = true;
            pix.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
        }
        // Calm translucent slate-glass body (Stitch tweaked palette)
        if let Some(body) = rounded_path(x, y, w, h, radius) {
            let (top_c, bot_c) = if is_orb {
                if dark {
                    (rgba(0x60, 0x6c, 0x80, 0xd4), rgba(0x34, 0x3c, 0x4a, 0xe4))
                } else {
                    (rgba(0x64, 0x72, 0x88, 0xc8), rgba(0x40, 0x4a, 0x5c, 0xe0))
                }
            } else if dark {
                (rgba(0x34, 0x3b, 0x47, 0xe6), rgba(0x23, 0x28, 0x31, 0xe4))
            } else {
                (rgba(0xff, 0xff, 0xff, 0xec), rgba(0xf4, 0xf6, 0xfa, 0xe8))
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
            // Delicate top specular sheen
            let sheen_h = (h * 0.42).min(24.0 * s);
            if let Some(sheen) = rounded_path(
                x + 1.0 * s,
                y + 1.0 * s,
                w - 2.0 * s,
                sheen_h,
                (radius - 1.0 * s).max(0.0),
            ) && let Some(shader) = LinearGradient::new(
                Point::from_xy(x, y),
                Point::from_xy(x, y + sheen_h),
                vec![
                    GradientStop::new(0.0, rgba(255, 255, 255, if dark { 34 } else { 150 })),
                    GradientStop::new(1.0, rgba(255, 255, 255, 0)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let p = Paint {
                    shader,
                    anti_alias: true,
                    ..Default::default()
                };
                pix.fill_path(&sheen, &p, FillRule::Winding, Transform::identity(), None);
            }
            // Crisp glass rim
            let mut p = Paint::default();
            p.set_color(edge);
            p.anti_alias = true;
            pix.stroke_path(
                &body,
                &p,
                &Stroke {
                    width: if full_mode { 1.8 * s } else { 1.15 * s },
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
            // Inner hairline highlight
            if let Some(inner) = rounded_path(
                x + 1.3 * s,
                y + 1.3 * s,
                w - 2.6 * s,
                h - 2.6 * s,
                (radius - 1.3 * s).max(0.0),
            ) {
                let mut ip = Paint::default();
                ip.set_color(rgba(255, 255, 255, if dark { 28 } else { 130 }));
                ip.anti_alias = true;
                pix.stroke_path(
                    &inner,
                    &ip,
                    &Stroke {
                        width: 0.85 * s,
                        ..Default::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    impl SurfaceStateInner {
        fn ensure_cache(&mut self, s: f32) {
            let w = (CANVAS_W * s).round().max(1.0) as i32;
            let h = (CANVAS_H * s).round().max(1.0) as i32;
            if self.cache.as_ref().is_none_or(|c| c.w != w || c.h != h) {
                self.cache = FrameCache::new(w, h);
            }
        }

        fn expand_dirs(&self, s: f32) -> (bool, bool) {
            let wa = work_area();
            let orb_px = ORB_SIZE * s;
            let cx = self.orb_pos.0 as f32 + orb_px * 0.5;
            let cy = self.orb_pos.1 as f32 + orb_px * 0.5;
            let expand_left = cx > (wa.left + wa.right) as f32 * 0.5;
            let expand_up = cy + PANEL_H * s + 64.0 * s > wa.bottom as f32;
            (expand_left, expand_up)
        }

        fn canvas_origin(&self, s: f32) -> (i32, i32, f32, f32) {
            let (expand_left, expand_up) = self.expand_dirs(s);
            let orb_local_x = if expand_left {
                (CANVAS_W - PAD - ORB_SIZE) * s
            } else {
                PAD * s
            };
            let orb_local_y = if expand_up {
                (CANVAS_H - PAD - ORB_SIZE) * s
            } else {
                PAD * s
            };
            let win_x = self.orb_pos.0 - orb_local_x.round() as i32;
            let win_y = self.orb_pos.1 - orb_local_y.round() as i32;
            (win_x, win_y, orb_local_x, orb_local_y)
        }

        fn target_morph(&self) -> f32 {
            match self.form {
                SurfaceForm::Orb => 0.0,
                SurfaceForm::Pill => 1.0,
                SurfaceForm::Panel => 2.0,
            }
        }

        fn set_form(&mut self, next: SurfaceForm) {
            if self.form == next {
                return;
            }
            self.form = next;
            let to = self.target_morph();
            if animations_enabled() {
                self.morph_from = self.morph;
                self.morph_to = to;
                self.morph_start = Some(Instant::now());
                self.animating = true;
                unsafe {
                    SetTimer(self.hwnd, TIMER_ANIM, 16, None);
                }
            } else {
                self.morph = to;
                self.morph_from = to;
                self.morph_to = to;
                self.animating = false;
                unsafe {
                    KillTimer(self.hwnd, TIMER_ANIM);
                }
            }
            self.render_and_present();
        }

        fn tick_animation(&mut self) {
            let Some(start) = self.morph_start else {
                self.animating = false;
                unsafe { KillTimer(self.hwnd, TIMER_ANIM) };
                return;
            };
            let elapsed_ms = start.elapsed().as_secs_f32() * 1000.0;
            let t = (elapsed_ms / MORPH_MS).clamp(0.0, 1.0);
            let e = ease_out_cubic(t);
            self.morph = lerp(self.morph_from, self.morph_to, e);
            if t >= 1.0 {
                self.morph = self.morph_to;
                self.morph_start = None;
                self.animating = false;
                unsafe { KillTimer(self.hwnd, TIMER_ANIM) };
            }
            self.render_and_present();
        }

        fn render_and_present(&mut self) {
            let s = scale_for(self.hwnd);
            self.ensure_cache(s);
            let (win_x, win_y, orb_lx, orb_ly) = self.canvas_origin(s);
            let (expand_left, expand_up) = self.expand_dirs(s);

            let has_status = !matches!(self.state, SurfaceState::Idle | SurfaceState::Typing);
            let large_status = matches!(
                self.state,
                SurfaceState::Failed | SurfaceState::WaitingConfirmation
            );
            let status_h = if large_status {
                64.0
            } else if has_status {
                36.0
            } else {
                0.0
            };
            let pill_full_h = PILL_H + status_h;
            let panel_full_h = PANEL_H + status_h;

            // Smooth single-surface geometry interpolation from morph ∈ [0.0, 2.0]
            let p_pill = self.morph.clamp(0.0, 1.0);
            let p_panel = (self.morph - 1.0).clamp(0.0, 1.0);
            let bw = lerp(ORB_SIZE, PILL_W, p_pill) * s;
            let bh = if self.morph <= 1.0 {
                lerp(ORB_SIZE, pill_full_h, p_pill) * s
            } else {
                lerp(pill_full_h, panel_full_h, p_panel) * s
            };
            let orb_px = ORB_SIZE * s;
            let bx = if expand_left {
                orb_lx + orb_px - bw
            } else {
                orb_lx
            };
            let by = if expand_up {
                orb_ly + orb_px - bh
            } else {
                orb_ly
            };
            let radius = if self.morph <= 1.0 && !has_status {
                bh * 0.5
            } else {
                lerp(bh * 0.5, 20.0 * s, (p_panel + if has_status { 0.85 } else { 0.0 }).clamp(0.0, 1.0))
            };

            self.hit_orb = None;
            self.hit_shell = None;
            self.hit_collapse = None;
            self.hit_expand = None;
            self.hit_stop = None;
            self.hit_resume = None;
            self.hit_theme = None;
            self.hit_ask = None;
            self.hit_input = None;
            self.hit_recents.clear();

            let Some(mut cache) = self.cache.take() else {
                return;
            };
            cache.pix.fill(tiny_skia::Color::TRANSPARENT);

            let (fg_primary, fg_secondary, fg_muted, accent_c) = if self.dark {
                (
                    Color::rgb(0xe8, 0xec, 0xf2),
                    Color::rgb(0xc1, 0xc7, 0xd3),
                    Color::rgb(0x98, 0xa1, 0xb0),
                    rgba(0xa3, 0xc9, 0xff, 0xff),
                )
            } else {
                (
                    Color::rgb(0x19, 0x1c, 0x21),
                    Color::rgb(0x41, 0x47, 0x51),
                    Color::rgb(0x64, 0x74, 0x8b),
                    rgba(0x0f, 0x6c, 0xbd, 0xff),
                )
            };

            let glow = if self.full_mode || matches!(self.state, SurfaceState::Failed | SurfaceState::Stopped) {
                (0xdc, 0x26, 0x26, 86)
            } else if matches!(self.state, SurfaceState::WaitingConfirmation | SurfaceState::WaitingForUser | SurfaceState::Paused) {
                (0xd9, 0x77, 0x06, 80)
            } else if self.state == SurfaceState::Done {
                (0x16, 0xa3, 0x4a, 74)
            } else if matches!(self.state, SurfaceState::Planning | SurfaceState::Acting | SurfaceState::Typing)
                || self.focused
            {
                (0x4c, 0xc2, 0xff, 76)
            } else if self.dark {
                (0xe2, 0xe8, 0xf0, 34)
            } else {
                (0x64, 0x74, 0x8b, 38)
            };

            let is_orb_like = self.morph < 0.25;
            let edge = if self.full_mode || self.state == SurfaceState::Failed {
                rgba(0xef, 0x44, 0x44, 0xd4)
            } else if matches!(self.state, SurfaceState::WaitingConfirmation | SurfaceState::WaitingForUser | SurfaceState::Paused) {
                rgba(0xf5, 0x9e, 0x0b, 0xcc)
            } else if self.state == SurfaceState::Done {
                rgba(0x22, 0xc5, 0x5e, 0xc4)
            } else if self.focused || matches!(self.state, SurfaceState::Planning | SurfaceState::Acting) {
                accent_c
            } else if self.dark {
                rgba(0xe2, 0xe8, 0xf0, if self.hovered { 0x6b } else { 0x40 })
            } else if is_orb_like {
                rgba(0xff, 0xff, 0xff, if self.hovered { 0xff } else { 0xe0 })
            } else {
                rgba(0x94, 0xa3, 0xb8, if self.hovered { 0x80 } else { 0x52 })
            };

            draw_glass_shell(
                &mut cache.pix,
                bx,
                by,
                bw,
                bh,
                radius,
                s,
                self.dark,
                is_orb_like,
                self.hovered,
                edge,
                glow,
                self.full_mode,
            );

            // Always draw transparent stacked-depth Aries logo inside Orb/Pill!
            if is_orb_like {
                self.hit_orb = Some(BoxF { x: bx, y: by, w: bw, h: bh });
                let ls = 28.0 * s;
                draw_aries_logo_transparent(
                    &mut cache.pix,
                    bx + (bw - ls) * 0.5,
                    by + (bh - ls) * 0.5,
                    ls,
                    false,
                );
                if self.full_mode || self.state != SurfaceState::Idle {
                    let dot_col = if self.full_mode || self.state == SurfaceState::Failed {
                        rgba(0xef, 0x44, 0x44, 0xff)
                    } else if self.state == SurfaceState::Done {
                        rgba(0x22, 0xc5, 0x5e, 0xff)
                    } else if matches!(self.state, SurfaceState::Paused | SurfaceState::WaitingForUser | SurfaceState::WaitingConfirmation) {
                        rgba(0xf5, 0x9e, 0x0b, 0xff)
                    } else {
                        rgba(0x4c, 0xc2, 0xff, 0xff)
                    };
                    let mut pb = PathBuilder::new();
                    pb.push_circle(bx + bw - 8.5 * s, by + bh - 8.5 * s, 5.2 * s);
                    if let Some(p) = pb.finish() {
                        let mut pt = Paint::default();
                        pt.set_color(dot_col);
                        pt.anti_alias = true;
                        cache.pix.fill_path(&p, &pt, FillRule::Winding, Transform::identity(), None);
                    }
                }
            } else {
                self.hit_shell = Some(BoxF { x: bx, y: by, w: bw, h: bh });
                let top_h = PILL_H * s;
                let logo_sz = 24.0 * s;
                draw_aries_logo_transparent(
                    &mut cache.pix,
                    bx + 12.0 * s,
                    by + (top_h - logo_sz) * 0.5,
                    logo_sz,
                    !self.dark,
                );

                // Only populate controls once mostly expanded so text never clips mid-morph
                if self.morph > 0.72 {
                    let icon_col = if self.dark {
                        rgba(0xc8, 0xd0, 0xde, 0xff)
                    } else {
                        rgba(0x41, 0x47, 0x51, 0xff)
                    };
                    let btn_bg = if self.dark {
                        rgba(255, 255, 255, 18)
                    } else {
                        rgba(100, 116, 139, 24)
                    };

                    // Collapse button (shrinks straight back to Orb)
                    let btn_sz = 26.0 * s;
                    let col_x = bx + bw - 10.0 * s - btn_sz;
                    let btn_y = by + (top_h - btn_sz) * 0.5;
                    if let Some(cp) = rounded_path(col_x, btn_y, btn_sz, btn_sz, btn_sz * 0.5) {
                        let mut p = Paint::default();
                        p.set_color(btn_bg);
                        p.anti_alias = true;
                        cache.pix.fill_path(&cp, &p, FillRule::Winding, Transform::identity(), None);
                    }
                    draw_icon_collapse(&mut cache.pix, col_x + btn_sz * 0.5, btn_y + btn_sz * 0.5, s, icon_col);
                    self.hit_collapse = Some(BoxF { x: col_x, y: btn_y, w: btn_sz, h: btn_sz });

                    // Expand / Collapse Panel button
                    let ex_x = col_x - 4.0 * s - btn_sz;
                    if let Some(ep) = rounded_path(ex_x, btn_y, btn_sz, btn_sz, btn_sz * 0.5) {
                        let mut p = Paint::default();
                        p.set_color(btn_bg);
                        p.anti_alias = true;
                        cache.pix.fill_path(&ep, &p, FillRule::Winding, Transform::identity(), None);
                    }
                    draw_icon_expand(
                        &mut cache.pix,
                        ex_x + btn_sz * 0.5,
                        btn_y + btn_sz * 0.5,
                        s,
                        self.form == SurfaceForm::Panel,
                        icon_col,
                    );
                    self.hit_expand = Some(BoxF { x: ex_x, y: btn_y, w: btn_sz, h: btn_sz });

                    let mut right_edge = ex_x - 6.0 * s;

                    // Stop button when active
                    let show_stop = matches!(
                        self.state,
                        SurfaceState::Planning
                            | SurfaceState::Acting
                            | SurfaceState::WaitingConfirmation
                            | SurfaceState::WaitingForUser
                            | SurfaceState::Paused
                            | SurfaceState::Failed
                    );
                    if show_stop {
                        let sb_w = 48.0 * s;
                        let sb_h = 26.0 * s;
                        let sb_x = right_edge - sb_w;
                        let sb_y = by + (top_h - sb_h) * 0.5;
                        if let Some(sp) = rounded_path(sb_x, sb_y, sb_w, sb_h, sb_h * 0.5) {
                            let mut p = Paint::default();
                            p.set_color(rgba(0xdc, 0x26, 0x26, if self.dark { 0x42 } else { 0x22 }));
                            p.anti_alias = true;
                            cache.pix.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
                        }
                        draw_text(
                            &mut cache.pix,
                            &mut self.fonts,
                            &mut self.swash,
                            "Stop",
                            sb_x + 11.0 * s,
                            sb_y + 5.0 * s,
                            sb_w,
                            11.5 * s,
                            Weight::SEMIBOLD,
                            if self.dark { Color::rgb(0xfc, 0xa5, 0xa5) } else { Color::rgb(0xb9, 0x1c, 0x1c) },
                        );
                        self.hit_stop = Some(BoxF { x: sb_x, y: sb_y, w: sb_w, h: sb_h });
                        right_edge = sb_x - 6.0 * s;
                    }

                    // Concise model label (only when Pill is idle/typing so input stays roomy)
                    if !show_stop {
                        let label = if self.model_label.len() > 14 {
                            self.model_label.chars().take(13).collect::<String>() + "…"
                        } else {
                            self.model_label.clone()
                        };
                        let mw = measure_text(&mut self.fonts, &label, 10.5 * s, Weight::NORMAL);
                        let mx = right_edge - mw - 4.0 * s;
                        draw_text(
                            &mut cache.pix,
                            &mut self.fonts,
                            &mut self.swash,
                            &label,
                            mx,
                            by + 19.5 * s,
                            mw + 8.0 * s,
                            10.5 * s,
                            Weight::NORMAL,
                            fg_muted,
                        );
                        right_edge = mx - 8.0 * s;
                    }

                    // Full mode indicator badge
                    if self.full_mode {
                        let fw = 40.0 * s;
                        let fh = 20.0 * s;
                        let fx = right_edge - fw;
                        let fy = by + (top_h - fh) * 0.5;
                        if let Some(fp) = rounded_path(fx, fy, fw, fh, fh * 0.5) {
                            let mut p = Paint::default();
                            p.set_color(rgba(0xdc, 0x26, 0x26, 0x38));
                            cache.pix.fill_path(&fp, &p, FillRule::Winding, Transform::identity(), None);
                        }
                        draw_text(
                            &mut cache.pix,
                            &mut self.fonts,
                            &mut self.swash,
                            "FULL",
                            fx + 7.0 * s,
                            fy + 3.0 * s,
                            fw,
                            9.5 * s,
                            Weight::BOLD,
                            Color::rgb(0xf8, 0x71, 0x71),
                        );
                        right_edge = fx - 6.0 * s;
                    }

                    // Text input region + live blinking caret
                    let ix = bx + 44.0 * s;
                    let iw = (right_edge - ix).max(80.0 * s);
                    self.hit_input = Some(BoxF { x: ix, y: by, w: iw, h: top_h });
                    let iy = by + 16.5 * s;
                    if self.text.is_empty() {
                        draw_text(
                            &mut cache.pix,
                            &mut self.fonts,
                            &mut self.swash,
                            "Ask Aries…",
                            ix,
                            iy,
                            iw,
                            13.5 * s,
                            Weight::NORMAL,
                            fg_muted,
                        );
                    } else {
                        draw_text(
                            &mut cache.pix,
                            &mut self.fonts,
                            &mut self.swash,
                            &self.text,
                            ix,
                            iy,
                            iw,
                            13.5 * s,
                            Weight::NORMAL,
                            fg_primary,
                        );
                    }
                    if self.focused && self.caret_visible {
                        let byte_pos = char_to_byte(&self.text, self.caret);
                        let cx = ix + measure_text(&mut self.fonts, &self.text[..byte_pos], 13.5 * s, Weight::NORMAL);
                        if cx <= ix + iw + 2.0 * s {
                            let mut pb = PathBuilder::new();
                            pb.move_to(cx, by + 15.5 * s);
                            pb.line_to(cx, by + top_h - 15.5 * s);
                            if let Some(p) = pb.finish() {
                                let mut cp = Paint::default();
                                cp.set_color(accent_c);
                                cache.pix.stroke_path(
                                    &p,
                                    &cp,
                                    &Stroke { width: 1.7 * s, ..Default::default() },
                                    Transform::identity(),
                                    None,
                                );
                            }
                        }
                    }

                    // Status strip (when not Idle/Typing)
                    let mut body_y = by + top_h;
                    if has_status {
                        let mut div = PathBuilder::new();
                        div.move_to(bx + 12.0 * s, body_y);
                        div.line_to(bx + bw - 12.0 * s, body_y);
                        if let Some(dp) = div.finish() {
                            let mut p = Paint::default();
                            p.set_color(rgba(255, 255, 255, if self.dark { 22 } else { 110 }));
                            cache.pix.stroke_path(&dp, &p, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
                        }
                        let sh = status_h * s;
                        let tx = bx + 16.0 * s;
                        let max_tw = bw - 104.0 * s;
                        if large_status {
                            draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, &self.status_title, tx, body_y + 9.0 * s, max_tw, 12.0 * s, Weight::SEMIBOLD, fg_primary);
                            draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, &self.status_detail, tx, body_y + 27.0 * s, max_tw, 10.5 * s, Weight::NORMAL, fg_secondary);
                        } else {
                            let line = if self.status_detail.is_empty() {
                                self.status_title.clone()
                            } else {
                                format!("{} · {}", self.status_title, self.status_detail)
                            };
                            draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, &line, tx, body_y + 10.5 * s, max_tw, 11.5 * s, Weight::MEDIUM, fg_primary);
                        }
                        if self.state == SurfaceState::Paused {
                            let rb_w = 64.0 * s;
                            let rb_h = 24.0 * s;
                            let rb_x = bx + bw - 14.0 * s - rb_w;
                            let rb_y = body_y + (sh - rb_h) * 0.5;
                            if let Some(rp) = rounded_path(rb_x, rb_y, rb_w, rb_h, rb_h * 0.5) {
                                let mut p = Paint::default();
                                p.set_color(accent_c);
                                cache.pix.fill_path(&rp, &p, FillRule::Winding, Transform::identity(), None);
                            }
                            draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, "Resume", rb_x + 10.0 * s, rb_y + 4.5 * s, rb_w, 11.0 * s, Weight::SEMIBOLD, if self.dark { Color::rgb(0x06, 0x14, 0x20) } else { Color::rgb(0xff, 0xff, 0xff) });
                            self.hit_resume = Some(BoxF { x: rb_x, y: rb_y, w: rb_w, h: rb_h });
                        }
                        body_y += sh;
                    }

                    // Panel body (drawn smoothly once morph > 1.55)
                    if self.morph > 1.55 && bh - (body_y - by) > 120.0 * s {
                        let py = body_y + 10.0 * s;
                        let px = bx + 14.0 * s;
                        let pw = bw - 28.0 * s;

                        // Quick settings strip (compact, calm, NEVER offers Switch to Full)
                        let qs_h = 36.0 * s;
                        if let Some(qp) = rounded_path(px, py, pw, qs_h, 11.0 * s) {
                            let mut p = Paint::default();
                            p.set_color(if self.dark { rgba(0x3a, 0x41, 0x4e, 0xaa) } else { rgba(255, 255, 255, 0xc8) });
                            cache.pix.fill_path(&qp, &p, FillRule::Winding, Transform::identity(), None);
                        }
                        let tb_w = 56.0 * s;
                        let tb_h = 24.0 * s;
                        let tb_x = px + 6.0 * s;
                        let tb_y = py + (qs_h - tb_h) * 0.5;
                        if let Some(tp) = rounded_path(tb_x, tb_y, tb_w, tb_h, tb_h * 0.5) {
                            let mut p = Paint::default();
                            p.set_color(if self.dark { rgba(255, 255, 255, 26) } else { rgba(100, 116, 139, 28) });
                            cache.pix.fill_path(&tp, &p, FillRule::Winding, Transform::identity(), None);
                        }
                        let theme_lbl = if self.dark { "Dark" } else { "Light" };
                        let theme_lbl_w = measure_text(&mut self.fonts, theme_lbl, 11.0 * s, Weight::SEMIBOLD);
                        draw_text(
                            &mut cache.pix,
                            &mut self.fonts,
                            &mut self.swash,
                            theme_lbl,
                            tb_x + (tb_w - theme_lbl_w) * 0.5,
                            tb_y + 4.5 * s,
                            tb_w,
                            11.0 * s,
                            Weight::SEMIBOLD,
                            fg_primary,
                        );
                        self.hit_theme = Some(BoxF { x: tb_x, y: tb_y, w: tb_w, h: tb_h });

                        if self.full_mode {
                            let ab_w = 92.0 * s;
                            let ab_h = 24.0 * s;
                            let ab_x = px + pw - 6.0 * s - ab_w;
                            let ab_y = py + (qs_h - ab_h) * 0.5;
                            if let Some(ap) = rounded_path(ab_x, ab_y, ab_w, ab_h, ab_h * 0.5) {
                                let mut p = Paint::default();
                                p.set_color(rgba(0xdc, 0x26, 0x26, 0x45));
                                cache.pix.fill_path(&ap, &p, FillRule::Winding, Transform::identity(), None);
                            }
                            draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, "Switch to Ask", ab_x + 9.0 * s, ab_y + 4.5 * s, ab_w, 10.5 * s, Weight::SEMIBOLD, Color::rgb(0xfc, 0xa5, 0xa5));
                            self.hit_ask = Some(BoxF { x: ab_x, y: ab_y, w: ab_w, h: ab_h });
                        } else {
                            draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, "Ask mode (safe)", px + pw - 96.0 * s, py + 11.0 * s, 90.0 * s, 10.5 * s, Weight::SEMIBOLD, if self.dark { Color::rgb(0x6f, 0xd9, 0x8a) } else { Color::rgb(0x13, 0x73, 0x33) });
                        }

                        // Recent requests list
                        let mut ry = py + qs_h + 12.0 * s;
                        draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, "Recent requests", px + 2.0 * s, ry, pw, 11.0 * s, Weight::SEMIBOLD, fg_secondary);
                        ry += 20.0 * s;
                        if self.recents.is_empty() {
                            draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, "No recent commands recorded yet.", px + 2.0 * s, ry + 6.0 * s, pw, 11.0 * s, Weight::NORMAL, fg_muted);
                        } else {
                            for item in self.recents.iter().take(4) {
                                let rh = 38.0 * s;
                                if ry + rh > by + bh - 26.0 * s {
                                    break;
                                }
                                if let Some(rp) = rounded_path(px, ry, pw, rh, 10.0 * s) {
                                    let mut p = Paint::default();
                                    p.set_color(if self.dark { rgba(0x3a, 0x41, 0x4e, 0x88) } else { rgba(255, 255, 255, 0xb8) });
                                    cache.pix.fill_path(&rp, &p, FillRule::Winding, Transform::identity(), None);
                                }
                                draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, &item.title, px + 10.0 * s, ry + 5.0 * s, pw - 20.0 * s, 11.5 * s, Weight::SEMIBOLD, fg_primary);
                                let meta_c = if item.zero_calls {
                                    if self.dark { Color::rgb(0x6f, 0xd9, 0x8a) } else { Color::rgb(0x13, 0x73, 0x33) }
                                } else {
                                    fg_muted
                                };
                                draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, &item.meta, px + 10.0 * s, ry + 20.0 * s, pw - 20.0 * s, 10.0 * s, Weight::NORMAL, meta_c);
                                self.hit_recents.push((BoxF { x: px, y: ry, w: pw, h: rh }, item.title.clone()));
                                ry += rh + 6.0 * s;
                            }
                        }
                        draw_text(&mut cache.pix, &mut self.fonts, &mut self.swash, "Drag bar to move · Esc shrinks · Ctrl+Alt+S stops", px + 2.0 * s, by + bh - 22.0 * s, pw, 9.8 * s, Weight::NORMAL, fg_muted);
                    }
                }
            }

            if !self.animating {
                let tag = match self.form {
                    SurfaceForm::Orb => "orb",
                    SurfaceForm::Pill => "pill",
                    SurfaceForm::Panel => "panel",
                };
                dump_pixmap_if_requested(&cache.pix, tag);
            }
            cache.present(self.hwnd, win_x, win_y);
            self.cache = Some(cache);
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
            self.set_no_activate(false);
            self.focused = true;
            self.caret_visible = true;
            self.set_form(if self.form == SurfaceForm::Panel {
                SurfaceForm::Panel
            } else {
                SurfaceForm::Pill
            });
            unsafe {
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

        fn collapse_to_orb(&mut self, restore_focus: bool) {
            unsafe {
                KillTimer(self.hwnd, TIMER_CARET);
            }
            let prev = self.target_hwnd;
            self.focused = false;
            self.caret_visible = false;
            self.set_no_activate(true);
            self.set_form(SurfaceForm::Orb);
            if restore_focus && let Some(raw) = prev {
                unsafe {
                    if IsWindow(raw as HWND) != 0 {
                        SetForegroundWindow(raw as HWND);
                    }
                }
            }
        }

        fn step_back(&mut self) {
            if self.form == SurfaceForm::Panel {
                self.set_form(SurfaceForm::Pill);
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
                self.set_form(SurfaceForm::Pill);
            } else {
                self.render_and_present();
            }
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
            with_state(|st| match cmd {
                SurfaceCmd::OpenFromHotkey {
                    target_hwnd,
                    target_title,
                } => {
                    if target_hwnd.is_some() {
                        st.target_hwnd = target_hwnd;
                        st.target_title = target_title;
                    }
                    if matches!(st.state, SurfaceState::Done | SurfaceState::Stopped) {
                        st.state = SurfaceState::Idle;
                        st.status_title = "Ready".into();
                        st.status_detail.clear();
                    }
                    st.focus_input();
                }
                SurfaceCmd::CollapseToOrb => st.collapse_to_orb(false),
                SurfaceCmd::SetStatus {
                    state,
                    title,
                    detail,
                } => {
                    st.state = state;
                    st.status_title = title;
                    st.status_detail = detail;
                    if matches!(
                        state,
                        SurfaceState::Failed
                            | SurfaceState::WaitingConfirmation
                            | SurfaceState::WaitingForUser
                            | SurfaceState::Paused
                    ) && st.form == SurfaceForm::Orb
                    {
                        st.set_form(SurfaceForm::Pill);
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
            });
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            wnd_proc_inner(hwnd, msg, wp, lp)
        }))
        .unwrap_or(0)
    }

    fn wnd_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_APP_CMD => {
                process_pending_cmds();
                0
            }
            WM_MOUSEACTIVATE => {
                let is_orb = SURFACE
                    .with(|slot| {
                        slot.try_borrow()
                            .ok()
                            .and_then(|s| s.as_ref().map(|st| st.form == SurfaceForm::Orb))
                    })
                    .unwrap_or(true);
                if is_orb {
                    MA_NOACTIVATE as LRESULT
                } else {
                    MA_ACTIVATE as LRESULT
                }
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
                    // Hover ONLY adds a slight glow — never opens the Pill on hover!
                    if !st.hovered && !st.dragging {
                        st.hovered = true;
                        st.render_and_present();
                    }
                    if st.dragging {
                        let mut pt = POINT::default();
                        unsafe { GetCursorPos(&mut pt) };
                        let dx = pt.x - st.drag_start_cursor.0;
                        let dy = pt.y - st.drag_start_cursor.1;
                        if dx.abs() > DRAG_THRESHOLD_PX || dy.abs() > DRAG_THRESHOLD_PX {
                            st.drag_moved = true;
                        }
                        if st.drag_moved {
                            let s = scale_for(hwnd);
                            let wa = work_area();
                            let orb_px = (ORB_SIZE * s).round() as i32;
                            let nx = (st.drag_start_orb.0 + dx)
                                .clamp(wa.left, (wa.right - orb_px).max(wa.left));
                            let ny = (st.drag_start_orb.1 + dy)
                                .clamp(wa.top, (wa.bottom - orb_px).max(wa.top));
                            st.orb_pos = (nx, ny);
                            let (wx, wy, _, _) = st.canvas_origin(s);
                            unsafe {
                                SetWindowPos(
                                    hwnd,
                                    HWND_TOPMOST,
                                    wx,
                                    wy,
                                    0,
                                    0,
                                    SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                        }
                    }
                });
                0
            }
            WM_MOUSELEAVE_MSG => {
                with_state(|st| {
                    st.tracking_leave = false;
                    if st.hovered {
                        st.hovered = false;
                        st.render_and_present();
                    }
                });
                0
            }
            WM_LBUTTONDOWN => {
                let lx = (lp as i16) as f32;
                let ly = ((lp >> 16) as i16) as f32;
                with_state(|st| {
                    if st.hit_collapse.is_some_and(|b| b.contains(lx, ly)) {
                        st.collapse_to_orb(true);
                        return;
                    }
                    if st.hit_expand.is_some_and(|b| b.contains(lx, ly)) {
                        st.set_form(if st.form == SurfaceForm::Panel {
                            SurfaceForm::Pill
                        } else {
                            SurfaceForm::Panel
                        });
                        return;
                    }
                    if st.hit_stop.is_some_and(|b| b.contains(lx, ly)) {
                        let _ = st.events.send(SurfaceEvent::Stop);
                        return;
                    }
                    if st.hit_resume.is_some_and(|b| b.contains(lx, ly)) {
                        let _ = st.events.send(SurfaceEvent::Resume);
                        return;
                    }
                    if st.hit_theme.is_some_and(|b| b.contains(lx, ly)) {
                        st.dark = !st.dark;
                        let _ = st.events.send(SurfaceEvent::ToggleDark(st.dark));
                        st.render_and_present();
                        return;
                    }
                    if st.hit_ask.is_some_and(|b| b.contains(lx, ly)) {
                        let _ = st.events.send(SurfaceEvent::SwitchToAsk);
                        return;
                    }
                    if let Some((_, title)) = st
                        .hit_recents
                        .iter()
                        .find(|(b, _)| b.contains(lx, ly))
                        .cloned()
                    {
                        st.submit_text(title);
                        return;
                    }
                    if st.hit_input.is_some_and(|b| b.contains(lx, ly)) {
                        // Allow dragging on the Pill header too if moved > 4 px, else focus input.
                        let mut pt = POINT::default();
                        unsafe { GetCursorPos(&mut pt) };
                        st.dragging = true;
                        st.drag_moved = false;
                        st.drag_start_cursor = (pt.x, pt.y);
                        st.drag_start_orb = st.orb_pos;
                        unsafe { SetCapture(hwnd) };
                        return;
                    }
                    if st.hit_orb.is_some_and(|b| b.contains(lx, ly))
                        || st.hit_shell.is_some_and(|b| b.contains(lx, ly))
                    {
                        let mut pt = POINT::default();
                        unsafe { GetCursorPos(&mut pt) };
                        st.dragging = true;
                        st.drag_moved = false;
                        st.drag_start_cursor = (pt.x, pt.y);
                        st.drag_start_orb = st.orb_pos;
                        unsafe { SetCapture(hwnd) };
                    }
                });
                0
            }
            WM_LBUTTONUP => {
                with_state(|st| {
                    if st.dragging {
                        unsafe { ReleaseCapture() };
                        st.dragging = false;
                        if st.drag_moved {
                            let _ = st.events.send(SurfaceEvent::OrbMoved {
                                x: st.orb_pos.0,
                                y: st.orb_pos.1,
                            });
                            st.render_and_present();
                        } else if st.form == SurfaceForm::Orb {
                            // Capture whatever window was previously active before focusing Pill
                            let prev = unsafe { GetForegroundWindow() };
                            if !prev.is_null() && prev != hwnd {
                                let raw = prev as isize;
                                if !crate::desktop::win32::is_own_window_id(&format!(
                                    "0x{:x}",
                                    raw as usize
                                )) {
                                    let mut buf = [0u16; 256];
                                    let len = unsafe {
                                        GetWindowTextW(prev, buf.as_mut_ptr(), buf.len() as i32)
                                    };
                                    st.target_hwnd = Some(raw);
                                    st.target_title = if len > 0 {
                                        String::from_utf16_lossy(&buf[..len as usize])
                                    } else {
                                        String::new()
                                    };
                                }
                            }
                            st.focus_input();
                        } else {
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
                        VK_ESCAPE => {
                            if matches!(
                                st.state,
                                SurfaceState::Planning
                                    | SurfaceState::Acting
                                    | SurfaceState::WaitingForUser
                                    | SurfaceState::Paused
                                    | SurfaceState::WaitingConfirmation
                            ) {
                                let _ = st.events.send(SurfaceEvent::Stop);
                            } else {
                                st.step_back();
                            }
                        }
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
                            if st.caret < st.text.chars().count() {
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
                    if let Some(c) = ch
                        && !c.is_control()
                    {
                        let bi = char_to_byte(&st.text, st.caret);
                        st.text.insert(bi, c);
                        st.caret += 1;
                        st.caret_visible = true;
                        if matches!(
                            st.state,
                            SurfaceState::Idle | SurfaceState::Done | SurfaceState::Stopped
                        ) {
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
                    } else if wp == TIMER_ANIM {
                        st.tick_animation();
                    }
                });
                0
            }
            WM_DESTROY => {
                unsafe {
                    KillTimer(hwnd, TIMER_CARET);
                    KillTimer(hwnd, TIMER_ANIM);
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
                    let _ = ready_tx.send(None);
                    return;
                }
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
                    CANVAS_W as i32,
                    CANVAS_H as i32,
                    null_mut(),
                    null_mut(),
                    hmod,
                    null(),
                );
                if hwnd.is_null() {
                    let _ = ready_tx.send(None);
                    return;
                }
                SetPropW(
                    hwnd,
                    crate::desktop::win32::PILL_PROPERTY,
                    1usize as windows_sys::Win32::Foundation::HANDLE,
                );
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE_VAL);
                let _ = ready_tx.send(Some(hwnd as isize));

                let fonts = crate::overlay::render::font_system();
                let mut inner = SurfaceStateInner {
                    hwnd,
                    rx,
                    events,
                    fonts,
                    swash: SwashCache::new(),
                    cache: None,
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
                    hovered: false,
                    status_title: "Ready".into(),
                    status_detail: String::new(),
                    target_hwnd: None,
                    target_title: String::new(),
                    recents: init.recents,
                    morph: 0.0,
                    morph_from: 0.0,
                    morph_to: 0.0,
                    morph_start: None,
                    animating: false,
                    orb_pos,
                    dragging: false,
                    drag_moved: false,
                    drag_start_cursor: (0, 0),
                    drag_start_orb: orb_pos,
                    tracking_leave: false,
                    high_surrogate: None,
                    hit_orb: None,
                    hit_shell: None,
                    hit_collapse: None,
                    hit_expand: None,
                    hit_stop: None,
                    hit_resume: None,
                    hit_theme: None,
                    hit_ask: None,
                    hit_input: None,
                    hit_recents: Vec::new(),
                };
                inner.render_and_present();
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                SURFACE.with_borrow_mut(|slot| *slot = Some(inner));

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
