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
//! - Calm ~25 fps Aries constellation drift while Orb is shown; paused when morphed or when
//!   Windows `SPI_GETCLIENTAREAANIMATION` (reduce motion) is disabled.
//! - Excluded from screen capture via `WDA_EXCLUDEFROMCAPTURE`. Never offers `Switch to Full`.

#[cfg(windows)]
mod win32_impl {
    use std::{
        cell::RefCell,
        f32::consts::PI,
        ffi::c_void,
        ptr::{null, null_mut},
        sync::{
            Arc,
            mpsc::{self, Sender},
        },
        thread,
        time::Instant,
    };

    use cosmic_text::{
        Align, Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache, Weight,
    };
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
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
            HDC, HGDIOBJ, ReleaseDC, SelectObject,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                GetFocus, GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
                VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT,
                VK_RETURN, VK_RIGHT, VK_UP,
            },
            WindowsAndMessaging::*,
        },
    };

    use crate::{
        audio::{AudioMeter, AudioMeterSnapshot, METER_BANDS},
        ui::{SurfaceForm, SurfaceState, heard_line::LiveCaption, state::MicState},
    };

    const CLASS_NAME: &[u16] = &[
        b'A' as u16,
        b'r' as u16,
        b'i' as u16,
        b'e' as u16,
        b's' as u16,
        b'.' as u16,
        b'C' as u16,
        b'o' as u16,
        b'm' as u16,
        b'm' as u16,
        b'a' as u16,
        b'n' as u16,
        b'd' as u16,
        b'S' as u16,
        b'u' as u16,
        b'r' as u16,
        b'f' as u16,
        b'a' as u16,
        b'c' as u16,
        b'e' as u16,
        0,
    ];
    const WM_APP_CMD: u32 = WM_APP + 41;
    const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
    const TIMER_CARET: usize = 1;
    const TIMER_ANIM: usize = 2;
    const TIMER_ORB_ANIM: usize = 3;
    const TIMER_WAVE: usize = 4;
    const ORB_ANIM_MS: u32 = 40; // ~25 fps liquid-glass constellation drift (only while Orb is visible)
    const WAVE_ANIM_MS: u32 = 16; // ~60 Hz live pill waveform refresh (only while mic wave state active)
    const WAVE_BARS: usize = 24;
    const WAVE_STALE_MS: u64 = 250;
    const WDA_EXCLUDEFROMCAPTURE_VAL: u32 = 0x11;
    const CF_UNICODETEXT_VAL: u32 = 13;
    const SPI_GETCLIENTAREAANIMATION_VAL: u32 = 0x1042;

    // Sleek compact capsule sizes matching user's reference screenshots
    const ORB_SIZE: f32 = 38.0;
    const PILL_W: f32 = 364.0;
    const PILL_H: f32 = 42.0;
    const PANEL_H: f32 = 332.0;
    const PAD: f32 = 22.0;
    const CANVAS_W: f32 = PILL_W + PAD * 2.0; // 408 px logical (fixed!)
    const CANVAS_H: f32 = PANEL_H + 68.0 + PAD * 2.0; // 444 px logical (fixed, fits status + Panel)
    const MORPH_MS: f32 = 200.0;
    const DRAG_THRESHOLD_PX: i32 = 4;

    #[derive(Clone, Debug)]
    pub struct SurfaceRecent {
        pub title: String,
        pub meta: String,
        pub zero_calls: bool,
    }

    /// Compact title-bar-less confirmation card rendered beneath the Orb or Pill.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct SurfaceConfirm {
        pub title: String,
        pub reason: String,
        pub password_refused: bool,
        pub remaining_seconds: u32,
    }

    #[derive(Clone, Debug)]
    pub enum SurfaceEvent {
        Submit {
            text: String,
            target_hwnd: Option<isize>,
            target_title: String,
        },
        ToggleMic,
        Stop,
        Resume,
        SwitchToAsk,
        ToggleDark(bool),
        ConfirmAllow,
        ConfirmDeny,
        NewSession,
        DismissReply,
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
        SetMicState(MicState),
        AttachAudioMeter(Arc<AudioMeter>),
        SetLiveCaption {
            final_text: String,
            interim_text: String,
        },
        SetRecents(Vec<SurfaceRecent>),
        SetSessionLabel(String),
        SetConfirm(Option<SurfaceConfirm>),
        SetReply(Option<String>),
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
        pub fn set_mic_state(&self, state: MicState) {
            let _ = self.tx.send(SurfaceCmd::SetMicState(state));
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn attach_audio_meter(&self, meter: Arc<AudioMeter>) {
            let _ = self.tx.send(SurfaceCmd::AttachAudioMeter(meter));
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_live_caption(
            &self,
            final_text: impl Into<String>,
            interim_text: impl Into<String>,
        ) {
            let _ = self.tx.send(SurfaceCmd::SetLiveCaption {
                final_text: final_text.into(),
                interim_text: interim_text.into(),
            });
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
        pub fn set_session_label(&self, label: impl Into<String>) {
            let _ = self.tx.send(SurfaceCmd::SetSessionLabel(label.into()));
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_confirm(&self, confirm: Option<SurfaceConfirm>) {
            let _ = self.tx.send(SurfaceCmd::SetConfirm(confirm));
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_APP_CMD, 0, 0);
            }
        }
        pub fn set_reply(&self, reply: Option<String>) {
            let _ = self.tx.send(SurfaceCmd::SetReply(reply));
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
        pub session_label: String,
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
                let dib =
                    CreateDIBSection(screen_dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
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
        mic_state: MicState,
        audio_meter: Option<Arc<AudioMeter>>,
        wave_bars: [f32; WAVE_BARS],
        wave_epoch: Instant,
        wave_timer_on: bool,
        live_caption: LiveCaption,
        caption_sure: String,
        caption_unsure: String,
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
        session_label: String,
        confirm: Option<SurfaceConfirm>,
        reply_text: Option<String>,
        user_collapsed: bool,

        // Single morph progress (0.0 = Orb, 1.0 = Pill, 2.0 = Panel)
        morph: f32,
        morph_from: f32,
        morph_to: f32,
        morph_start: Option<Instant>,
        animating: bool,
        orb_epoch: Instant,

        // Anchored Orb position (top-left in physical screen coords)
        orb_pos: (i32, i32),
        // Exact (expand_left, expand_up) matching the currently rendered bitmap,
        // locked during drag so the window never flips sides mid-drag.
        rendered_expand: (bool, bool),
        dragging: bool,
        drag_moved: bool,
        drag_start_cursor: (i32, i32),
        drag_start_orb: (i32, i32),
        tracking_leave: bool,
        high_surrogate: Option<u16>,
        history: crate::ui::status_bar::CommandHistory,

        // Hit rects in physical px inside the fixed canvas
        hit_orb: Option<BoxF>,
        hit_orb_mic: Option<BoxF>,
        hit_shell: Option<BoxF>,
        hit_collapse: Option<BoxF>,
        hit_pill_mic: Option<BoxF>,
        hit_stop: Option<BoxF>,
        hit_resume: Option<BoxF>,
        hit_theme: Option<BoxF>,
        hit_ask: Option<BoxF>,
        hit_input: Option<BoxF>,
        hit_recents: Vec<(BoxF, String)>,
        hit_confirm_allow: Option<BoxF>,
        hit_confirm_deny: Option<BoxF>,
        hit_new_session: Option<BoxF>,
        hit_reply: Option<BoxF>,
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

    /// Render the official unchanged `assets/aries.ico.svg` (transparent stacked-depth Aries logo)
    /// via `resvg`, falling back to the vector path only if SVG parsing fails.
    fn draw_aries_logo_transparent(pix: &mut Pixmap, x: f32, y: f32, size: f32, dark_fg: bool) {
        static OFFICIAL_LOGO: std::sync::OnceLock<Option<resvg::usvg::Tree>> =
            std::sync::OnceLock::new();
        if !dark_fg
            && let Some(tree) = OFFICIAL_LOGO.get_or_init(|| {
                let opt = resvg::usvg::Options::default();
                resvg::usvg::Tree::from_data(include_bytes!("../../assets/aries.ico.svg"), &opt)
                    .ok()
            })
        {
            let tw = tree.size().width().max(1.0);
            let th = tree.size().height().max(1.0);
            let xf = Transform::from_scale(size / tw, size / th).post_translate(x, y);
            resvg::render(tree, xf, &mut pix.as_mut());
            return;
        }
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
        dst[idx + 3] = (a as f32 + dst[idx + 3] as f32 * inv)
            .round()
            .clamp(0.0, 255.0) as u8;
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
        draw_text_clipped(
            pix,
            fonts,
            swash,
            text,
            x,
            y,
            max_w,
            x,
            y,
            x + max_w,
            y + font_px * 1.45,
            font_px,
            weight,
            color,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_wrapped(
        pix: &mut Pixmap,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        text: &str,
        x: f32,
        y: f32,
        max_w: f32,
        max_h: f32,
        font_px: f32,
        weight: Weight,
        color: Color,
    ) -> f32 {
        draw_text_clipped(
            pix,
            fonts,
            swash,
            text,
            x,
            y,
            max_w,
            x,
            y,
            x + max_w,
            y + max_h.max(font_px * 1.45),
            font_px,
            weight,
            color,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_clipped(
        pix: &mut Pixmap,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        text: &str,
        x: f32,
        y: f32,
        max_w: f32,
        clip_x0: f32,
        clip_y0: f32,
        clip_x1: f32,
        clip_y1: f32,
        font_px: f32,
        weight: Weight,
        color: Color,
        wrap: bool,
    ) -> f32 {
        if text.is_empty() || max_w <= 2.0 || clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
            return 0.0;
        }
        let line_h = font_px * 1.32;
        let mut buf = Buffer::new_empty(Metrics::new(font_px, line_h));
        let layout_w = if wrap { max_w } else { 10000.0 };
        let layout_h = if wrap {
            (clip_y1 - y).max(line_h * 1.5)
        } else {
            line_h * 1.5
        };
        buf.set_size(Some(layout_w), Some(layout_h));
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
        let cx0 = clip_x0.floor() as i32;
        let cy0 = clip_y0.floor() as i32;
        let cx1 = clip_x1.ceil() as i32;
        let cy1 = clip_y1.ceil() as i32;
        buf.draw(fonts, swash, color, |gx, gy, gw, gh, c| {
            let ca = c.a();
            if ca == 0 {
                return;
            }
            for dy in 0..gh as i32 {
                let py = oy + gy + dy;
                if py < cy0 || py >= cy1 {
                    continue;
                }
                for dx in 0..gw as i32 {
                    let px = ox + gx + dx;
                    if px < cx0 || px >= cx1 {
                        continue;
                    }
                    blend_pixel(pix, px, py, c.r(), c.g(), c.b(), ca);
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

    fn draw_icon_collapse(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, col: tiny_skia::Color) {
        let mut pb = PathBuilder::new();
        let d = 4.5 * s;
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
                    width: 1.7 * s,
                    line_cap: LineCap::Round,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    fn draw_icon_theme(
        pix: &mut Pixmap,
        cx: f32,
        cy: f32,
        s: f32,
        dark: bool,
        col: tiny_skia::Color,
    ) {
        let mut paint = Paint::default();
        paint.set_color(col);
        paint.anti_alias = true;
        if dark {
            // Crescent moon
            let mut outer = PathBuilder::new();
            outer.push_circle(cx, cy, 4.4 * s);
            if let Some(p) = outer.finish() {
                pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
            let mut cut = PathBuilder::new();
            cut.push_circle(cx + 1.9 * s, cy - 1.5 * s, 3.6 * s);
            if let Some(cp) = cut.finish() {
                let mut cp_paint = Paint::default();
                cp_paint.set_color(rgba(0x16, 0x22, 0x35, 0xff));
                cp_paint.anti_alias = true;
                pix.fill_path(
                    &cp,
                    &cp_paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        } else {
            // Minimal sun disk + 4 rays
            let mut sun = PathBuilder::new();
            sun.push_circle(cx, cy, 2.7 * s);
            if let Some(p) = sun.finish() {
                pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
            let mut rays = PathBuilder::new();
            let r0 = 4.0 * s;
            let r1 = 5.3 * s;
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                rays.move_to(cx + a.cos() * r0, cy + a.sin() * r0);
                rays.line_to(cx + a.cos() * r1, cy + a.sin() * r1);
            }
            if let Some(rp) = rays.finish() {
                pix.stroke_path(
                    &rp,
                    &paint,
                    &Stroke {
                        width: 1.2 * s,
                        line_cap: LineCap::Round,
                        ..Default::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    fn draw_icon_stop_square(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, col: tiny_skia::Color) {
        let half = 3.2 * s;
        if let Some(p) = rounded_path(cx - half, cy - half, half * 2.0, half * 2.0, 1.3 * s) {
            let mut paint = Paint::default();
            paint.set_color(col);
            paint.anti_alias = true;
            pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    fn draw_icon_mic(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, col: tiny_skia::Color) {
        // Capsule head
        let cw = 5.0 * s;
        let ch = 8.0 * s;
        if let Some(p) = rounded_path(cx - cw * 0.5, cy - 5.5 * s, cw, ch, cw * 0.5) {
            let mut paint = Paint::default();
            paint.set_color(col);
            paint.anti_alias = true;
            pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
        // U-cradle
        let mut pb = PathBuilder::new();
        pb.move_to(cx - 4.4 * s, cy - 1.2 * s);
        pb.cubic_to(
            cx - 4.4 * s,
            cy + 4.0 * s,
            cx + 4.4 * s,
            cy + 4.0 * s,
            cx + 4.4 * s,
            cy - 1.2 * s,
        );
        if let Some(p) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(col);
            paint.anti_alias = true;
            pix.stroke_path(
                &p,
                &paint,
                &Stroke {
                    width: 1.3 * s,
                    line_cap: LineCap::Round,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
        // Stem + base
        stroke_line(pix, cx, cy + 2.8 * s, cx, cy + 5.6 * s, 1.3 * s, col);
        stroke_line(
            pix,
            cx - 2.6 * s,
            cy + 5.6 * s,
            cx + 2.6 * s,
            cy + 5.6 * s,
            1.3 * s,
            col,
        );
    }

    fn draw_dot(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, col: tiny_skia::Color) {
        let mut pb = PathBuilder::new();
        pb.push_circle(cx, cy, r);
        if let Some(p) = pb.finish() {
            let mut pt = Paint::default();
            pt.set_color(col);
            pt.anti_alias = true;
            pix.fill_path(&p, &pt, FillRule::Winding, Transform::identity(), None);
        }
    }

    fn stroke_line(
        pix: &mut Pixmap,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        col: tiny_skia::Color,
    ) {
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(p) = pb.finish() {
            let mut pt = Paint::default();
            pt.set_color(col);
            pt.anti_alias = true;
            pix.stroke_path(
                &p,
                &pt,
                &Stroke {
                    width,
                    line_cap: LineCap::Round,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_round_rect(
        pix: &mut Pixmap,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fill: tiny_skia::Color,
        border: Option<(tiny_skia::Color, f32)>,
    ) {
        if let Some(path) = rounded_path(x, y, w, h, r) {
            let mut p = Paint::default();
            p.set_color(fill);
            p.anti_alias = true;
            pix.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
            if let Some((bc, bw)) = border {
                let mut bp = Paint::default();
                bp.set_color(bc);
                bp.anti_alias = true;
                pix.stroke_path(
                    &path,
                    &bp,
                    &Stroke {
                        width: bw,
                        ..Default::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    /// Symmetrical bell envelope in `[0.12, 1.0]`: center bars highest, outer bars taper down.
    fn wave_envelope(idx: usize) -> f32 {
        let center = (WAVE_BARS.saturating_sub(1)) as f32 * 0.5;
        let dist = if center > 0.0 {
            ((idx as f32 - center).abs() / center).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bell = 0.5 * (1.0 + (dist * PI).cos());
        0.12 + 0.88 * bell.powf(1.25)
    }

    /// Compute target bar amplitudes `[0.0..=1.0]` with zero heap allocation.
    fn compute_wave_targets(
        mic_state: MicState,
        snap: Option<AudioMeterSnapshot>,
        now_ms: u64,
        elapsed_s: f32,
        animate: bool,
        out: &mut [f32; WAVE_BARS],
    ) {
        if !mic_state.is_wave_active() {
            *out = [0.0; WAVE_BARS];
            return;
        }
        let fresh = snap.filter(|s| {
            s.active && s.seq > 0 && now_ms.saturating_sub(s.last_update_ms) <= WAVE_STALE_MS
        });
        let center = (WAVE_BARS.saturating_sub(1)) as f32 * 0.5;

        for (i, slot) in out.iter_mut().enumerate() {
            let dist = if center > 0.0 {
                ((i as f32 - center).abs() / center).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let env = wave_envelope(i);
            let raw = match mic_state {
                MicState::Listening => {
                    let floor = if animate {
                        0.08 + 0.07 * (0.5 + 0.5 * (elapsed_s * 2.8 + i as f32 * 0.42).sin())
                    } else {
                        0.10
                    };
                    let live = if let Some(s) = fresh {
                        let band_idx = ((dist * (METER_BANDS - 1) as f32).round() as usize)
                            .min(METER_BANDS - 1);
                        let band = s.bands[band_idx].clamp(0.0, 1.0);
                        let rms = s.rms.clamp(0.0, 1.0);
                        (0.68 * band + 0.32 * rms).powf(0.75)
                    } else {
                        0.0
                    };
                    live.max(floor)
                }
                MicState::Transcribing => {
                    if animate {
                        0.14 + 0.28 * (0.5 + 0.5 * (elapsed_s * 6.5 - dist * 4.5).sin())
                    } else {
                        0.22
                    }
                }
                MicState::Thinking => {
                    if animate {
                        0.12 + 0.22 * (0.5 + 0.5 * (elapsed_s * 3.2 - dist * 2.2).sin())
                    } else {
                        0.20
                    }
                }
                MicState::Speaking => {
                    if let Some(s) = fresh {
                        let band_idx = ((dist * (METER_BANDS - 1) as f32).round() as usize)
                            .min(METER_BANDS - 1);
                        let live = (0.62 * s.bands[band_idx].clamp(0.0, 1.0)
                            + 0.38 * s.rms.clamp(0.0, 1.0))
                        .powf(0.78);
                        if animate {
                            live.max(
                                0.10 + 0.12
                                    * (0.5 + 0.5 * (elapsed_s * 5.2 + i as f32 * 0.55).sin()),
                            )
                        } else {
                            live.max(0.12)
                        }
                    } else if animate {
                        0.14 + 0.42
                            * (0.5 + 0.5 * (elapsed_s * 7.2 + i as f32 * 0.65).sin()).powf(1.5)
                    } else {
                        0.26
                    }
                }
                _ => 0.0,
            };
            *slot = (raw * env).clamp(0.0, 1.0);
        }
    }

    fn smooth_wave_bars(bars: &mut [f32; WAVE_BARS], targets: &[f32; WAVE_BARS]) {
        for (cur, &tgt) in bars.iter_mut().zip(targets.iter()) {
            let k = if tgt > *cur { 0.48 } else { 0.22 };
            *cur = (*cur + (tgt - *cur) * k).clamp(0.0, 1.0);
        }
    }

    struct WavePalette {
        outer: (u8, u8, u8),
        mid: (u8, u8, u8),
        tip: (u8, u8, u8),
    }

    fn wave_palette(mic_state: MicState) -> WavePalette {
        match mic_state {
            MicState::Transcribing => WavePalette {
                outer: (0x08, 0x91, 0xb2), // deep cyan
                mid: (0x22, 0xd3, 0xee),   // bright cyan
                tip: (0xa5, 0xf3, 0xfc),   // pale ice cyan
            },
            MicState::Thinking => WavePalette {
                outer: (0x4f, 0x46, 0xe5), // indigo
                mid: (0x7c, 0x3a, 0xed),   // violet
                tip: (0x60, 0xa5, 0xfa),   // sapphire highlight
            },
            MicState::Speaking => WavePalette {
                outer: (0x02, 0x84, 0xc7), // sky blue
                mid: (0x38, 0xbd, 0xf8),   // cyan-blue
                tip: (0x34, 0xd3, 0x99),   // emerald tip
            },
            _ => WavePalette {
                outer: (0x1d, 0x6f, 0xff), // electric blue
                mid: (0x38, 0xbd, 0xf8),   // cyan-blue
                tip: (0x7d, 0xd3, 0xfc),   // cool cyan highlight
            },
        }
    }

    #[inline]
    fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
        let t = t.clamp(0.0, 1.0);
        (
            (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t).round() as u8,
            (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t).round() as u8,
            (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t).round() as u8,
        )
    }

    /// Blend an antialiased vertical rounded-cap capsule (zero heap allocation).
    #[allow(clippy::too_many_arguments)]
    fn draw_capsule_bar(
        pix: &mut Pixmap,
        cx: f32,
        cy: f32,
        half_w: f32,
        half_h: f32,
        outer_rgb: (u8, u8, u8),
        mid_rgb: (u8, u8, u8),
        tip_rgb: (u8, u8, u8),
        max_alpha: f32,
    ) {
        if half_w <= 0.0 || max_alpha <= 0.004 {
            return;
        }
        let body_hh = (half_h - half_w).max(0.0);
        let x0 = (cx - half_w - 1.0).floor() as i32;
        let x1 = (cx + half_w + 1.0).ceil() as i32;
        let y0 = (cy - half_h - 1.0).floor() as i32;
        let y1 = (cy + half_h + 1.0).ceil() as i32;
        for py in y0..=y1 {
            let dy = (py as f32 + 0.5) - cy;
            let clamped_dy = dy.clamp(-body_hh, body_hh);
            let cap_dy = dy - clamped_dy;
            // Vertical gradient from outer ends -> cyan-blue core/center
            let v = if half_h > 0.0 {
                1.0 - (dy.abs() / half_h).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let rgb = if v < 0.5 {
                lerp_rgb(outer_rgb, mid_rgb, v * 2.0)
            } else {
                lerp_rgb(mid_rgb, tip_rgb, (v - 0.5) * 2.0)
            };
            for px in x0..=x1 {
                let dx = (px as f32 + 0.5) - cx;
                let dist = (dx * dx + cap_dy * cap_dy).sqrt() - half_w;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let a = (cov * max_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                    blend_pixel(pix, px, py, rgb.0, rgb.1, rgb.2, a);
                }
            }
        }
    }

    /// Render the centered symmetrical rounded-cap waveform with subtle glow/bloom and
    /// soft edge falloff directly onto the matte `#000000` pill surface (zero heap alloc).
    #[allow(clippy::too_many_arguments)]
    fn draw_pill_waveform(
        pix: &mut Pixmap,
        cx: f32,
        cy: f32,
        max_h: f32,
        bar_w: f32,
        gap: f32,
        s: f32,
        mic_state: MicState,
        bars: &[f32; WAVE_BARS],
    ) {
        if !mic_state.is_wave_active() {
            return;
        }
        let step = bar_w + gap;
        let total_w = WAVE_BARS as f32 * bar_w + (WAVE_BARS - 1) as f32 * gap;
        let start_x = cx - total_w * 0.5 + bar_w * 0.5;
        let center_idx = (WAVE_BARS - 1) as f32 * 0.5;
        let WavePalette {
            outer: outer_rgb,
            mid: mid_rgb,
            tip: tip_rgb,
        } = wave_palette(mic_state);
        let min_h = 2.6 * s;

        // Pass 1: subtle soft glow/bloom behind every bar
        for (i, &amp) in bars.iter().enumerate() {
            let amp = amp.clamp(0.0, 1.0);
            let dist = if center_idx > 0.0 {
                ((i as f32 - center_idx).abs() / center_idx).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let edge_alpha = (1.0 - dist * dist * 0.62).clamp(0.24, 1.0);
            let bh = min_h + (max_h - min_h) * amp;
            let bx = start_x + i as f32 * step;
            let glow_alpha = (0.12 + 0.24 * amp) * edge_alpha;
            draw_capsule_bar(
                pix,
                bx,
                cy,
                bar_w * 0.5 + 1.8 * s,
                bh * 0.5 + 1.6 * s,
                outer_rgb,
                mid_rgb,
                tip_rgb,
                glow_alpha,
            );
        }

        // Pass 2: crisp electric-blue -> cyan-blue rounded-cap bars
        for (i, &amp) in bars.iter().enumerate() {
            let amp = amp.clamp(0.0, 1.0);
            let dist = if center_idx > 0.0 {
                ((i as f32 - center_idx).abs() / center_idx).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let edge_alpha = (1.0 - dist * dist * 0.55).clamp(0.32, 1.0);
            let bh = min_h + (max_h - min_h) * amp;
            let bx = start_x + i as f32 * step;
            let bar_outer = lerp_rgb(outer_rgb, mid_rgb, 1.0 - dist);
            let bar_alpha = (0.58 + 0.42 * amp) * edge_alpha;
            draw_capsule_bar(
                pix,
                bx,
                cy,
                bar_w * 0.5,
                bh * 0.5,
                bar_outer,
                mid_rgb,
                tip_rgb,
                bar_alpha,
            );
        }
    }

    #[derive(Clone, Copy)]
    struct Palette {
        fg_primary: Color,
        fg_secondary: Color,
        fg_muted: Color,
        accent: tiny_skia::Color,
        accent_rgb: (u8, u8, u8),
        card_bg: tiny_skia::Color,
        card_border: tiny_skia::Color,
        divider: tiny_skia::Color,
        btn_bg: tiny_skia::Color,
        btn_border: tiny_skia::Color,
        icon: tiny_skia::Color,
        ok_fg: Color,
        ok_bg: tiny_skia::Color,
        ok_border: tiny_skia::Color,
        danger_fg: Color,
        danger_bg: tiny_skia::Color,
        danger_border: tiny_skia::Color,
        warn_rgb: (u8, u8, u8),
    }

    fn palette(dark: bool) -> Palette {
        if dark {
            // Sleek matte obsidian capsule palette inspired by live Benson audit
            Palette {
                fg_primary: Color::rgb(0xf5, 0xf5, 0xf7),
                fg_secondary: Color::rgb(0xc6, 0xca, 0xd4),
                fg_muted: Color::rgb(0x8a, 0x8f, 0x9c),
                accent: rgba(0x3a, 0x9b, 0xff, 0xff),
                accent_rgb: (0x0f, 0x74, 0xf5),
                card_bg: rgba(0x14, 0x16, 0x1b, 0xeb),
                card_border: rgba(0xff, 0xff, 0xff, 0x1c),
                divider: rgba(0xff, 0xff, 0xff, 0x14),
                btn_bg: rgba(0xff, 0xff, 0xff, 0x12),
                btn_border: rgba(0xff, 0xff, 0xff, 0x1a),
                icon: rgba(0xe8, 0xea, 0xef, 0xff),
                ok_fg: Color::rgb(0x30, 0xd1, 0x58),
                ok_bg: rgba(0x30, 0xd1, 0x58, 0x22),
                ok_border: rgba(0x30, 0xd1, 0x58, 0x52),
                danger_fg: Color::rgb(0xff, 0x7b, 0x7f),
                danger_bg: rgba(0xff, 0x5a, 0x5f, 0x28),
                danger_border: rgba(0xff, 0x5a, 0x5f, 0x60),
                warn_rgb: (0xff, 0xb3, 0x40),
            }
        } else {
            Palette {
                fg_primary: Color::rgb(0x0e, 0x1a, 0x2b),
                fg_secondary: Color::rgb(0x33, 0x41, 0x55),
                fg_muted: Color::rgb(0x64, 0x74, 0x8b),
                accent: rgba(0x24, 0x7b, 0xcb, 0xff),
                accent_rgb: (0x24, 0x7b, 0xcb),
                card_bg: rgba(0xff, 0xff, 0xff, 0xd8),
                card_border: rgba(0x0e, 0x1a, 0x2b, 0x1a),
                divider: rgba(0x0e, 0x1a, 0x2b, 0x14),
                btn_bg: rgba(0x0e, 0x1a, 0x2b, 0x0d),
                btn_border: rgba(0x0e, 0x1a, 0x2b, 0x16),
                icon: rgba(0x1e, 0x3a, 0x5f, 0xff),
                ok_fg: Color::rgb(0x04, 0x78, 0x57),
                ok_bg: rgba(0x10, 0xb9, 0x81, 0x1a),
                ok_border: rgba(0x05, 0x96, 0x69, 0x42),
                danger_fg: Color::rgb(0xb9, 0x1c, 0x1c),
                danger_bg: rgba(0xef, 0x44, 0x44, 0x18),
                danger_border: rgba(0xdc, 0x26, 0x26, 0x44),
                warn_rgb: (0xd9, 0x77, 0x06),
            }
        }
    }

    fn state_accent(state: SurfaceState, full_mode: bool, pal: Palette) -> (u8, u8, u8) {
        if full_mode || matches!(state, SurfaceState::Failed | SurfaceState::Stopped) {
            (0xef, 0x44, 0x44)
        } else if matches!(
            state,
            SurfaceState::WaitingConfirmation | SurfaceState::WaitingForUser | SurfaceState::Paused
        ) {
            pal.warn_rgb
        } else if state == SurfaceState::Done {
            (0x10, 0xb9, 0x81)
        } else if matches!(state, SurfaceState::Planning | SurfaceState::Acting) {
            (0x38, 0xbd, 0xf8)
        } else {
            pal.accent_rgb
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_orb_sphere(
        pix: &mut Pixmap,
        bx: f32,
        by: f32,
        bw: f32,
        bh: f32,
        s: f32,
        dark: bool,
        hovered: bool,
        accent: (u8, u8, u8),
        show_ring: bool,
        full_mode: bool,
        orb_time: f32,
        mic_state: MicState,
        state: SurfaceState,
    ) {
        let cx = bx + bw * 0.5;
        let cy = by + bh * 0.5;
        let r = bw.min(bh) * 0.5;
        let listening = mic_state == MicState::Listening;
        let transcribing = mic_state == MicState::Transcribing;
        let speaking = mic_state == MicState::Speaking;
        let thinking = mic_state == MicState::Thinking
            || matches!(state, SurfaceState::Planning | SurfaceState::Acting);
        let asking = mic_state == MicState::Asking
            || matches!(
                state,
                SurfaceState::WaitingConfirmation
                    | SurfaceState::WaitingForUser
                    | SurfaceState::Paused
            );

        // Choose cosmic halo accent inspired by aries_interactive_constellation_orb.html
        let (hr, hg, hb) = if full_mode
            || mic_state == MicState::Error
            || matches!(state, SurfaceState::Failed | SurfaceState::Stopped)
        {
            (0xef, 0x44, 0x44)
        } else if asking {
            (0xff, 0xb3, 0x40)
        } else if state == SurfaceState::Done || mic_state == MicState::Done {
            (0x30, 0xd1, 0x58)
        } else if listening || transcribing {
            (0x65, 0xef, 0xff) // icy cyan acoustic pulse
        } else if speaking {
            (0x34, 0xd3, 0x99) // cyan-emerald reply pulse
        } else if thinking {
            (0xb3, 0x8f, 0xfc) // refined violet nebula
        } else {
            (0x60, 0xa5, 0xfa) // celestial sapphire
        };

        let pulse = if listening {
            0.5 + 0.5 * (orb_time * 5.2).sin()
        } else if thinking {
            0.5 + 0.5 * (orb_time * 3.1).sin()
        } else {
            0.5 + 0.5 * (orb_time * 1.4).sin()
        };

        // 1. Spatial corona halo (strictly within PAD margin so zero clipping)
        let aura_r = r
            + (if hovered {
                11.5
            } else if listening {
                11.0 + 1.8 * pulse
            } else {
                8.5 + 1.0 * pulse
            }) * s;
        let aura_a = if hovered {
            if dark { 96u8 } else { 68u8 }
        } else if listening {
            if dark {
                (92.0 + 28.0 * pulse) as u8
            } else {
                72u8
            }
        } else if thinking || show_ring || full_mode {
            if dark { 86u8 } else { 58u8 }
        } else if dark {
            (54.0 + 14.0 * pulse) as u8
        } else {
            36u8
        };
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(cx, cy),
            r * 0.60,
            Point::from_xy(cx, cy),
            aura_r,
            vec![
                GradientStop::new(0.0, rgba(hr, hg, hb, aura_a)),
                GradientStop::new(0.55, rgba(hr, hg, hb, aura_a / 4)),
                GradientStop::new(1.0, rgba(hr, hg, hb, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut pb = PathBuilder::new();
            pb.push_circle(cx, cy, aura_r);
            if let Some(p) = pb.finish() {
                let paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Default::default()
                };
                pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        // 2. Grounded contact shadow beneath the glass sphere
        let sh_y = cy + 2.8 * s;
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(cx, sh_y),
            0.0,
            Point::from_xy(cx, sh_y),
            r * 1.04,
            vec![
                GradientStop::new(0.0, rgba(0x00, 0x00, 0x00, if dark { 150 } else { 75 })),
                GradientStop::new(0.72, rgba(0x00, 0x00, 0x00, if dark { 46 } else { 22 })),
                GradientStop::new(1.0, rgba(0x00, 0x00, 0x00, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut pb = PathBuilder::new();
            pb.push_circle(cx, sh_y, r * 1.04);
            if let Some(p) = pb.finish() {
                let paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Default::default()
                };
                pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        // 3. Liquid-glass deep cosmic void core (#030610 -> #0A1838 -> #010308)
        let mut sphere_pb = PathBuilder::new();
        sphere_pb.push_circle(cx, cy, r);
        let Some(sphere) = sphere_pb.finish() else {
            return;
        };
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(cx - r * 0.22, cy - r * 0.26),
            0.0,
            Point::from_xy(cx, cy),
            r * 1.04,
            vec![
                GradientStop::new(
                    0.0,
                    if hovered {
                        rgba(0x16, 0x2c, 0x5c, 0xf2)
                    } else {
                        rgba(0x0e, 0x1e, 0x42, 0xf0)
                    },
                ),
                GradientStop::new(0.55, rgba(0x05, 0x0c, 0x1f, 0xf5)),
                GradientStop::new(1.0, rgba(0x02, 0x04, 0x0c, 0xfa)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            };
            pix.fill_path(
                &sphere,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        // 4. Drifting translucent nebula wisps inside the glass body (cyan & violet)
        let neb_speed = if thinking {
            1.1
        } else if listening {
            0.85
        } else {
            0.30
        };
        let nx1 = cx + r * 0.28 * (orb_time * neb_speed).cos();
        let ny1 = cy - r * 0.22 * (orb_time * neb_speed * 0.8).sin();
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(nx1, ny1),
            0.0,
            Point::from_xy(nx1, ny1),
            r * 0.62,
            vec![
                GradientStop::new(0.0, rgba(0x65, 0xef, 0xff, if listening { 74 } else { 38 })),
                GradientStop::new(1.0, rgba(0x65, 0xef, 0xff, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            };
            pix.fill_path(
                &sphere,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let nx2 = cx - r * 0.28 * (orb_time * neb_speed * 0.9 + 1.9).cos();
        let ny2 = cy + r * 0.26 * (orb_time * neb_speed * 0.7 + 1.2).sin();
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(nx2, ny2),
            0.0,
            Point::from_xy(nx2, ny2),
            r * 0.64,
            vec![
                GradientStop::new(0.0, rgba(0xb3, 0x8f, 0xfc, if thinking { 84 } else { 42 })),
                GradientStop::new(1.0, rgba(0xb3, 0x8f, 0xfc, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            };
            pix.fill_path(
                &sphere,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        // 5. Soft central backlight so the official Aries emblem floats inside the glass
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(cx, cy),
            0.0,
            Point::from_xy(cx, cy),
            r * 0.52,
            vec![
                GradientStop::new(0.0, rgba(hr, hg, hb, if listening { 90 } else { 52 })),
                GradientStop::new(1.0, rgba(hr, hg, hb, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            };
            pix.fill_path(
                &sphere,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        // 6. 3D-projected Aries constellation stars & motion trails (exact geometry from reference HTML)
        // Palette: 0 starlight white, 1 celestial blue, 2 icy cyan, 3 refined violet
        const STAR_PAL: [(u8, u8, u8); 4] = [
            (245, 252, 255),
            (112, 184, 252),
            (166, 240, 255),
            (179, 143, 252),
        ];
        // Sculptural Aries twin horns + zenith beacon + nadir cradle (x, y, z, size, color_idx)
        const ARIES_NODES: [(f32, f32, f32, f32, usize); 16] = [
            (0.00, -0.58, 0.06, 1.20, 1),  // Nadir Star
            (0.00, -0.34, 0.12, 1.25, 2),  // Lower Core Anchor
            (0.00, 0.54, -0.06, 1.48, 0),  // Zenith Apex
            (0.22, 0.46, 0.16, 1.42, 0),   // Sheratan
            (0.44, 0.42, 0.12, 1.32, 2),   // Mesarthim
            (0.60, 0.24, -0.04, 1.25, 1),  // 41 Ari
            (0.62, -0.02, -0.18, 1.18, 3), // Botein (violet)
            (0.46, -0.24, -0.22, 1.05, 2), // Right Curl Tip
            (-0.22, 0.46, 0.04, 1.40, 0),  // Left Crown
            (-0.44, 0.42, -0.08, 1.30, 2),
            (-0.60, 0.24, -0.16, 1.20, 1),
            (-0.62, -0.02, -0.04, 1.16, 3),
            (-0.46, -0.24, 0.12, 1.04, 2),  // Left Curl Tip
            (0.34, -0.42, 0.20, 1.10, 1),   // SE Anchor
            (-0.34, -0.42, -0.16, 1.10, 1), // SW Anchor
            (0.00, 0.68, -0.18, 1.15, 3),   // High Violet Beacon
        ];
        // Deterministic deep dust stars inside the liquid sphere
        const DUST_NODES: [(f32, f32, f32, f32, usize); 14] = [
            (-0.72, 0.30, 0.18, 0.62, 1),
            (0.71, -0.32, 0.22, 0.58, 2),
            (-0.26, 0.72, 0.26, 0.60, 0),
            (0.28, 0.69, -0.26, 0.58, 3),
            (-0.68, -0.34, -0.24, 0.62, 2),
            (0.73, 0.22, -0.28, 0.56, 1),
            (0.18, -0.72, -0.20, 0.58, 3),
            (-0.22, -0.70, 0.28, 0.60, 1),
            (-0.50, 0.56, 0.24, 0.54, 2),
            (0.52, -0.56, 0.16, 0.56, 0),
            (-0.76, -0.02, 0.12, 0.55, 1),
            (0.76, 0.04, -0.12, 0.55, 2),
            (0.08, 0.74, 0.22, 0.56, 2),
            (-0.10, -0.74, -0.24, 0.56, 3),
        ];

        let rot_speed = if thinking {
            1.45
        } else if listening {
            1.15
        } else {
            0.38
        };
        let breathe = if listening {
            1.0 + 0.07 * (orb_time * 5.2).sin()
        } else {
            1.0 + 0.025 * (orb_time * 1.4).sin()
        };
        let project = |x: f32, y: f32, z: f32, t: f32| -> (f32, f32, f32, f32) {
            let yaw = t * rot_speed;
            let pitch = if thinking {
                0.28 * (t * 0.85).sin()
            } else {
                0.14 * (t * 0.32).sin()
            };
            let (sy, cyw) = yaw.sin_cos();
            let (sp, cp) = pitch.sin_cos();
            let rx = x * cyw + z * sy;
            let rz = -x * sy + z * cyw;
            let ry = y * cp - rz * sp;
            let fz = y * sp + rz * cp;
            let persp = 2.6 / (2.6 - fz);
            let scale_r = r * 0.90 * breathe;
            (
                cx + rx * persp * scale_r,
                cy - ry * persp * scale_r,
                fz,
                persp,
            )
        };

        // Draw deep dust field first (subtle background depth)
        for (i, &(x, y, z, sz, cidx)) in DUST_NODES.iter().enumerate() {
            let (sx, sy, fz, persp) = project(x, y, z, orb_time * 0.7);
            if (sx - cx).hypot(sy - cy) > r * 0.88 {
                continue;
            }
            let twinkle = 0.55 + 0.45 * (orb_time * (1.8 + i as f32 * 0.23) + i as f32).sin();
            let depth = ((fz + 0.9) * 0.55).clamp(0.25, 1.0);
            let col = STAR_PAL[cidx];
            let alpha = (depth * twinkle * 150.0) as u8;
            draw_dot(
                pix,
                sx,
                sy,
                (sz * persp * 0.85 * s).max(0.45),
                rgba(col.0, col.1, col.2, alpha),
            );
        }

        struct ProjectedStar {
            sx: f32,
            sy: f32,
            fz: f32,
            persp: f32,
            sz: f32,
            col: (u8, u8, u8),
            idx: usize,
        }
        // Collect primary Aries stars, sort back-to-front by Z, draw motion trails + halos + glint crosses
        let mut projected: Vec<ProjectedStar> = Vec::with_capacity(ARIES_NODES.len());
        for (idx, &(x, y, z, sz, cidx)) in ARIES_NODES.iter().enumerate() {
            let (sx, sy, fz, persp) = project(x, y, z, orb_time);
            projected.push(ProjectedStar {
                sx,
                sy,
                fz,
                persp,
                sz,
                col: STAR_PAL[cidx],
                idx,
            });
        }
        projected.sort_by(|a, b| a.fz.total_cmp(&b.fz));

        for ProjectedStar {
            sx,
            sy,
            fz,
            persp,
            sz,
            col,
            idx: i,
        } in projected
        {
            let dist = (sx - cx).hypot(sy - cy);
            if dist > r * 0.89 {
                continue;
            }
            // Subtle curved motion trail dots (no rigid wireframe lines per HTML reference)
            for (k, dt) in [(1.0f32, 0.20f32), (2.0f32, 0.40f32)] {
                let (bx0, by0, bz0, _) = ARIES_NODES[i].pipe_xyz();
                let (tx, ty, _, _) = project(bx0, by0, bz0, orb_time - dt);
                if (tx - cx).hypot(ty - cy) <= r * 0.88 {
                    let ta = ((1.0 - k * 0.36) * 58.0) as u8;
                    draw_dot(
                        pix,
                        tx,
                        ty,
                        (0.55 * s).max(0.35),
                        rgba(col.0, col.1, col.2, ta),
                    );
                }
            }
            let twinkle = 0.72 + 0.28 * (orb_time * (1.3 + i as f32 * 0.19) + i as f32 * 1.7).sin();
            let depth = ((fz + 0.85) * 0.62).clamp(0.35, 1.0);
            let core_r = (sz * persp * 0.72 * s).max(0.55);
            // Soft outer star halo
            draw_dot(
                pix,
                sx,
                sy,
                core_r * 2.1,
                rgba(col.0, col.1, col.2, (depth * twinkle * 72.0) as u8),
            );
            // Crisp bright star core
            draw_dot(
                pix,
                sx,
                sy,
                core_r,
                rgba(
                    col.0.saturating_add(10),
                    col.1.saturating_add(8),
                    col.2.saturating_add(4),
                    (depth * twinkle * 245.0).min(255.0) as u8,
                ),
            );
            // Delicate 4-point glint cross on closest hero stars
            if depth > 0.72 && sz >= 1.25 {
                let arm = core_r * 2.4;
                let ga = (depth * twinkle * 115.0) as u8;
                stroke_line(
                    pix,
                    sx - arm,
                    sy,
                    sx + arm,
                    sy,
                    0.45 * s,
                    rgba(245, 252, 255, ga),
                );
                stroke_line(
                    pix,
                    sx,
                    sy - arm,
                    sx,
                    sy + arm,
                    0.45 * s,
                    rgba(245, 252, 255, ga),
                );
            }
        }

        // 7. Acoustic ripple ring inside glass when listening or active
        if listening || thinking {
            let phase = (orb_time * if listening { 1.4 } else { 0.9 }).fract();
            let rr = r * (0.42 + 0.50 * phase);
            let ra = ((1.0 - phase) * if listening { 145.0 } else { 95.0 }) as u8;
            let mut rpb = PathBuilder::new();
            rpb.push_circle(cx, cy, rr);
            if let Some(rp) = rpb.finish() {
                let mut pt = Paint::default();
                pt.set_color(rgba(hr, hg, hb, ra));
                pt.anti_alias = true;
                pix.stroke_path(
                    &rp,
                    &pt,
                    &Stroke {
                        width: 0.95 * s,
                        ..Default::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }

        // 8. Lower-right violet/ice caustic counter-bounce light
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(cx + r * 0.36, cy + r * 0.40),
            0.0,
            Point::from_xy(cx + r * 0.30, cy + r * 0.32),
            r * 0.62,
            vec![
                GradientStop::new(0.0, rgba(0xb3, 0x8f, 0xfc, if hovered { 92 } else { 62 })),
                GradientStop::new(0.55, rgba(0x65, 0xef, 0xff, 26)),
                GradientStop::new(1.0, rgba(0x65, 0xef, 0xff, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            };
            pix.fill_path(
                &sphere,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        // 9. Upper-left liquid-glass crescent specular highlight (true oval strictly inside rim)
        if let Some(oval_rect) =
            tiny_skia::Rect::from_xywh(cx - r * 0.56, cy - r * 0.78, r * 1.12, r * 0.46)
            && let Some(sheen_p) = PathBuilder::from_oval(oval_rect)
            && let Some(shader) = LinearGradient::new(
                Point::from_xy(cx, cy - r * 0.80),
                Point::from_xy(cx, cy - r * 0.28),
                vec![
                    GradientStop::new(0.0, rgba(0xff, 0xff, 0xff, if hovered { 112 } else { 82 })),
                    GradientStop::new(0.65, rgba(0xb9, 0xdb, 0xff, 20)),
                    GradientStop::new(1.0, rgba(0xff, 0xff, 0xff, 0)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            )
        {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            };
            pix.fill_path(
                &sheen_p,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        // 10. Crisp sapphire Fresnel outer rim + hairline inner micro-ring
        let mut rim_pb = PathBuilder::new();
        rim_pb.push_circle(cx, cy, r - 0.55 * s);
        if let Some(rp) = rim_pb.finish() {
            let mut p = Paint::default();
            p.set_color(if full_mode {
                rgba(0xef, 0x44, 0x44, 0xf2)
            } else if listening || thinking || show_ring {
                rgba(hr, hg, hb, 0xe8)
            } else if hovered {
                rgba(0xa5, 0xf3, 0xfc, 0xc2)
            } else {
                rgba(0x93, 0xc5, 0xfd, 0x7a)
            });
            p.anti_alias = true;
            pix.stroke_path(
                &rp,
                &p,
                &Stroke {
                    width: if show_ring || full_mode || listening {
                        1.45 * s
                    } else {
                        1.0 * s
                    },
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
        let mut in_pb = PathBuilder::new();
        in_pb.push_circle(cx, cy, r - 1.85 * s);
        if let Some(ip) = in_pb.finish() {
            let mut p = Paint::default();
            p.set_color(rgba(0xe0, 0xf2, 0xfe, if hovered { 58 } else { 32 }));
            p.anti_alias = true;
            pix.stroke_path(
                &ip,
                &p,
                &Stroke {
                    width: 0.55 * s,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }

        let _ = accent;
    }

    trait NodeXyz {
        fn pipe_xyz(self) -> (f32, f32, f32, f32);
    }
    impl NodeXyz for (f32, f32, f32, f32, usize) {
        fn pipe_xyz(self) -> (f32, f32, f32, f32) {
            (self.0, self.1, self.2, self.3)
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
        hovered: bool,
        edge: tiny_skia::Color,
        glow: (u8, u8, u8, u8),
        full_mode: bool,
    ) {
        // Subtle grounded drop shadow — zero neon blue halo (clean obsidian capsule like reference)
        let shadow_boost = if hovered { 1.12 } else { 1.0 };
        for (pad, dy, alpha_val) in [
            (7.0 * s, 4.0 * s, if dark { 32.0f32 } else { 10.0 }),
            (3.5 * s, 2.5 * s, if dark { 58.0 } else { 16.0 }),
            (1.0 * s, 1.8 * s, if dark { 95.0 } else { 24.0 }),
        ] {
            if let Some(sp) = rounded_path(
                x - pad,
                y - pad + dy,
                w + pad * 2.0,
                h + pad * 2.0,
                radius + pad,
            ) {
                let mut p = Paint::default();
                p.set_color(rgba(
                    0x00,
                    0x00,
                    0x00,
                    (alpha_val * shadow_boost).min(170.0) as u8,
                ));
                p.anti_alias = true;
                pix.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
        // Only show a faint semantic rim glow in Full mode / alert states
        if full_mode
            && let Some(gp) = rounded_path(
                x - 3.0 * s,
                y - 3.0 * s,
                w + 6.0 * s,
                h + 6.0 * s,
                radius + 3.0 * s,
            )
        {
            let mut p = Paint::default();
            p.set_color(rgba(glow.0, glow.1, glow.2, 58));
            p.anti_alias = true;
            pix.fill_path(&gp, &p, FillRule::Winding, Transform::identity(), None);
        }
        // Sleek pure-black obsidian (dark) or crisp white (light) capsule body (matches reference screenshots)
        if let Some(body) = rounded_path(x, y, w, h, radius) {
            let fill_c = if dark {
                rgba(0x00, 0x00, 0x00, 0xf7)
            } else {
                rgba(0xff, 0xff, 0xff, 0xf8)
            };
            let mut fp = Paint::default();
            fp.set_color(fill_c);
            fp.anti_alias = true;
            pix.fill_path(&body, &fp, FillRule::Winding, Transform::identity(), None);
            // Razor-thin hairline outer border (no thick glowing bevel!)
            let mut p = Paint::default();
            p.set_color(if full_mode {
                edge
            } else if dark {
                rgba(0xff, 0xff, 0xff, if hovered { 0x38 } else { 0x22 })
            } else {
                rgba(0x0f, 0x17, 0x2a, if hovered { 0x28 } else { 0x18 })
            });
            p.anti_alias = true;
            pix.stroke_path(
                &body,
                &p,
                &Stroke {
                    width: if full_mode { 1.6 * s } else { 1.0 * s },
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
    }

    #[derive(Default)]
    struct SurfaceHitRects {
        hit_orb: Option<BoxF>,
        hit_orb_mic: Option<BoxF>,
        hit_shell: Option<BoxF>,
        hit_collapse: Option<BoxF>,
        hit_pill_mic: Option<BoxF>,
        hit_stop: Option<BoxF>,
        hit_resume: Option<BoxF>,
        hit_theme: Option<BoxF>,
        hit_ask: Option<BoxF>,
        hit_input: Option<BoxF>,
        hit_recents: Vec<(BoxF, String)>,
        hit_confirm_allow: Option<BoxF>,
        hit_confirm_deny: Option<BoxF>,
        hit_new_session: Option<BoxF>,
        hit_reply: Option<BoxF>,
    }

    /// Render the frameless title-bar-less confirmation card (matching Screenshot 2)
    /// directly beneath (or above when near the bottom edge) the Orb or Pill.
    #[allow(clippy::too_many_arguments)]
    fn draw_confirm_card(
        pix: &mut Pixmap,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        confirm: &SurfaceConfirm,
        anchor_x: f32,
        anchor_y: f32,
        anchor_w: f32,
        anchor_h: f32,
        expand_up: bool,
        canvas_w: f32,
        canvas_h: f32,
        s: f32,
        dark: bool,
        hits: &mut SurfaceHitRects,
    ) {
        let card_w = (256.0 * s).min(canvas_w - 16.0 * s);
        let pad_x = 16.0 * s;
        let pad_y = 14.0 * s;
        let inner_w = card_w - pad_x * 2.0;

        // Estimate wrapped reason height cleanly.
        let reason_lines = if confirm.reason.is_empty() {
            0
        } else {
            let approx_w = measure_text(fonts, &confirm.reason, 11.2 * s, Weight::NORMAL);
            ((approx_w / inner_w).ceil() as usize).clamp(1, 3)
        };
        let title_h = 20.0 * s;
        let reason_h = if reason_lines > 0 {
            reason_lines as f32 * 15.5 * s + 6.0 * s
        } else {
            0.0
        };
        let btn_h = 34.0 * s;
        let foot_h = 18.0 * s;
        let card_h =
            pad_y + title_h + 4.0 * s + reason_h + 10.0 * s + btn_h + 8.0 * s + foot_h + 8.0 * s;

        let cx = (anchor_x + (anchor_w - card_w) * 0.5)
            .clamp(8.0 * s, (canvas_w - card_w - 8.0 * s).max(8.0 * s));
        let gap = 8.0 * s;
        let cy = if expand_up {
            (anchor_y - gap - card_h).max(4.0 * s)
        } else {
            (anchor_y + anchor_h + gap).min((canvas_h - card_h - 4.0 * s).max(4.0 * s))
        };
        let radius = 20.0 * s;

        // Subtle soft shadow
        if let Some(sp) = rounded_path(cx, cy + 3.0 * s, card_w, card_h, radius) {
            let mut p = Paint::default();
            p.set_color(rgba(0, 0, 0, if dark { 115 } else { 42 }));
            p.anti_alias = true;
            pix.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
        }
        // Pure matte black (dark) or crisp white (light) card body
        if let Some(body) = rounded_path(cx, cy, card_w, card_h, radius) {
            let mut fp = Paint::default();
            fp.set_color(if dark {
                rgba(0x00, 0x00, 0x00, 0xf8)
            } else {
                rgba(0xff, 0xff, 0xff, 0xfa)
            });
            fp.anti_alias = true;
            pix.fill_path(&body, &fp, FillRule::Winding, Transform::identity(), None);
            let mut ep = Paint::default();
            ep.set_color(if dark {
                rgba(0xff, 0xff, 0xff, 0x24)
            } else {
                rgba(0x0f, 0x17, 0x2a, 0x1c)
            });
            ep.anti_alias = true;
            pix.stroke_path(
                &body,
                &ep,
                &Stroke {
                    width: 1.0 * s,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }

        let title_col = if dark {
            Color::rgb(0xff, 0xff, 0xff)
        } else {
            Color::rgb(0x0f, 0x17, 0x2a)
        };
        let muted_col = if dark {
            Color::rgb(0xa1, 0xa1, 0xaa)
        } else {
            Color::rgb(0x47, 0x55, 0x69)
        };
        let foot_col = if dark {
            Color::rgb(0x71, 0x71, 0x7a)
        } else {
            Color::rgb(0x64, 0x74, 0x8b)
        };

        let mut ty = cy + pad_y;
        draw_text(
            pix,
            fonts,
            swash,
            &confirm.title,
            cx + pad_x,
            ty,
            inner_w,
            13.5 * s,
            Weight::BOLD,
            title_col,
        );
        ty += title_h + 4.0 * s;

        if !confirm.reason.is_empty() {
            draw_text_wrapped(
                pix,
                fonts,
                swash,
                &confirm.reason,
                cx + pad_x,
                ty,
                inner_w,
                reason_h.max(18.0 * s),
                11.2 * s,
                Weight::NORMAL,
                muted_col,
            );
            ty += reason_h;
        }
        ty += 8.0 * s;

        // Buttons: Deny (dark gray) + Allow (bright blue #0A84FF) side by side.
        if confirm.password_refused {
            let bw = inner_w;
            fill_round_rect(
                pix,
                cx + pad_x,
                ty,
                bw,
                btn_h,
                btn_h * 0.5,
                if dark {
                    rgba(0x27, 0x27, 0x2a, 0xff)
                } else {
                    rgba(0xe2, 0xe8, 0xf0, 0xff)
                },
                None,
            );
            let lw = measure_text(fonts, "Close", 12.0 * s, Weight::SEMIBOLD);
            draw_text(
                pix,
                fonts,
                swash,
                "Close",
                cx + pad_x + (bw - lw) * 0.5,
                ty + (btn_h - 12.0 * s * 1.32) * 0.5,
                bw,
                12.0 * s,
                Weight::SEMIBOLD,
                title_col,
            );
            hits.hit_confirm_deny = Some(BoxF {
                x: cx + pad_x,
                y: ty,
                w: bw,
                h: btn_h,
            });
        } else {
            let gap_b = 10.0 * s;
            let bw = (inner_w - gap_b) * 0.5;
            let deny_x = cx + pad_x;
            let allow_x = deny_x + bw + gap_b;

            fill_round_rect(
                pix,
                deny_x,
                ty,
                bw,
                btn_h,
                btn_h * 0.5,
                if dark {
                    rgba(0x26, 0x26, 0x29, 0xff)
                } else {
                    rgba(0xe5, 0xe7, 0xeb, 0xff)
                },
                None,
            );
            let dw = measure_text(fonts, "Deny", 12.0 * s, Weight::SEMIBOLD);
            draw_text(
                pix,
                fonts,
                swash,
                "Deny",
                deny_x + (bw - dw) * 0.5,
                ty + (btn_h - 12.0 * s * 1.32) * 0.5,
                bw,
                12.0 * s,
                Weight::SEMIBOLD,
                title_col,
            );
            hits.hit_confirm_deny = Some(BoxF {
                x: deny_x,
                y: ty,
                w: bw,
                h: btn_h,
            });

            fill_round_rect(
                pix,
                allow_x,
                ty,
                bw,
                btn_h,
                btn_h * 0.5,
                rgba(0x0a, 0x84, 0xff, 0xff),
                None,
            );
            let aw = measure_text(fonts, "Allow", 12.0 * s, Weight::SEMIBOLD);
            draw_text(
                pix,
                fonts,
                swash,
                "Allow",
                allow_x + (bw - aw) * 0.5,
                ty + (btn_h - 12.0 * s * 1.32) * 0.5,
                bw,
                12.0 * s,
                Weight::SEMIBOLD,
                Color::rgb(0xff, 0xff, 0xff),
            );
            hits.hit_confirm_allow = Some(BoxF {
                x: allow_x,
                y: ty,
                w: bw,
                h: btn_h,
            });
        }

        ty += btn_h + 9.0 * s;
        let footer = if confirm.password_refused {
            "Type passwords yourself for safety."
        } else {
            &format!("Esc denies · Closes in {}s", confirm.remaining_seconds)
        };
        let fw = measure_text(fonts, footer, 9.6 * s, Weight::NORMAL);
        draw_text(
            pix,
            fonts,
            swash,
            footer,
            cx + (card_w - fw) * 0.5,
            ty,
            card_w - 16.0 * s,
            9.6 * s,
            Weight::NORMAL,
            foot_col,
        );
    }

    /// Render the sleek rounded reply bubble beneath the Pill (matching Screenshot 3)
    /// when voice reply is turned off (or for text-only replies).
    #[allow(clippy::too_many_arguments)]
    fn draw_reply_bubble(
        pix: &mut Pixmap,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        text: &str,
        anchor_x: f32,
        anchor_y: f32,
        anchor_w: f32,
        anchor_h: f32,
        expand_up: bool,
        canvas_w: f32,
        canvas_h: f32,
        s: f32,
        dark: bool,
        hits: &mut SurfaceHitRects,
    ) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let card_w = anchor_w.max(260.0 * s).min(canvas_w - 16.0 * s);
        let pad_x = 16.0 * s;
        let pad_y = 12.0 * s;
        let inner_w = card_w - pad_x * 2.0;
        let text_w = measure_text(fonts, trimmed, 12.5 * s, Weight::SEMIBOLD);
        let lines = ((text_w / inner_w).ceil() as usize).clamp(1, 5);
        let card_h = (pad_y * 2.0 + lines as f32 * 18.0 * s).clamp(44.0 * s, 118.0 * s);
        let rx = anchor_x.clamp(8.0 * s, (canvas_w - card_w - 8.0 * s).max(8.0 * s));
        let gap = 8.0 * s;
        let ry = if expand_up {
            (anchor_y - gap - card_h).max(4.0 * s)
        } else {
            (anchor_y + anchor_h + gap).min((canvas_h - card_h - 4.0 * s).max(4.0 * s))
        };
        let radius = 16.0 * s;

        if let Some(sp) = rounded_path(rx, ry + 3.0 * s, card_w, card_h, radius) {
            let mut p = Paint::default();
            p.set_color(rgba(0, 0, 0, if dark { 110 } else { 36 }));
            p.anti_alias = true;
            pix.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
        }
        if let Some(body) = rounded_path(rx, ry, card_w, card_h, radius) {
            let mut fp = Paint::default();
            fp.set_color(if dark {
                rgba(0x00, 0x00, 0x00, 0xf8)
            } else {
                rgba(0xff, 0xff, 0xff, 0xfa)
            });
            fp.anti_alias = true;
            pix.fill_path(&body, &fp, FillRule::Winding, Transform::identity(), None);
            let mut ep = Paint::default();
            ep.set_color(if dark {
                rgba(0xff, 0xff, 0xff, 0x2a)
            } else {
                rgba(0x0f, 0x17, 0x2a, 0x1c)
            });
            ep.anti_alias = true;
            pix.stroke_path(
                &body,
                &ep,
                &Stroke {
                    width: 1.0 * s,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
        let fg = if dark {
            Color::rgb(0xff, 0xff, 0xff)
        } else {
            Color::rgb(0x0f, 0x17, 0x2a)
        };
        draw_text_wrapped(
            pix,
            fonts,
            swash,
            trimmed,
            rx + pad_x,
            ry + pad_y,
            inner_w,
            (card_h - pad_y * 2.0).max(18.0 * s),
            12.5 * s,
            Weight::SEMIBOLD,
            fg,
        );
        hits.hit_reply = Some(BoxF {
            x: rx,
            y: ry,
            w: card_w,
            h: card_h,
        });
    }

    struct RenderInput<'a> {
        s: f32,
        orb_lx: f32,
        orb_ly: f32,
        expand_left: bool,
        expand_up: bool,
        morph: f32,
        form: SurfaceForm,
        state: SurfaceState,
        dark: bool,
        full_mode: bool,
        mic_state: MicState,
        wave_bars: &'a [f32; WAVE_BARS],
        caption_sure: &'a str,
        caption_unsure: &'a str,
        hovered: bool,
        focused: bool,
        caret_visible: bool,
        caret: usize,
        text: &'a str,
        model_label: &'a str,
        model_is_local: bool,
        status_title: &'a str,
        status_detail: &'a str,
        recents: &'a [SurfaceRecent],
        session_label: &'a str,
        confirm: Option<&'a SurfaceConfirm>,
        reply_text: Option<&'a str>,
        orb_time: f32,
    }

    fn render_surface_frame(
        pix: &mut Pixmap,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        inp: &RenderInput<'_>,
    ) -> SurfaceHitRects {
        let s = inp.s;
        let mut hits = SurfaceHitRects::default();
        pix.fill(tiny_skia::Color::TRANSPARENT);

        let has_caption = !inp.caption_sure.is_empty() || !inp.caption_unsure.is_empty();
        let is_voice_error = inp.mic_state == MicState::Error;
        let has_status = (!matches!(inp.state, SurfaceState::Idle | SurfaceState::Typing)
            && !(inp.state == SurfaceState::WaitingConfirmation && inp.confirm.is_some()))
            || is_voice_error
            || has_caption
            || (!inp.status_detail.is_empty()
                && inp.state == SurfaceState::Idle
                && inp.mic_state != MicState::Off);
        let large_status = (matches!(
            inp.state,
            SurfaceState::Failed | SurfaceState::WaitingConfirmation
        ) || is_voice_error)
            && has_status;
        let status_h = if large_status {
            64.0
        } else if has_status {
            38.0
        } else {
            0.0
        };
        let pill_full_h = PILL_H + status_h;
        let panel_full_h = PANEL_H + status_h;

        // Smooth single-surface geometry interpolation from morph ∈ [0.0, 2.0]
        let p_pill = inp.morph.clamp(0.0, 1.0);
        let p_panel = (inp.morph - 1.0).clamp(0.0, 1.0);
        let bw = lerp(ORB_SIZE, PILL_W, p_pill) * s;
        let bh = if inp.morph <= 1.0 {
            lerp(ORB_SIZE, pill_full_h, p_pill) * s
        } else {
            lerp(pill_full_h, panel_full_h, p_panel) * s
        };
        let orb_px = ORB_SIZE * s;
        let bx = if inp.expand_left {
            inp.orb_lx + orb_px - bw
        } else {
            inp.orb_lx
        };
        let by = if inp.expand_up {
            inp.orb_ly + orb_px - bh
        } else {
            inp.orb_ly
        };
        let radius = if inp.morph <= 1.0 && !has_status {
            bh * 0.5
        } else {
            lerp(
                bh * 0.5,
                22.0 * s,
                (p_panel + if has_status { 0.88 } else { 0.0 }).clamp(0.0, 1.0),
            )
        };

        let pal = palette(inp.dark);
        let accent = state_accent(inp.state, inp.full_mode, pal);
        let is_orb_like = inp.morph < 0.25;
        let active_or_alert = inp.full_mode || inp.state != SurfaceState::Idle;

        if is_orb_like {
            hits.hit_orb = Some(BoxF {
                x: bx,
                y: by,
                w: bw,
                h: bh,
            });
            draw_orb_sphere(
                pix,
                bx,
                by,
                bw,
                bh,
                s,
                inp.dark,
                inp.hovered,
                accent,
                active_or_alert,
                inp.full_mode,
                inp.orb_time,
                inp.mic_state,
                inp.state,
            );
            // Official Aries emblem suspended cleanly inside the glass & constellation ring
            let ls = 19.5 * s;
            draw_aries_logo_transparent(pix, bx + (bw - ls) * 0.5, by + (bh - ls) * 0.5, ls, false);
            // Clickable mic state badge on Orb (grey Off, blue Listening, violet Thinking, amber Asking, green Done).
            let msz = 18.0 * s;
            let mx = bx + bw - msz * 0.72;
            let my = by + bh - msz * 0.72;
            let (mr, mg, mb) = inp.mic_state.color_rgb();
            draw_dot(
                pix,
                mx + msz * 0.5,
                my + msz * 0.5,
                msz * 0.5 + 1.4 * s,
                if inp.dark {
                    rgba(0x0b, 0x12, 0x20, 0xff)
                } else {
                    rgba(0xf7, 0xfa, 0xff, 0xff)
                },
            );
            draw_dot(
                pix,
                mx + msz * 0.5,
                my + msz * 0.5,
                msz * 0.5,
                rgba(mr, mg, mb, 0xff),
            );
            draw_icon_mic(
                pix,
                mx + msz * 0.5,
                my + msz * 0.5,
                s * 0.72,
                rgba(0xff, 0xff, 0xff, 0xff),
            );
            hits.hit_orb_mic = Some(BoxF {
                x: mx,
                y: my,
                w: msz,
                h: msz,
            });
            if let Some(conf) = inp.confirm {
                draw_confirm_card(
                    pix,
                    fonts,
                    swash,
                    conf,
                    bx,
                    by,
                    bw,
                    bh,
                    inp.expand_up,
                    CANVAS_W * s,
                    CANVAS_H * s,
                    s,
                    inp.dark,
                    &mut hits,
                );
            }
            return hits;
        }

        // Pill / Panel glass shell
        let glow_alpha = if inp.full_mode
            || matches!(
                inp.state,
                SurfaceState::Failed
                    | SurfaceState::Stopped
                    | SurfaceState::WaitingConfirmation
                    | SurfaceState::WaitingForUser
                    | SurfaceState::Paused
                    | SurfaceState::Done
                    | SurfaceState::Planning
                    | SurfaceState::Acting
            )
            || inp.focused
        {
            72
        } else if inp.dark {
            42
        } else {
            34
        };

        let edge = if inp.full_mode || inp.state == SurfaceState::Failed || is_voice_error {
            rgba(0xef, 0x44, 0x44, 0xcc)
        } else if matches!(
            inp.state,
            SurfaceState::WaitingConfirmation | SurfaceState::WaitingForUser | SurfaceState::Paused
        ) {
            rgba(accent.0, accent.1, accent.2, 0xc8)
        } else if inp.state == SurfaceState::Done {
            rgba(0x10, 0xb9, 0x81, 0xb8)
        } else if inp.focused || matches!(inp.state, SurfaceState::Planning | SurfaceState::Acting)
        {
            rgba(accent.0, accent.1, accent.2, 0xc4)
        } else if inp.dark {
            rgba(0xb9, 0xdb, 0xff, if inp.hovered { 0x62 } else { 0x3a })
        } else {
            rgba(0x0e, 0x1a, 0x2b, if inp.hovered { 0x3c } else { 0x24 })
        };

        draw_glass_shell(
            pix,
            bx,
            by,
            bw,
            bh,
            radius,
            s,
            inp.dark,
            inp.hovered,
            edge,
            (accent.0, accent.1, accent.2, glow_alpha),
            inp.full_mode,
        );

        hits.hit_shell = Some(BoxF {
            x: bx,
            y: by,
            w: bw,
            h: bh,
        });
        let top_h = PILL_H * s;

        // Clean circular official Aries logo badge inside the slim obsidian Pill (30×30)
        let badge_sz = 30.0 * s;
        let badge_x = bx + 6.0 * s;
        let badge_y = by + (top_h - badge_sz) * 0.5;
        let badge_fill = if inp.full_mode {
            rgba(0x99, 0x1b, 0x1b, 0xff)
        } else {
            rgba(0x0f, 0x6c, 0xbd, 0xff)
        };
        draw_dot(
            pix,
            badge_x + badge_sz * 0.5,
            badge_y + badge_sz * 0.5,
            badge_sz * 0.5,
            badge_fill,
        );
        let logo_sz = 20.0 * s;
        draw_aries_logo_transparent(
            pix,
            badge_x + (badge_sz - logo_sz) * 0.5,
            badge_y + (badge_sz - logo_sz) * 0.5,
            logo_sz,
            false,
        );

        // Only populate interactive controls once mostly expanded so text never clips mid-morph
        if inp.morph <= 0.72 {
            return hits;
        }

        // Ultra-clean resting capsule (Image 1) & active/listening capsule (Image 3) when not typing
        if inp.form == SurfaceForm::Pill && !inp.focused && inp.text.is_empty() && !inp.full_mode {
            let is_listening_or_active = inp.mic_state != MicState::Off
                || matches!(
                    inp.state,
                    SurfaceState::Planning
                        | SurfaceState::Acting
                        | SurfaceState::WaitingConfirmation
                        | SurfaceState::WaitingForUser
                        | SurfaceState::Paused
                );
            if !is_listening_or_active && inp.state == SurfaceState::Idle {
                // Resting Pill: [Aries logo]   Ask Aries…          [Alt+A]
                hits.hit_pill_mic = Some(BoxF {
                    x: badge_x,
                    y: badge_y,
                    w: badge_sz,
                    h: badge_sz,
                });
                let hk = "Alt+A";
                let hk_sz = 9.5 * s;
                let hk_w = measure_text(fonts, hk, hk_sz, Weight::MEDIUM);
                let chip_w = hk_w + 14.0 * s;
                let chip_h = 22.0 * s;
                let chip_x = bx + bw - 9.0 * s - chip_w;
                let chip_y = by + (top_h - chip_h) * 0.5;
                fill_round_rect(
                    pix,
                    chip_x,
                    chip_y,
                    chip_w,
                    chip_h,
                    chip_h * 0.5,
                    if inp.dark {
                        rgba(0xff, 0xff, 0xff, 0x16)
                    } else {
                        rgba(0x0f, 0x17, 0x2a, 0x0e)
                    },
                    None,
                );
                draw_text(
                    pix,
                    fonts,
                    swash,
                    hk,
                    chip_x + 7.0 * s,
                    chip_y + (chip_h - hk_sz * 1.32) * 0.5,
                    hk_w + 4.0 * s,
                    hk_sz,
                    Weight::MEDIUM,
                    pal.fg_muted,
                );
                let label_x = badge_x + badge_sz + 10.0 * s;
                let label_sz = 12.5 * s;
                draw_text(
                    pix,
                    fonts,
                    swash,
                    "Ask Aries…",
                    label_x,
                    by + (top_h - label_sz * 1.32) * 0.5,
                    (chip_x - label_x - 8.0 * s).max(40.0 * s),
                    label_sz,
                    Weight::MEDIUM,
                    if inp.hovered {
                        pal.fg_primary
                    } else {
                        pal.fg_secondary
                    },
                );
                hits.hit_input = Some(BoxF {
                    x: label_x,
                    y: by,
                    w: (chip_x - label_x).max(40.0 * s),
                    h: top_h,
                });
                if let Some(conf) = inp.confirm {
                    draw_confirm_card(
                        pix,
                        fonts,
                        swash,
                        conf,
                        bx,
                        by,
                        bw,
                        bh,
                        inp.expand_up,
                        CANVAS_W * s,
                        CANVAS_H * s,
                        s,
                        inp.dark,
                        &mut hits,
                    );
                } else if let Some(reply) = inp.reply_text {
                    draw_reply_bubble(
                        pix,
                        fonts,
                        swash,
                        reply,
                        bx,
                        by,
                        bw,
                        bh,
                        inp.expand_up,
                        CANVAS_W * s,
                        CANVAS_H * s,
                        s,
                        inp.dark,
                        &mut hits,
                    );
                }
                return hits;
            }
            if is_listening_or_active
                && inp.status_detail.is_empty()
                && !matches!(inp.state, SurfaceState::Paused | SurfaceState::Failed)
                && !is_voice_error
            {
                // Active / Listening Pill: [Aries logo]  State   [||||waveform||||]   [⚪■]
                hits.hit_pill_mic = Some(BoxF {
                    x: badge_x,
                    y: badge_y,
                    w: badge_sz,
                    h: badge_sz,
                });
                let stop_d = 24.0 * s;
                let stop_x = bx + bw - 9.0 * s - stop_d;
                let stop_y = by + (top_h - stop_d) * 0.5;
                let stop_cx = stop_x + stop_d * 0.5;
                let stop_cy = stop_y + stop_d * 0.5;
                draw_dot(
                    pix,
                    stop_cx,
                    stop_cy,
                    stop_d * 0.5,
                    if inp.dark {
                        rgba(0xf5, 0xf5, 0xf7, 0xf8)
                    } else {
                        rgba(0x11, 0x13, 0x18, 0xf2)
                    },
                );
                let sq = 7.5 * s;
                fill_round_rect(
                    pix,
                    stop_cx - sq * 0.5,
                    stop_cy - sq * 0.5,
                    sq,
                    sq,
                    1.6 * s,
                    if inp.dark {
                        rgba(0x00, 0x00, 0x00, 0xff)
                    } else {
                        rgba(0xff, 0xff, 0xff, 0xff)
                    },
                    None,
                );
                hits.hit_stop = Some(BoxF {
                    x: stop_x,
                    y: stop_y,
                    w: stop_d,
                    h: stop_d,
                });
                let status_word =
                    if inp.state == SurfaceState::Idle && inp.mic_state != MicState::Off {
                        inp.mic_state.label()
                    } else {
                        inp.status_title
                    };
                let label_x = badge_x + badge_sz + 10.0 * s;
                if inp.mic_state.is_wave_active() {
                    let label_sz = 10.8 * s;
                    draw_text(
                        pix,
                        fonts,
                        swash,
                        status_word,
                        label_x,
                        by + (top_h - label_sz * 1.32) * 0.5,
                        72.0 * s,
                        label_sz,
                        Weight::MEDIUM,
                        pal.fg_secondary,
                    );
                    draw_pill_waveform(
                        pix,
                        bx + bw * 0.5 + 8.0 * s,
                        by + top_h * 0.5,
                        24.0 * s,
                        2.5 * s,
                        2.4 * s,
                        s,
                        inp.mic_state,
                        inp.wave_bars,
                    );
                } else {
                    let label_sz = 13.0 * s;
                    draw_text(
                        pix,
                        fonts,
                        swash,
                        status_word,
                        label_x,
                        by + (top_h - label_sz * 1.32) * 0.5,
                        (stop_x - label_x - 10.0 * s).max(40.0 * s),
                        label_sz,
                        Weight::MEDIUM,
                        pal.fg_primary,
                    );
                }
                hits.hit_input = Some(BoxF {
                    x: label_x,
                    y: by,
                    w: (stop_x - label_x).max(40.0 * s),
                    h: top_h,
                });
                if has_caption {
                    let body_y = by + top_h;
                    stroke_line(
                        pix,
                        bx + 14.0 * s,
                        body_y,
                        bx + bw - 14.0 * s,
                        body_y,
                        1.0 * s,
                        pal.divider,
                    );
                    let sh = status_h * s;
                    let cap_y = body_y + (sh - 11.2 * s * 1.32) * 0.5;
                    let mut cap_x = bx + 18.0 * s;
                    let max_cw = bw - 36.0 * s;
                    if !inp.caption_sure.is_empty() {
                        let sw = measure_text(fonts, inp.caption_sure, 11.2 * s, Weight::SEMIBOLD);
                        draw_text(
                            pix,
                            fonts,
                            swash,
                            inp.caption_sure,
                            cap_x,
                            cap_y,
                            max_cw,
                            11.2 * s,
                            Weight::SEMIBOLD,
                            pal.fg_primary,
                        );
                        cap_x += sw + 5.0 * s;
                    }
                    if !inp.caption_unsure.is_empty() && cap_x < bx + bw - 22.0 * s {
                        draw_text(
                            pix,
                            fonts,
                            swash,
                            inp.caption_unsure,
                            cap_x,
                            cap_y,
                            (bx + bw - 18.0 * s - cap_x).max(20.0 * s),
                            11.2 * s,
                            Weight::NORMAL,
                            pal.fg_muted,
                        );
                    }
                }
                if let Some(conf) = inp.confirm {
                    draw_confirm_card(
                        pix,
                        fonts,
                        swash,
                        conf,
                        bx,
                        by,
                        bw,
                        bh,
                        inp.expand_up,
                        CANVAS_W * s,
                        CANVAS_H * s,
                        s,
                        inp.dark,
                        &mut hits,
                    );
                } else if let Some(reply) = inp.reply_text {
                    draw_reply_bubble(
                        pix,
                        fonts,
                        swash,
                        reply,
                        bx,
                        by,
                        bw,
                        bh,
                        inp.expand_up,
                        CANVAS_W * s,
                        CANVAS_H * s,
                        s,
                        inp.dark,
                        &mut hits,
                    );
                }
                return hits;
            }
        }

        // Collapse button (shrinks straight back to Orb)
        let btn_sz = 28.0 * s;
        let col_x = bx + bw - 11.0 * s - btn_sz;
        let btn_y = by + (top_h - btn_sz) * 0.5;
        fill_round_rect(
            pix,
            col_x,
            btn_y,
            btn_sz,
            btn_sz,
            btn_sz * 0.5,
            pal.btn_bg,
            Some((pal.btn_border, 0.85 * s)),
        );
        draw_icon_collapse(pix, col_x + btn_sz * 0.5, btn_y + btn_sz * 0.5, s, pal.icon);
        hits.hit_collapse = Some(BoxF {
            x: col_x,
            y: btn_y,
            w: btn_sz,
            h: btn_sz,
        });

        // Mic button on Pill using unified MicState color token (expand button removed; collapse kept)
        let mic_x = col_x - 5.0 * s - btn_sz;
        let (mr, mg, mb) = inp.mic_state.color_rgb();
        let mic_bg = if inp.mic_state == MicState::Off {
            pal.btn_bg
        } else {
            rgba(mr, mg, mb, 0x38)
        };
        let mic_border = if inp.mic_state == MicState::Off {
            pal.btn_border
        } else {
            rgba(mr, mg, mb, 0xd8)
        };
        fill_round_rect(
            pix,
            mic_x,
            btn_y,
            btn_sz,
            btn_sz,
            btn_sz * 0.5,
            mic_bg,
            Some((mic_border, 0.9 * s)),
        );
        draw_icon_mic(
            pix,
            mic_x + btn_sz * 0.5,
            btn_y + btn_sz * 0.5,
            s * 0.92,
            rgba(mr, mg, mb, 0xff),
        );
        hits.hit_pill_mic = Some(BoxF {
            x: mic_x,
            y: btn_y,
            w: btn_sz,
            h: btn_sz,
        });

        let mut right_edge = mic_x - 8.0 * s;

        // Stop button when active
        let show_stop = matches!(
            inp.state,
            SurfaceState::Planning
                | SurfaceState::Acting
                | SurfaceState::WaitingConfirmation
                | SurfaceState::WaitingForUser
                | SurfaceState::Paused
                | SurfaceState::Failed
        );
        if show_stop {
            let sb_w = 58.0 * s;
            let sb_h = 28.0 * s;
            let sb_x = right_edge - sb_w;
            let sb_y = by + (top_h - sb_h) * 0.5;
            fill_round_rect(
                pix,
                sb_x,
                sb_y,
                sb_w,
                sb_h,
                sb_h * 0.5,
                pal.danger_bg,
                Some((pal.danger_border, 0.9 * s)),
            );
            let sq_col = if inp.dark {
                rgba(0xfc, 0xa5, 0xa5, 0xff)
            } else {
                rgba(0xb9, 0x1c, 0x1c, 0xff)
            };
            draw_icon_stop_square(pix, sb_x + 12.0 * s, sb_y + sb_h * 0.5, s, sq_col);
            draw_text(
                pix,
                fonts,
                swash,
                "Stop",
                sb_x + 21.0 * s,
                sb_y + 6.5 * s,
                sb_w - 22.0 * s,
                11.5 * s,
                Weight::SEMIBOLD,
                pal.danger_fg,
            );
            hits.hit_stop = Some(BoxF {
                x: sb_x,
                y: sb_y,
                w: sb_w,
                h: sb_h,
            });
            right_edge = sb_x - 8.0 * s;
        }

        // Sleek model capsule chip (only when Pill is idle/empty typing so input stays roomy)
        if !show_stop && inp.text.is_empty() && !inp.model_label.is_empty() {
            let label = if inp.model_label.chars().count() > 18 {
                inp.model_label.chars().take(17).collect::<String>() + "…"
            } else {
                inp.model_label.to_string()
            };
            let mw = measure_text(fonts, &label, 10.5 * s, Weight::MEDIUM);
            let chip_w = mw + 22.0 * s;
            let chip_h = 24.0 * s;
            let chip_x = right_edge - chip_w;
            let chip_y = by + (top_h - chip_h) * 0.5;
            fill_round_rect(
                pix,
                chip_x,
                chip_y,
                chip_w,
                chip_h,
                chip_h * 0.5,
                pal.btn_bg,
                Some((pal.btn_border, 0.8 * s)),
            );
            let dot_c = if inp.model_is_local {
                rgba(0x10, 0xb9, 0x81, 0xff)
            } else {
                pal.accent
            };
            draw_dot(pix, chip_x + 9.0 * s, chip_y + chip_h * 0.5, 2.7 * s, dot_c);
            draw_text(
                pix,
                fonts,
                swash,
                &label,
                chip_x + 15.0 * s,
                chip_y + 5.0 * s,
                mw + 6.0 * s,
                10.5 * s,
                Weight::MEDIUM,
                pal.fg_muted,
            );
            right_edge = chip_x - 8.0 * s;
        }

        // Full mode indicator badge
        if inp.full_mode {
            let fw = 44.0 * s;
            let fh = 22.0 * s;
            let fx = right_edge - fw;
            let fy = by + (top_h - fh) * 0.5;
            fill_round_rect(
                pix,
                fx,
                fy,
                fw,
                fh,
                fh * 0.5,
                pal.danger_bg,
                Some((pal.danger_border, 0.9 * s)),
            );
            let tw = measure_text(fonts, "FULL", 9.5 * s, Weight::BOLD);
            draw_text(
                pix,
                fonts,
                swash,
                "FULL",
                fx + (fw - tw) * 0.5,
                fy + 4.5 * s,
                fw,
                9.5 * s,
                Weight::BOLD,
                pal.danger_fg,
            );
            right_edge = fx - 8.0 * s;
        }

        // Text input region + single-line horizontal scrolling + strict clip + live caret
        let ix = badge_x + badge_sz + 11.0 * s;
        let iw = (right_edge - ix).max(80.0 * s);
        hits.hit_input = Some(BoxF {
            x: ix,
            y: by,
            w: iw,
            h: top_h,
        });
        let font_sz = 14.0 * s;
        let iy = by + (top_h - font_sz * 1.32) * 0.5;
        let clip_x0 = ix;
        let clip_x1 = ix + iw;
        let byte_pos = char_to_byte(inp.text, inp.caret);
        let caret_offset = if inp.text.is_empty() {
            0.0
        } else {
            measure_text(fonts, &inp.text[..byte_pos], font_sz, Weight::NORMAL)
        };
        let scroll_pad = 4.0 * s;
        let scroll_x = if caret_offset > iw - scroll_pad {
            caret_offset - (iw - scroll_pad)
        } else {
            0.0
        };
        if inp.text.is_empty() {
            draw_text_clipped(
                pix,
                fonts,
                swash,
                "Ask Aries…",
                ix,
                iy,
                iw,
                clip_x0,
                by,
                clip_x1,
                by + top_h,
                font_sz,
                Weight::NORMAL,
                pal.fg_muted,
                false,
            );
        } else {
            draw_text_clipped(
                pix,
                fonts,
                swash,
                inp.text,
                ix - scroll_x,
                iy,
                10000.0,
                clip_x0,
                by,
                clip_x1,
                by + top_h,
                font_sz,
                Weight::NORMAL,
                pal.fg_primary,
                false,
            );
        }
        if inp.focused && inp.caret_visible {
            let cx = (ix + caret_offset - scroll_x).clamp(ix, (ix + iw - 1.5 * s).max(ix));
            stroke_line(
                pix,
                cx,
                by + 11.5 * s,
                cx,
                by + top_h - 11.5 * s,
                1.6 * s,
                pal.accent,
            );
        }

        // Status strip (when not Idle/Typing, or when voice error / live caption is active)
        let mut body_y = by + top_h;
        if has_status {
            stroke_line(
                pix,
                bx + 14.0 * s,
                body_y,
                bx + bw - 14.0 * s,
                body_y,
                1.0 * s,
                pal.divider,
            );
            let sh = status_h * s;
            let dot_x = bx + 20.0 * s;
            let tx = bx + 32.0 * s;
            let max_tw = bw
                - (if inp.state == SurfaceState::Paused {
                    116.0
                } else {
                    48.0
                }) * s;
            let st_col = if is_voice_error {
                rgba(0xef, 0x44, 0x44, 0xff)
            } else {
                rgba(accent.0, accent.1, accent.2, 0xff)
            };
            if large_status {
                let title = if is_voice_error
                    && (inp.status_title.is_empty() || inp.status_title == "Ready")
                {
                    "Voice error"
                } else {
                    inp.status_title
                };
                let detail = if is_voice_error && inp.status_detail.is_empty() {
                    "Microphone or transcription failed."
                } else {
                    inp.status_detail
                };
                draw_dot(pix, dot_x, body_y + 18.0 * s, 4.0 * s, st_col);
                draw_text(
                    pix,
                    fonts,
                    swash,
                    title,
                    tx,
                    body_y + 10.0 * s,
                    max_tw,
                    12.5 * s,
                    Weight::SEMIBOLD,
                    pal.fg_primary,
                );
                draw_text(
                    pix,
                    fonts,
                    swash,
                    detail,
                    tx,
                    body_y + 30.0 * s,
                    max_tw,
                    11.0 * s,
                    Weight::NORMAL,
                    pal.fg_secondary,
                );
            } else if has_caption {
                let cap_y = body_y + (sh - 11.2 * s * 1.32) * 0.5;
                let mut cap_x = bx + 18.0 * s;
                let max_cw = max_tw + 10.0 * s;
                if !inp.caption_sure.is_empty() {
                    let sw = measure_text(fonts, inp.caption_sure, 11.2 * s, Weight::SEMIBOLD);
                    draw_text(
                        pix,
                        fonts,
                        swash,
                        inp.caption_sure,
                        cap_x,
                        cap_y,
                        max_cw,
                        11.2 * s,
                        Weight::SEMIBOLD,
                        pal.fg_primary,
                    );
                    cap_x += sw + 5.0 * s;
                }
                if !inp.caption_unsure.is_empty() && cap_x < bx + bw - 22.0 * s {
                    draw_text(
                        pix,
                        fonts,
                        swash,
                        inp.caption_unsure,
                        cap_x,
                        cap_y,
                        (bx + bw - 18.0 * s - cap_x).max(20.0 * s),
                        11.2 * s,
                        Weight::NORMAL,
                        pal.fg_muted,
                    );
                }
            } else if inp.mic_state.is_wave_active() {
                draw_dot(pix, dot_x, body_y + sh * 0.5, 3.6 * s, st_col);
                let line = if inp.status_detail.is_empty() {
                    inp.mic_state.label().to_string()
                } else {
                    format!("{} · {}", inp.mic_state.label(), inp.status_detail)
                };
                let wave_reserve = 116.0 * s;
                draw_text(
                    pix,
                    fonts,
                    swash,
                    &line,
                    tx,
                    body_y + (sh - 11.2 * s * 1.32) * 0.5,
                    (max_tw - wave_reserve).max(60.0 * s),
                    11.2 * s,
                    Weight::MEDIUM,
                    pal.fg_primary,
                );
                draw_pill_waveform(
                    pix,
                    bx + bw - 68.0 * s,
                    body_y + sh * 0.5,
                    20.0 * s,
                    2.0 * s,
                    2.0 * s,
                    s,
                    inp.mic_state,
                    inp.wave_bars,
                );
            } else {
                draw_dot(pix, dot_x, body_y + sh * 0.5, 3.6 * s, st_col);
                let line = if inp.status_detail.is_empty() {
                    inp.status_title.to_string()
                } else {
                    format!("{} · {}", inp.status_title, inp.status_detail)
                };
                draw_text(
                    pix,
                    fonts,
                    swash,
                    &line,
                    tx,
                    body_y + (sh - 11.5 * s * 1.32) * 0.5,
                    max_tw,
                    11.5 * s,
                    Weight::MEDIUM,
                    pal.fg_primary,
                );
            }
            if inp.state == SurfaceState::Paused {
                let rb_w = 68.0 * s;
                let rb_h = 26.0 * s;
                let rb_x = bx + bw - 14.0 * s - rb_w;
                let rb_y = body_y + (sh - rb_h) * 0.5;
                fill_round_rect(pix, rb_x, rb_y, rb_w, rb_h, rb_h * 0.5, pal.accent, None);
                let rtw = measure_text(fonts, "Resume", 11.0 * s, Weight::SEMIBOLD);
                draw_text(
                    pix,
                    fonts,
                    swash,
                    "Resume",
                    rb_x + (rb_w - rtw) * 0.5,
                    rb_y + 5.5 * s,
                    rb_w,
                    11.0 * s,
                    Weight::SEMIBOLD,
                    if inp.dark {
                        Color::rgb(0x06, 0x16, 0x26)
                    } else {
                        Color::rgb(0xff, 0xff, 0xff)
                    },
                );
                hits.hit_resume = Some(BoxF {
                    x: rb_x,
                    y: rb_y,
                    w: rb_w,
                    h: rb_h,
                });
            }
            body_y += sh;
        }

        // Panel body (drawn smoothly once morph > 1.55)
        if inp.morph > 1.55 && bh - (body_y - by) > 120.0 * s {
            stroke_line(
                pix,
                bx + 14.0 * s,
                body_y,
                bx + bw - 14.0 * s,
                body_y,
                1.0 * s,
                pal.divider,
            );
            let py = body_y + 12.0 * s;
            let px = bx + 14.0 * s;
            let pw = bw - 28.0 * s;

            // Quick settings strip (compact, calm, NEVER offers Switch to Full)
            let qs_h = 38.0 * s;
            fill_round_rect(
                pix,
                px,
                py,
                pw,
                qs_h,
                12.0 * s,
                pal.card_bg,
                Some((pal.card_border, 0.9 * s)),
            );

            // Theme toggle pill with crisp sun/moon vector icon
            let tb_w = 72.0 * s;
            let tb_h = 26.0 * s;
            let tb_x = px + 6.0 * s;
            let tb_y = py + (qs_h - tb_h) * 0.5;
            fill_round_rect(
                pix,
                tb_x,
                tb_y,
                tb_w,
                tb_h,
                tb_h * 0.5,
                pal.btn_bg,
                Some((pal.btn_border, 0.85 * s)),
            );
            draw_icon_theme(
                pix,
                tb_x + 14.0 * s,
                tb_y + tb_h * 0.5,
                s * 0.9,
                inp.dark,
                pal.icon,
            );
            let theme_lbl = if inp.dark { "Dark" } else { "Light" };
            draw_text(
                pix,
                fonts,
                swash,
                theme_lbl,
                tb_x + 25.0 * s,
                tb_y + 5.5 * s,
                tb_w - 26.0 * s,
                11.0 * s,
                Weight::SEMIBOLD,
                pal.fg_primary,
            );
            hits.hit_theme = Some(BoxF {
                x: tb_x,
                y: tb_y,
                w: tb_w,
                h: tb_h,
            });

            if inp.full_mode {
                let ab_w = 100.0 * s;
                let ab_h = 26.0 * s;
                let ab_x = px + pw - 6.0 * s - ab_w;
                let ab_y = py + (qs_h - ab_h) * 0.5;
                fill_round_rect(
                    pix,
                    ab_x,
                    ab_y,
                    ab_w,
                    ab_h,
                    ab_h * 0.5,
                    pal.danger_bg,
                    Some((pal.danger_border, 0.9 * s)),
                );
                let atw = measure_text(fonts, "Switch to Ask", 10.5 * s, Weight::SEMIBOLD);
                draw_text(
                    pix,
                    fonts,
                    swash,
                    "Switch to Ask",
                    ab_x + (ab_w - atw) * 0.5,
                    ab_y + 5.5 * s,
                    ab_w,
                    10.5 * s,
                    Weight::SEMIBOLD,
                    pal.danger_fg,
                );
                hits.hit_ask = Some(BoxF {
                    x: ab_x,
                    y: ab_y,
                    w: ab_w,
                    h: ab_h,
                });
            } else {
                let mb_w = 88.0 * s;
                let mb_h = 24.0 * s;
                let mb_x = px + pw - 7.0 * s - mb_w;
                let mb_y = py + (qs_h - mb_h) * 0.5;
                fill_round_rect(
                    pix,
                    mb_x,
                    mb_y,
                    mb_w,
                    mb_h,
                    mb_h * 0.5,
                    pal.ok_bg,
                    Some((pal.ok_border, 0.85 * s)),
                );
                draw_dot(
                    pix,
                    mb_x + 11.0 * s,
                    mb_y + mb_h * 0.5,
                    2.8 * s,
                    if inp.dark {
                        rgba(0x34, 0xd3, 0x99, 0xff)
                    } else {
                        rgba(0x05, 0x96, 0x69, 0xff)
                    },
                );
                draw_text(
                    pix,
                    fonts,
                    swash,
                    "Ask · Safe",
                    mb_x + 19.0 * s,
                    mb_y + 5.0 * s,
                    mb_w - 20.0 * s,
                    10.5 * s,
                    Weight::SEMIBOLD,
                    pal.ok_fg,
                );
            }

            // Compact session bar inside Panel (+ New session with isolated context)
            let mut ry = py + qs_h + 8.0 * s;
            let ses_h = 30.0 * s;
            fill_round_rect(
                pix,
                px,
                ry,
                pw,
                ses_h,
                10.0 * s,
                pal.card_bg,
                Some((pal.card_border, 0.85 * s)),
            );
            let ses_lbl = if inp.session_label.trim().is_empty() {
                "Session 1"
            } else {
                inp.session_label.trim()
            };
            let nb_w = 56.0 * s;
            let nb_h = 22.0 * s;
            let nb_x = px + pw - 5.0 * s - nb_w;
            let nb_y = ry + (ses_h - nb_h) * 0.5;
            draw_dot(
                pix,
                px + 11.0 * s,
                ry + ses_h * 0.5,
                2.8 * s,
                rgba(0x0a, 0x84, 0xff, 0xff),
            );
            draw_text(
                pix,
                fonts,
                swash,
                ses_lbl,
                px + 20.0 * s,
                ry + (ses_h - 10.8 * s * 1.32) * 0.5,
                (nb_x - px - 26.0 * s).max(40.0 * s),
                10.8 * s,
                Weight::SEMIBOLD,
                pal.fg_primary,
            );
            fill_round_rect(
                pix,
                nb_x,
                nb_y,
                nb_w,
                nb_h,
                nb_h * 0.5,
                rgba(0x0a, 0x84, 0xff, 0xff),
                None,
            );
            let ntw = measure_text(fonts, "+ New", 10.0 * s, Weight::SEMIBOLD);
            draw_text(
                pix,
                fonts,
                swash,
                "+ New",
                nb_x + (nb_w - ntw) * 0.5,
                nb_y + (nb_h - 10.0 * s * 1.32) * 0.5,
                nb_w,
                10.0 * s,
                Weight::SEMIBOLD,
                Color::rgb(0xff, 0xff, 0xff),
            );
            hits.hit_new_session = Some(BoxF {
                x: nb_x,
                y: nb_y,
                w: nb_w,
                h: nb_h,
            });

            // Recent requests list
            ry += ses_h + 10.0 * s;
            draw_text(
                pix,
                fonts,
                swash,
                "RECENT REQUESTS",
                px + 4.0 * s,
                ry,
                pw,
                9.8 * s,
                Weight::SEMIBOLD,
                pal.fg_muted,
            );
            ry += 18.0 * s;
            if inp.recents.is_empty() {
                let eh = 56.0 * s;
                fill_round_rect(
                    pix,
                    px,
                    ry,
                    pw,
                    eh,
                    12.0 * s,
                    pal.card_bg,
                    Some((pal.card_border, 0.8 * s)),
                );
                draw_text(
                    pix,
                    fonts,
                    swash,
                    "No recent commands yet.",
                    px + 14.0 * s,
                    ry + 19.0 * s,
                    pw - 28.0 * s,
                    11.5 * s,
                    Weight::NORMAL,
                    pal.fg_muted,
                );
            } else {
                for item in inp.recents.iter().take(3) {
                    let rh = 42.0 * s;
                    if ry + rh > by + bh - 34.0 * s {
                        break;
                    }
                    fill_round_rect(
                        pix,
                        px,
                        ry,
                        pw,
                        rh,
                        11.0 * s,
                        pal.card_bg,
                        Some((pal.card_border, 0.85 * s)),
                    );
                    // Small cobalt accent dot on the left
                    draw_dot(
                        pix,
                        px + 13.0 * s,
                        ry + rh * 0.5,
                        2.6 * s,
                        if item.zero_calls {
                            if inp.dark {
                                rgba(0x34, 0xd3, 0x99, 0xff)
                            } else {
                                rgba(0x05, 0x96, 0x69, 0xff)
                            }
                        } else {
                            pal.accent
                        },
                    );
                    let badge_reserve = if item.zero_calls { 62.0 * s } else { 14.0 * s };
                    draw_text(
                        pix,
                        fonts,
                        swash,
                        &item.title,
                        px + 24.0 * s,
                        ry + 6.5 * s,
                        pw - 24.0 * s - badge_reserve,
                        11.8 * s,
                        Weight::SEMIBOLD,
                        pal.fg_primary,
                    );
                    draw_text(
                        pix,
                        fonts,
                        swash,
                        &item.meta,
                        px + 24.0 * s,
                        ry + 22.5 * s,
                        pw - 24.0 * s - badge_reserve,
                        10.2 * s,
                        Weight::NORMAL,
                        if item.zero_calls {
                            pal.ok_fg
                        } else {
                            pal.fg_muted
                        },
                    );
                    if item.zero_calls {
                        let zw = 48.0 * s;
                        let zh = 18.0 * s;
                        let zx = px + pw - 10.0 * s - zw;
                        let zy = ry + (rh - zh) * 0.5;
                        fill_round_rect(
                            pix,
                            zx,
                            zy,
                            zw,
                            zh,
                            zh * 0.5,
                            pal.ok_bg,
                            Some((pal.ok_border, 0.75 * s)),
                        );
                        draw_text(
                            pix,
                            fonts,
                            swash,
                            "0 calls",
                            zx + 8.0 * s,
                            zy + 2.5 * s,
                            zw,
                            9.2 * s,
                            Weight::SEMIBOLD,
                            pal.ok_fg,
                        );
                    }
                    hits.hit_recents.push((
                        BoxF {
                            x: px,
                            y: ry,
                            w: pw,
                            h: rh,
                        },
                        item.title.clone(),
                    ));
                    ry += rh + 6.0 * s;
                }
            }

            // Footer hint bar with subtle divider
            let foot_y = by + bh - 28.0 * s;
            stroke_line(
                pix,
                bx + 14.0 * s,
                foot_y,
                bx + bw - 14.0 * s,
                foot_y,
                0.85 * s,
                pal.divider,
            );
            let hint = "Drag to move · Esc shrinks · Alt+S stops";
            let hw = measure_text(fonts, hint, 9.8 * s, Weight::NORMAL);
            draw_text(
                pix,
                fonts,
                swash,
                hint,
                bx + (bw - hw) * 0.5,
                foot_y + 7.5 * s,
                bw - 24.0 * s,
                9.8 * s,
                Weight::NORMAL,
                pal.fg_muted,
            );
        }

        // Draw floating confirm card (or reply bubble when voice reply is off) beneath Pill/Orb.
        if let Some(conf) = inp.confirm {
            draw_confirm_card(
                pix,
                fonts,
                swash,
                conf,
                bx,
                by,
                bw,
                bh,
                inp.expand_up,
                CANVAS_W * s,
                CANVAS_H * s,
                s,
                inp.dark,
                &mut hits,
            );
        } else if inp.form == SurfaceForm::Pill
            && let Some(reply) = inp.reply_text
        {
            draw_reply_bubble(
                pix,
                fonts,
                swash,
                reply,
                bx,
                by,
                bw,
                bh,
                inp.expand_up,
                CANVAS_W * s,
                CANVAS_H * s,
                s,
                inp.dark,
                &mut hits,
            );
        }

        hits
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

        fn canvas_origin_for(
            &self,
            s: f32,
            expand_left: bool,
            expand_up: bool,
        ) -> (i32, i32, f32, f32) {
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

        fn canvas_origin(&self, s: f32) -> (i32, i32, f32, f32) {
            let (expand_left, expand_up) = self.rendered_expand;
            self.canvas_origin_for(s, expand_left, expand_up)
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
                    if next == SurfaceForm::Orb {
                        SetTimer(self.hwnd, TIMER_ORB_ANIM, ORB_ANIM_MS, None);
                    } else {
                        KillTimer(self.hwnd, TIMER_ORB_ANIM);
                    }
                }
            } else {
                self.morph = to;
                self.morph_from = to;
                self.morph_to = to;
                self.animating = false;
                unsafe {
                    KillTimer(self.hwnd, TIMER_ANIM);
                    KillTimer(self.hwnd, TIMER_ORB_ANIM);
                }
            }
            self.sync_wave_timer();
            self.render_and_present();
        }

        fn sync_wave_timer(&mut self) {
            let want = self.mic_state.is_wave_active() && self.form != SurfaceForm::Orb;
            if want && !self.wave_timer_on {
                self.wave_epoch = Instant::now();
                unsafe {
                    SetTimer(self.hwnd, TIMER_WAVE, WAVE_ANIM_MS, None);
                }
                self.wave_timer_on = true;
            } else if !want && self.wave_timer_on {
                unsafe {
                    KillTimer(self.hwnd, TIMER_WAVE);
                }
                self.wave_timer_on = false;
            }
        }

        fn tick_wave(&mut self) {
            if !self.mic_state.is_wave_active() || self.form == SurfaceForm::Orb {
                self.wave_bars = [0.0; WAVE_BARS];
                self.sync_wave_timer();
                return;
            }
            let snap = self.audio_meter.as_ref().map(|m| m.snapshot());
            let now_ms = AudioMeter::monotonic_ms();
            let elapsed_s = self.wave_epoch.elapsed().as_secs_f32();
            let mut targets = [0.0f32; WAVE_BARS];
            compute_wave_targets(
                self.mic_state,
                snap,
                now_ms,
                elapsed_s,
                animations_enabled(),
                &mut targets,
            );
            smooth_wave_bars(&mut self.wave_bars, &targets);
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
            // Only recompute expansion direction when idle as Orb (never flip mid-drag or
            // while a Pill/Panel is open, so dragging tracks the cursor without jumping sides).
            let (expand_left, expand_up) = if !self.dragging && self.form == SurfaceForm::Orb {
                self.expand_dirs(s)
            } else {
                self.rendered_expand
            };
            self.rendered_expand = (expand_left, expand_up);
            let (win_x, win_y, orb_lx, orb_ly) = self.canvas_origin_for(s, expand_left, expand_up);

            let Some(mut cache) = self.cache.take() else {
                return;
            };
            let inp = RenderInput {
                s,
                orb_lx,
                orb_ly,
                expand_left,
                expand_up,
                morph: self.morph,
                form: self.form,
                state: self.state,
                dark: self.dark,
                full_mode: self.full_mode,
                mic_state: self.mic_state,
                wave_bars: &self.wave_bars,
                caption_sure: &self.caption_sure,
                caption_unsure: &self.caption_unsure,
                hovered: self.hovered,
                focused: self.focused,
                caret_visible: self.caret_visible,
                caret: self.caret,
                text: &self.text,
                model_label: &self.model_label,
                model_is_local: self.model_is_local,
                status_title: &self.status_title,
                status_detail: &self.status_detail,
                recents: &self.recents,
                session_label: &self.session_label,
                confirm: self.confirm.as_ref(),
                reply_text: self.reply_text.as_deref(),
                orb_time: if animations_enabled() {
                    self.orb_epoch.elapsed().as_secs_f32()
                } else {
                    0.35
                },
            };
            let hits = render_surface_frame(&mut cache.pix, &mut self.fonts, &mut self.swash, &inp);
            self.hit_orb = hits.hit_orb;
            self.hit_orb_mic = hits.hit_orb_mic;
            self.hit_shell = hits.hit_shell;
            self.hit_collapse = hits.hit_collapse;
            self.hit_pill_mic = hits.hit_pill_mic;
            self.hit_stop = hits.hit_stop;
            self.hit_resume = hits.hit_resume;
            self.hit_theme = hits.hit_theme;
            self.hit_ask = hits.hit_ask;
            self.hit_input = hits.hit_input;
            self.hit_recents = hits.hit_recents;
            self.hit_confirm_allow = hits.hit_confirm_allow;
            self.hit_confirm_deny = hits.hit_confirm_deny;
            self.hit_new_session = hits.hit_new_session;
            self.hit_reply = hits.hit_reply;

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
                // Own-HUD focus only: `self.hwnd` is Aries's own command surface window.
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

        fn collapse_to_orb(&mut self) {
            unsafe {
                KillTimer(self.hwnd, TIMER_CARET);
                KillTimer(self.hwnd, TIMER_WAVE);
            }
            self.wave_timer_on = false;
            self.wave_bars = [0.0; WAVE_BARS];
            self.focused = false;
            self.caret_visible = false;
            self.user_collapsed = true;
            self.reply_text = None;
            self.set_no_activate(true);
            self.set_form(SurfaceForm::Orb);
        }

        fn step_back(&mut self) {
            if self.form == SurfaceForm::Panel {
                self.set_form(SurfaceForm::Pill);
            } else if self.form == SurfaceForm::Pill {
                self.collapse_to_orb();
            }
        }

        fn submit_text(&mut self, text: String) {
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            self.history.push(&trimmed);
            self.reply_text = None;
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

    /// Keep only the latest short chunk of words so the command bar reply line behaves
    /// like concise replacing chat captions instead of growing forever.
    fn short_reply_chunk(text: &str, max_words: usize) -> String {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return String::new();
        }
        if words.len() <= max_words {
            return words.join(" ");
        }
        words[words.len() - max_words..].join(" ")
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
                    st.user_collapsed = false;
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
                SurfaceCmd::CollapseToOrb => st.collapse_to_orb(),
                SurfaceCmd::SetStatus {
                    state,
                    title,
                    detail,
                } => {
                    st.state = state;
                    st.status_title = title;
                    st.status_detail = detail;
                    // Permission requests and failures ALWAYS surface, even if previously minimized!
                    if (matches!(
                        state,
                        SurfaceState::WaitingConfirmation | SurfaceState::Failed
                    ) || (!st.user_collapsed
                        && matches!(state, SurfaceState::WaitingForUser | SurfaceState::Paused)))
                        && st.form == SurfaceForm::Orb
                    {
                        if state == SurfaceState::Failed {
                            st.user_collapsed = false;
                        }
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
                SurfaceCmd::SetMicState(ms) => {
                    st.mic_state = ms;
                    if !ms.is_wave_active() {
                        st.wave_bars = [0.0; WAVE_BARS];
                    }
                    if matches!(ms, MicState::Off | MicState::Done) {
                        st.live_caption.clear();
                        st.caption_sure.clear();
                        st.caption_unsure.clear();
                    }
                    if matches!(ms, MicState::Listening | MicState::Error) {
                        st.user_collapsed = false;
                        if st.form == SurfaceForm::Orb {
                            st.set_form(SurfaceForm::Pill);
                        }
                    }
                    st.sync_wave_timer();
                    if st.mic_state.is_wave_active() && st.form != SurfaceForm::Orb {
                        st.tick_wave();
                    } else {
                        st.render_and_present();
                    }
                }
                SurfaceCmd::AttachAudioMeter(meter) => {
                    st.audio_meter = Some(meter);
                }
                SurfaceCmd::SetLiveCaption {
                    final_text,
                    interim_text,
                } => {
                    if final_text.trim().is_empty() && interim_text.trim().is_empty() {
                        st.live_caption.clear();
                        st.caption_sure.clear();
                        st.caption_unsure.clear();
                    } else {
                        st.live_caption.set_text(&final_text, &interim_text);
                        let fitted = st.live_caption.fit_chars(46);
                        st.caption_sure = fitted.sure;
                        st.caption_unsure = fitted.unsure;
                    }
                    st.render_and_present();
                }
                SurfaceCmd::SetRecents(r) => {
                    st.recents = r;
                    if st.form == SurfaceForm::Panel {
                        st.render_and_present();
                    }
                }
                SurfaceCmd::SetSessionLabel(lbl) => {
                    st.session_label = lbl;
                    st.render_and_present();
                }
                SurfaceCmd::SetConfirm(conf) => {
                    st.confirm = conf;
                    st.render_and_present();
                }
                SurfaceCmd::SetReply(reply) => {
                    // Show only a short rolling chunk (last ~8 words), replacing previous text.
                    // Never auto-expand if the user minimized the command bar!
                    st.reply_text = reply
                        .map(|s| short_reply_chunk(&s, 8))
                        .filter(|s| !s.is_empty());
                    if st.reply_text.is_some() && !st.user_collapsed && st.form == SurfaceForm::Orb
                    {
                        st.set_form(SurfaceForm::Pill);
                    } else {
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
                    if st.hit_confirm_allow.is_some_and(|b| b.contains(lx, ly)) {
                        let _ = st.events.send(SurfaceEvent::ConfirmAllow);
                        return;
                    }
                    if st.hit_confirm_deny.is_some_and(|b| b.contains(lx, ly)) {
                        let _ = st.events.send(SurfaceEvent::ConfirmDeny);
                        return;
                    }
                    if st.hit_new_session.is_some_and(|b| b.contains(lx, ly)) {
                        let _ = st.events.send(SurfaceEvent::NewSession);
                        return;
                    }
                    if st.hit_reply.is_some_and(|b| b.contains(lx, ly)) {
                        st.reply_text = None;
                        let _ = st.events.send(SurfaceEvent::DismissReply);
                        st.render_and_present();
                        return;
                    }
                    if st.hit_orb_mic.is_some_and(|b| b.contains(lx, ly))
                        || st.hit_pill_mic.is_some_and(|b| b.contains(lx, ly))
                    {
                        let _ = st.events.send(SurfaceEvent::ToggleMic);
                        return;
                    }
                    if st.hit_collapse.is_some_and(|b| b.contains(lx, ly)) {
                        st.collapse_to_orb();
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
                            st.user_collapsed = false;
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
                            if st.confirm.is_some() {
                                let _ = st.events.send(SurfaceEvent::ConfirmDeny);
                            } else if matches!(
                                st.state,
                                SurfaceState::Planning
                                    | SurfaceState::Acting
                                    | SurfaceState::WaitingForUser
                                    | SurfaceState::Paused
                                    | SurfaceState::WaitingConfirmation
                            ) {
                                let _ = st.events.send(SurfaceEvent::Stop);
                            } else {
                                st.reply_text = None;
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
                                st.history.reset_cursor();
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        VK_DELETE => {
                            if st.caret < st.text.chars().count() {
                                let b0 = char_to_byte(&st.text, st.caret);
                                let b1 = char_to_byte(&st.text, st.caret + 1);
                                st.text.replace_range(b0..b1, "");
                                st.history.reset_cursor();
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
                        VK_UP => {
                            if let Some(prev) = st.history.step_up(&st.text) {
                                st.text = prev;
                                st.caret = st.text.chars().count();
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        VK_DOWN => {
                            if let Some(next) = st.history.step_down() {
                                st.text = next;
                                st.caret = st.text.chars().count();
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        b if ctrl && b == b'V' as u16 => {
                            if let Some(paste) = read_clipboard_text(hwnd) {
                                let bi = char_to_byte(&st.text, st.caret);
                                st.text.insert_str(bi, &paste);
                                st.caret += paste.chars().count();
                                st.history.reset_cursor();
                                st.caret_visible = true;
                                st.render_and_present();
                            }
                        }
                        b if ctrl && b == b'A' as u16 => {
                            // Selection range is not yet supported in the layered Pill input.
                            // Never wipe the user's typed text on Ctrl+A.
                            st.caret = st.text.chars().count();
                            st.caret_visible = true;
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
                        st.history.reset_cursor();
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
                    } else if wp == TIMER_ORB_ANIM && st.form == SurfaceForm::Orb && !st.dragging {
                        st.render_and_present();
                    } else if wp == TIMER_WAVE {
                        st.tick_wave();
                    }
                });
                0
            }
            WM_DESTROY => {
                unsafe {
                    KillTimer(hwnd, TIMER_CARET);
                    KillTimer(hwnd, TIMER_ANIM);
                    KillTimer(hwnd, TIMER_ORB_ANIM);
                    KillTimer(hwnd, TIMER_WAVE);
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
                    [
                        b'A' as u16,
                        b'r' as u16,
                        b'i' as u16,
                        b'e' as u16,
                        b's' as u16,
                        0,
                    ]
                    .as_ptr(),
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
                    mic_state: MicState::Off,
                    audio_meter: None,
                    wave_bars: [0.0; WAVE_BARS],
                    wave_epoch: Instant::now(),
                    wave_timer_on: false,
                    live_caption: LiveCaption::new(),
                    caption_sure: String::new(),
                    caption_unsure: String::new(),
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
                    session_label: init.session_label,
                    confirm: None,
                    reply_text: None,
                    user_collapsed: false,
                    morph: 0.0,
                    morph_from: 0.0,
                    morph_to: 0.0,
                    morph_start: None,
                    animating: false,
                    orb_epoch: Instant::now(),
                    orb_pos,
                    rendered_expand: {
                        let wa = work_area();
                        let s = scale_for(hwnd);
                        let orb_px = ORB_SIZE * s;
                        let cx = orb_pos.0 as f32 + orb_px * 0.5;
                        let cy = orb_pos.1 as f32 + orb_px * 0.5;
                        (
                            cx > (wa.left + wa.right) as f32 * 0.5,
                            cy + PANEL_H * s + 64.0 * s > wa.bottom as f32,
                        )
                    },
                    dragging: false,
                    drag_moved: false,
                    drag_start_cursor: (0, 0),
                    drag_start_orb: orb_pos,
                    tracking_leave: false,
                    high_surrogate: None,
                    history: crate::ui::status_bar::CommandHistory::new(),
                    hit_orb: None,
                    hit_orb_mic: None,
                    hit_shell: None,
                    hit_collapse: None,
                    hit_pill_mic: None,
                    hit_stop: None,
                    hit_resume: None,
                    hit_theme: None,
                    hit_ask: None,
                    hit_input: None,
                    hit_recents: Vec::new(),
                    hit_confirm_allow: None,
                    hit_confirm_deny: None,
                    hit_new_session: None,
                    hit_reply: None,
                };
                inner.render_and_present();
                // Own-HUD show only: `hwnd` is Aries's own newly created surface window.
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                if animations_enabled() {
                    SetTimer(hwnd, TIMER_ORB_ANIM, ORB_ANIM_MS, None);
                }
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

    #[cfg(test)]
    mod tests {
        use super::*;

        fn save_preview(pix: &Pixmap, name: &str, dark_bg: bool) {
            let dir = std::path::PathBuf::from("target/surface_previews");
            let _ = std::fs::create_dir_all(&dir);
            // Composite onto a realistic desktop-like backdrop so glass/alpha reads clearly.
            let mut raw = Vec::with_capacity(pix.data().len());
            let (br, bg, bb) = if dark_bg {
                (18.0f32, 24.0f32, 38.0f32)
            } else {
                (226.0f32, 232.0f32, 240.0f32)
            };
            for px in pix.data().as_chunks::<4>().0 {
                let a = px[3] as f32 / 255.0;
                let inv = 1.0 - a;
                raw.push((px[0] as f32 + br * inv).round().clamp(0.0, 255.0) as u8);
                raw.push((px[1] as f32 + bg * inv).round().clamp(0.0, 255.0) as u8);
                raw.push((px[2] as f32 + bb * inv).round().clamp(0.0, 255.0) as u8);
                raw.push(255);
            }
            let img = image::RgbaImage::from_raw(pix.width(), pix.height(), raw).unwrap();
            img.save(dir.join(format!("{name}.png"))).unwrap();
        }

        #[test]
        fn render_surface_previews() {
            let mut fonts = crate::overlay::render::font_system();
            let mut swash = SwashCache::new();
            let s = 2.0f32;
            let w = (CANVAS_W * s).round() as u32;
            let h = (CANVAS_H * s).round() as u32;
            let mut pix = Pixmap::new(w, h).unwrap();

            let recents = vec![
                SurfaceRecent {
                    title: "Open Calculator and compute 42 × 18".into(),
                    meta: "2s ago · Done".into(),
                    zero_calls: false,
                },
                SurfaceRecent {
                    title: "Mute system volume".into(),
                    meta: "1m ago · Local action".into(),
                    zero_calls: true,
                },
                SurfaceRecent {
                    title: "Focus Chrome and open Settings".into(),
                    meta: "5m ago · Done".into(),
                    zero_calls: false,
                },
            ];

            let cases = [
                (
                    "orb_idle_dark",
                    SurfaceForm::Orb,
                    0.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Ready",
                    "",
                    MicState::Off,
                    0.4_f32,
                ),
                (
                    "orb_listening_dark",
                    SurfaceForm::Orb,
                    0.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Listening",
                    "",
                    MicState::Listening,
                    1.15_f32,
                ),
                (
                    "orb_thinking_dark",
                    SurfaceForm::Orb,
                    0.0,
                    SurfaceState::Planning,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Planning",
                    "",
                    MicState::Thinking,
                    2.3_f32,
                ),
                (
                    "orb_hover_acting",
                    SurfaceForm::Orb,
                    0.0,
                    SurfaceState::Acting,
                    true,
                    false,
                    true,
                    false,
                    "",
                    "Acting",
                    "",
                    MicState::Off,
                    3.1_f32,
                ),
                (
                    "pill_resting_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Ready",
                    "",
                    MicState::Off,
                    0.0,
                ),
                (
                    "pill_listening_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Listening",
                    "",
                    MicState::Listening,
                    0.0,
                ),
                (
                    "pill_transcribing_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Transcribing",
                    "",
                    MicState::Transcribing,
                    0.0,
                ),
                (
                    "pill_thinking_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Thinking",
                    "",
                    MicState::Thinking,
                    0.0,
                ),
                (
                    "pill_speaking_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Speaking",
                    "",
                    MicState::Speaking,
                    0.0,
                ),
                (
                    "pill_error_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Failed,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "",
                    "",
                    MicState::Error,
                    0.0,
                ),
                (
                    "pill_idle_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    true,
                    "",
                    "Ready",
                    "",
                    MicState::Off,
                    0.0,
                ),
                (
                    "pill_idle_light",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::Idle,
                    false,
                    false,
                    false,
                    true,
                    "Summarize this window",
                    "Ready",
                    "",
                    MicState::Off,
                    0.0,
                ),
                (
                    "pill_confirm_dark",
                    SurfaceForm::Pill,
                    1.0,
                    SurfaceState::WaitingConfirmation,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Ask First",
                    "Click “Delete draft” in Outlook?",
                    MicState::Off,
                    0.0,
                ),
                (
                    "panel_dark",
                    SurfaceForm::Panel,
                    2.0,
                    SurfaceState::Idle,
                    true,
                    false,
                    false,
                    false,
                    "",
                    "Ready",
                    "",
                    MicState::Off,
                    0.0,
                ),
                (
                    "panel_light",
                    SurfaceForm::Panel,
                    2.0,
                    SurfaceState::Idle,
                    false,
                    false,
                    false,
                    false,
                    "",
                    "Ready",
                    "",
                    MicState::Off,
                    0.0,
                ),
                (
                    "panel_full_dark",
                    SurfaceForm::Panel,
                    2.0,
                    SurfaceState::Paused,
                    true,
                    true,
                    false,
                    false,
                    "",
                    "Paused",
                    "Waiting for you to resume",
                    MicState::Off,
                    0.0,
                ),
            ];

            let mut demo_wave = [0.0f32; WAVE_BARS];
            let demo_snap = AudioMeterSnapshot {
                active: true,
                seq: 10,
                last_update_ms: 1000,
                rms: 0.72,
                peak_rms: 0.85,
                bands: [
                    0.95, 0.88, 0.82, 0.76, 0.70, 0.64, 0.58, 0.52, 0.46, 0.40, 0.36, 0.32, 0.28,
                    0.24, 0.20, 0.16,
                ],
            };
            compute_wave_targets(
                MicState::Listening,
                Some(demo_snap),
                1020,
                0.5,
                true,
                &mut demo_wave,
            );
            let zero_wave = [0.0f32; WAVE_BARS];

            for (
                name,
                form,
                morph,
                state,
                dark,
                full_mode,
                hovered,
                focused,
                text,
                st_title,
                st_detail,
                mic_state,
                orb_time,
            ) in cases
            {
                let wave_ref = if mic_state.is_wave_active() {
                    &demo_wave
                } else {
                    &zero_wave
                };
                let inp = RenderInput {
                    s,
                    orb_lx: PAD * s,
                    orb_ly: PAD * s,
                    expand_left: false,
                    expand_up: false,
                    morph,
                    form,
                    state,
                    dark,
                    full_mode,
                    mic_state,
                    wave_bars: wave_ref,
                    caption_sure: "",
                    caption_unsure: "",
                    hovered,
                    focused,
                    caret_visible: focused,
                    caret: text.chars().count(),
                    text,
                    model_label: "gemini-2.5",
                    model_is_local: false,
                    status_title: st_title,
                    status_detail: st_detail,
                    recents: &recents,
                    session_label: "Session 1",
                    confirm: None,
                    reply_text: None,
                    orb_time,
                };
                let hits = render_surface_frame(&mut pix, &mut fonts, &mut swash, &inp);
                match form {
                    SurfaceForm::Orb => {
                        assert!(hits.hit_orb.is_some());
                        assert!(hits.hit_orb_mic.is_some());
                    }
                    SurfaceForm::Pill if name == "pill_resting_dark" => {
                        assert!(hits.hit_pill_mic.is_some());
                        assert!(hits.hit_input.is_some());
                    }
                    SurfaceForm::Pill
                        if matches!(
                            name,
                            "pill_listening_dark"
                                | "pill_transcribing_dark"
                                | "pill_thinking_dark"
                                | "pill_speaking_dark"
                        ) =>
                    {
                        assert!(hits.hit_pill_mic.is_some());
                        assert!(hits.hit_stop.is_some());
                    }
                    SurfaceForm::Pill if name == "pill_error_dark" => {
                        assert!(hits.hit_collapse.is_some());
                        assert!(hits.hit_stop.is_some());
                    }
                    SurfaceForm::Pill => {
                        assert!(hits.hit_collapse.is_some());
                        assert!(hits.hit_pill_mic.is_some());
                        assert!(hits.hit_input.is_some());
                    }
                    SurfaceForm::Panel => {
                        assert!(hits.hit_theme.is_some());
                        assert_eq!(hits.hit_ask.is_some(), full_mode);
                        assert!(!hits.hit_recents.is_empty());
                    }
                }
                save_preview(&pix, name, dark);
            }

            // Preview 1: frameless confirmation card beneath Orb (matching Screenshot 2)
            let sample_confirm = SurfaceConfirm {
                title: "Press Ctrl+W?".into(),
                reason: "This closes the active tab or window.".into(),
                password_refused: false,
                remaining_seconds: 28,
            };
            let conf_inp = RenderInput {
                s,
                orb_lx: (CANVAS_W - ORB_SIZE) * 0.5 * s,
                orb_ly: PAD * s,
                expand_left: false,
                expand_up: false,
                morph: 0.0,
                form: SurfaceForm::Orb,
                state: SurfaceState::WaitingConfirmation,
                dark: true,
                full_mode: false,
                mic_state: MicState::Asking,
                wave_bars: &zero_wave,
                caption_sure: "",
                caption_unsure: "",
                hovered: false,
                focused: false,
                caret_visible: false,
                caret: 0,
                text: "",
                model_label: "gemini-live-1",
                model_is_local: false,
                status_title: "Ask",
                status_detail: "",
                recents: &recents,
                session_label: "Session 1",
                confirm: Some(&sample_confirm),
                reply_text: None,
                orb_time: 0.4,
            };
            let chits = render_surface_frame(&mut pix, &mut fonts, &mut swash, &conf_inp);
            assert!(chits.hit_confirm_allow.is_some());
            assert!(chits.hit_confirm_deny.is_some());
            save_preview(&pix, "orb_confirm_dark", true);

            // Preview 2: reply bubble beneath Pill when voice reply is off (matching Screenshot 3)
            let reply_inp = RenderInput {
                s,
                orb_lx: PAD * s,
                orb_ly: PAD * s,
                expand_left: false,
                expand_up: false,
                morph: 1.0,
                form: SurfaceForm::Pill,
                state: SurfaceState::Idle,
                dark: true,
                full_mode: false,
                mic_state: MicState::Off,
                wave_bars: &zero_wave,
                caption_sure: "",
                caption_unsure: "",
                hovered: false,
                focused: false,
                caret_visible: false,
                caret: 0,
                text: "",
                model_label: "gemini-live-1",
                model_is_local: false,
                status_title: "Ready",
                status_detail: "",
                recents: &recents,
                session_label: "Session 1",
                confirm: None,
                reply_text: Some("What should I call it, and what should it do?"),
                orb_time: 0.0,
            };
            let rhits = render_surface_frame(&mut pix, &mut fonts, &mut swash, &reply_inp);
            assert!(rhits.hit_reply.is_some());
            save_preview(&pix, "pill_reply_dark", true);
        }

        #[test]
        fn wave_targets_respect_symmetry_floor_staleness_and_collapse() {
            let mut out = [0.0f32; WAVE_BARS];
            let snap = AudioMeterSnapshot {
                active: true,
                seq: 5,
                last_update_ms: 1000,
                rms: 0.75,
                peak_rms: 0.9,
                bands: [0.9; METER_BANDS],
            };

            // Live listening produces symmetrical center-highest envelope
            compute_wave_targets(MicState::Listening, Some(snap), 1050, 1.0, true, &mut out);
            assert!(out[WAVE_BARS / 2] > out[0] * 3.0);
            assert!((out[0] - out[WAVE_BARS - 1]).abs() < 0.08);
            assert!(out[WAVE_BARS / 2] > 0.6);

            // Stale meter (>250 ms) drops to gentle breathing floor ONLY while Listening
            let mut stale = [0.0f32; WAVE_BARS];
            compute_wave_targets(
                MicState::Listening,
                Some(snap),
                1500,
                1.0,
                false,
                &mut stale,
            );
            assert!(stale[WAVE_BARS / 2] > 0.05 && stale[WAVE_BARS / 2] < 0.25);

            // Non-wave states collapse cleanly to exact zero
            for state in [
                MicState::Off,
                MicState::Asking,
                MicState::Done,
                MicState::Error,
            ] {
                let mut zero = [0.8f32; WAVE_BARS];
                compute_wave_targets(state, Some(snap), 1050, 1.0, true, &mut zero);
                assert!(
                    zero.iter().all(|&v| v == 0.0),
                    "{state:?} must collapse waveform"
                );
            }

            // Smoothing moves toward target without overshooting or allocating
            let mut bars = [0.0f32; WAVE_BARS];
            smooth_wave_bars(&mut bars, &out);
            assert!(bars[WAVE_BARS / 2] > 0.0 && bars[WAVE_BARS / 2] < out[WAVE_BARS / 2]);
        }

        #[test]
        fn pill_waveform_draws_cool_blue_bars_inside_matte_dark_pill() {
            let mut fonts = crate::overlay::render::font_system();
            let mut swash = SwashCache::new();
            let s = 2.0f32;
            let mut pix =
                Pixmap::new((CANVAS_W * s).round() as u32, (CANVAS_H * s).round() as u32).unwrap();
            let mut bars = [0.0f32; WAVE_BARS];
            let snap = AudioMeterSnapshot {
                active: true,
                seq: 1,
                last_update_ms: 500,
                rms: 0.85,
                peak_rms: 0.9,
                bands: [0.95; METER_BANDS],
            };
            compute_wave_targets(MicState::Listening, Some(snap), 510, 0.2, false, &mut bars);

            let inp = RenderInput {
                s,
                orb_lx: PAD * s,
                orb_ly: PAD * s,
                expand_left: false,
                expand_up: false,
                morph: 1.0,
                form: SurfaceForm::Pill,
                state: SurfaceState::Idle,
                dark: true,
                full_mode: false,
                mic_state: MicState::Listening,
                wave_bars: &bars,
                caption_sure: "",
                caption_unsure: "",
                hovered: false,
                focused: false,
                caret_visible: false,
                caret: 0,
                text: "",
                model_label: "ollama · qwen",
                model_is_local: true,
                status_title: "Listening",
                status_detail: "",
                recents: &[],
                session_label: "Session 1",
                confirm: None,
                reply_text: None,
                orb_time: 0.0,
            };
            let _ = render_surface_frame(&mut pix, &mut fonts, &mut swash, &inp);

            // Sample center region where waveform sits: expect cool electric-blue/cyan pixels (B > R)
            let cx = ((PAD + PILL_W * 0.5 + 8.0) * s) as i32;
            let cy = ((PAD + PILL_H * 0.5) * s) as i32;
            let w = pix.width() as i32;
            let data = pix.data();
            let mut blue_cyan_hits = 0usize;
            for py in (cy - 16)..=(cy + 16) {
                for px in (cx - 40)..=(cx + 40) {
                    let i = ((py * w + px) * 4) as usize;
                    let (r, g, b, a) = (data[i], data[i + 1], data[i + 2], data[i + 3]);
                    if a > 120 && b > 140 && b > r.saturating_add(40) && g > 80 {
                        blue_cyan_hits += 1;
                    }
                }
            }
            assert!(
                blue_cyan_hits > 80,
                "expected electric-blue/cyan waveform bars in matte pill center, got {blue_cyan_hits} px"
            );
        }
    }
}

#[cfg(windows)]
pub use win32_impl::{
    SurfaceConfirm, SurfaceEvent, SurfaceHandle, SurfaceInit, SurfaceRecent, spawn_surface,
};
