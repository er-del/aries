//! Phase 3 Task 3.4 coordinate-chain, staleness, fresh-frame-after-physical-input,
//! and post-click verification regression suite.
//!
//! Uses `FakeDesktop` and pure fixtures only — zero real desktop input, zero
//! network calls. Every refusal path asserts zero input recorded on `FakeDesktop`.

#[allow(dead_code)]
#[path = "control_support.rs"]
mod support;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use aries::{
    control::{
        Action, ControlConfig, ControlHandle, ControlRuntime, Envelope, ExecutionMode,
        PermissionMode, RefusalCode, ResultMsg, SessionState, Update,
    },
    desktop::{
        CaptureRequest, CheckResult, CoordinateMapper, CoordinateSpace, DesktopBackend,
        DesktopError, FakeDesktop, FocusCandidate, InputEvent, InputKind, LogicalPoint,
        MonitorInfo, MouseButton, NormPoint, Observation, ObservationIndex, ObservationRef,
        ObservationStamp, ObservationViewport, Primitive, Rect, SurfaceEvidence, TargetBinding,
        TextEntryEvidence, ViewId, ViewRegion, WindowGeometry, WindowIdentity, WindowInfo,
        index::{Freshness, ObservationScope, ProposalEvidence, Publication},
        viewport::ViewContext,
        win32_plan,
    },
    host::{ClientId, Host, LocalHost, SubmissionOutcome},
    models::{
        FrameDelivery, FrameRecipient, FrameView, Motor, MotorEvent, MotorGoal, RoutingConfig,
        Target, routing::build_models,
    },
    overlay::FakeOverlay,
    surface::{SurfaceBindingRef, SurfaceKind, frame::FrameSequence},
};
use futures::{StreamExt, future::BoxFuture, stream::BoxStream};
use tokio::time::{Instant, timeout};
use tokio_util::sync::CancellationToken;

use support::envelope;

// ---------------------------------------------------------------------------
// Local helpers
// ---------------------------------------------------------------------------

struct StubMotor;

impl Motor for StubMotor {
    fn run(
        &self,
        _ctx: aries::models::Ctx,
        _goal: MotorGoal,
        mut observations: aries::models::Input<Observation>,
    ) -> aries::models::Output<MotorEvent> {
        Box::pin(futures::stream::once(Box::pin(async move {
            let obs_id = observations
                .next()
                .await
                .map(|o| o.observation_id)
                .unwrap_or(1);
            Ok(MotorEvent::Target {
                observation_id: obs_id,
                point: NormPoint { x: 0.5, y: 0.5 },
                bounds: None,
            })
        })))
    }
}

/// Wraps `FakeDesktop` so a single test can deterministically fail capture
/// after an input has already been dispatched, without touching any real desktop.
#[derive(Clone)]
struct FailCaptureAfterApply {
    inner: FakeDesktop,
    fail_observe: Arc<AtomicBool>,
    fail_on_next_observe: Arc<AtomicBool>,
}

impl FailCaptureAfterApply {
    fn new(inner: FakeDesktop) -> Self {
        Self {
            inner,
            fail_observe: Arc::new(AtomicBool::new(false)),
            fail_on_next_observe: Arc::new(AtomicBool::new(false)),
        }
    }

    fn arm_fail_after_apply(&self) {
        self.fail_on_next_observe.store(true, Ordering::SeqCst);
    }
}

impl DesktopBackend for FailCaptureAfterApply {
    fn binding(&self) -> aries::surface::SurfaceBinding {
        self.inner.binding()
    }

    fn window_identity(&self, frame: &Observation) -> Option<WindowIdentity> {
        self.inner.window_identity(frame)
    }

    fn hit_window(
        &self,
        anchor: (i32, i32),
        foreground: &WindowIdentity,
    ) -> Option<WindowIdentity> {
        self.inner.hit_window(anchor, foreground)
    }

    fn window_geometry(&self, observation_id: u64) -> Option<WindowGeometry> {
        self.inner.window_geometry(observation_id)
    }

    fn preflight<'a>(&'a self, target: &'a TargetBinding) -> BoxFuture<'a, CheckResult> {
        self.inner.preflight(target)
    }

    fn paste_chord(&self) -> Vec<String> {
        self.inner.paste_chord()
    }

    fn observe(&self, request: CaptureRequest) -> BoxFuture<'_, Result<Observation, DesktopError>> {
        if self.fail_observe.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(DesktopError::Unavailable(
                    "simulated post-action capture failure".into(),
                ))
            });
        }
        self.inner.observe(request)
    }

    fn observe_passive(
        &self,
        request: CaptureRequest,
    ) -> BoxFuture<'_, Result<Observation, DesktopError>> {
        self.inner.observe_passive(request)
    }

    fn text_entry_evidence(&self) -> BoxFuture<'_, Result<TextEntryEvidence, DesktopError>> {
        self.inner.text_entry_evidence()
    }

    fn apply(
        &self,
        observation_id: u64,
        primitive: Primitive,
        token: CancellationToken,
    ) -> BoxFuture<'_, Result<aries::desktop::Receipt, DesktopError>> {
        let inner = self.inner.clone();
        let arm = self.fail_on_next_observe.clone();
        let fail = self.fail_observe.clone();
        Box::pin(async move {
            let res = inner.apply(observation_id, primitive, token).await;
            if res.is_ok() && arm.load(Ordering::SeqCst) {
                fail.store(true, Ordering::SeqCst);
            }
            res
        })
    }

    fn apply_paced(
        &self,
        observation_id: u64,
        primitive: Primitive,
        pacing: aries::control::ActionPacing,
        token: CancellationToken,
    ) -> BoxFuture<'_, Result<aries::desktop::Receipt, DesktopError>> {
        let inner = self.inner.clone();
        let arm = self.fail_on_next_observe.clone();
        let fail = self.fail_observe.clone();
        Box::pin(async move {
            let res = inner
                .apply_paced(observation_id, primitive, pacing, token)
                .await;
            if res.is_ok() && arm.load(Ordering::SeqCst) {
                fail.store(true, Ordering::SeqCst);
            }
            res
        })
    }

    fn events(&self) -> BoxStream<'static, Result<InputEvent, DesktopError>> {
        self.inner.events()
    }

    fn release_all_inputs(&self) -> BoxFuture<'_, Result<(), DesktopError>> {
        self.inner.release_all_inputs()
    }

    fn capabilities(&self) -> aries::desktop::Capabilities {
        self.inner.capabilities()
    }

    fn list_windows(&self) -> BoxFuture<'_, Result<Option<Vec<FocusCandidate>>, DesktopError>> {
        self.inner.list_windows()
    }

    fn focus_window_by_id(&self, id: &str) -> BoxFuture<'_, Result<bool, DesktopError>> {
        self.inner.focus_window_by_id(id)
    }

    fn is_own_window_id(&self, id: &str) -> bool {
        self.inner.is_own_window_id(id)
    }

    fn is_own_point(&self, x: i32, y: i32) -> bool {
        self.inner.is_own_point(x, y)
    }
}

fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn monitor(id: &str, bounds: Rect, scale_factor: f64, primary: bool) -> MonitorInfo {
    MonitorInfo {
        id: id.into(),
        bounds,
        scale_factor,
        primary,
        work_area: None,
    }
}

fn window(id: &str, title: &str, app: &str, bounds: Rect) -> WindowInfo {
    WindowInfo {
        id: id.into(),
        title: title.into(),
        app: Some(app.into()),
        editable: Some(true),
        bounds: Some(bounds),
    }
}

fn make_stamp(id: u64, bounds: Rect, raster: (u32, u32), acquired_at: Instant) -> ObservationStamp {
    ObservationStamp {
        observation: ObservationRef {
            surface_id: 7,
            observation_id: id.try_into().unwrap(),
        },
        acquired_at,
        bounds,
        raster,
        topology_revision: 2,
        layout_revision: 4,
        source_revision: 6,
        scene_revision: 8,
    }
}

fn make_delivery(
    source: ObservationRef,
    recipient: FrameRecipient,
    stream_generation: u64,
) -> FrameDelivery {
    FrameDelivery {
        recipient,
        frame: FrameSequence {
            stream_generation,
            sequence: 1,
        },
        source,
        view: FrameView::Clean,
        acknowledged_baseline: None,
    }
}

fn make_scope() -> ObservationScope<'static> {
    ObservationScope {
        instance_id: uuid::Uuid::from_u128(0xAA01),
        session_id: "coord-chain-session",
        binding: SurfaceBindingRef {
            surface_id: 7,
            binding_generation: 3,
        },
    }
}

fn make_target_binding() -> TargetBinding {
    let win = WindowIdentity {
        id: "0x100".into(),
        app: Some("editor.exe".into()),
        process_id: Some(4242),
        lifetime: Some("gen-1".into()),
    };
    TargetBinding {
        observation: ObservationRef {
            surface_id: 7,
            observation_id: 5.try_into().unwrap(),
        },
        anchor: Some((-400, 120)),
        evidence: SurfaceEvidence {
            binding: SurfaceBindingRef {
                surface_id: 7,
                binding_generation: 3,
            },
            topology_revision: 2,
            layout_revision: 4,
            source_revision: 6,
            foreground: Some(win.clone()),
            geometry: Some(WindowGeometry {
                outer_bounds: rect(-808, -8, 1016, 616),
                visible_frame_bounds: Some(rect(-800, 0, 1000, 600)),
            }),
            hit: Some(win),
        },
    }
}

async fn start_control_with_fake(
    desktop: FakeDesktop,
) -> (ControlHandle, LocalHost, FailCaptureAfterApply) {
    let wrapper = FailCaptureAfterApply::new(desktop);
    let cfg = ControlConfig {
        execution_mode: ExecutionMode::Standard,
        permission_mode: PermissionMode::Ask,
        pause_on_user_input: true,
        mouse_pauses: true,
        keyboard_pauses: true,
        ..Default::default()
    };
    let mut models = build_models(&RoutingConfig::default()).unwrap();
    models.motor = Arc::new(StubMotor);
    let control = ControlHandle::start_with_runtime(
        cfg,
        Arc::new(wrapper.clone()),
        Arc::new(FakeOverlay::new()),
        None,
        models,
        ControlRuntime::default(),
    )
    .await
    .unwrap();
    let host = LocalHost::new(control.clone());
    (control, host, wrapper)
}

async fn env_for(control: &ControlHandle) -> Envelope {
    envelope(&control.status().await.unwrap())
}

// ---------------------------------------------------------------------------
// 1. Nested crops: ObservationViewport::to_source_pixel -> NormPoint -> px
// ---------------------------------------------------------------------------

#[test]
fn nested_crops_map_delivered_pixel_to_norm_point_to_physical_pixel() {
    let desktop_bounds = rect(-1920, -240, 3840, 1320);
    let source = make_stamp(1, desktop_bounds, (1920, 660), Instant::now());

    // First crop covers a region spanning negative coordinates onto primary monitor.
    let outer = ObservationViewport::new(
        ViewId(10),
        &source,
        rect(-1200, -100, 1600, 900),
        (400, 225),
        vec![],
    )
    .unwrap();
    // Second crop zooms inside the delivered raster of the outer crop.
    let inner = outer
        .nested_crop(ViewId(11), rect(50, 25, 200, 120), (100, 60))
        .unwrap();

    assert_eq!(inner.source, source.observation);
    assert_eq!(inner.source_bounds, desktop_bounds);
    assert_eq!(inner.topology_revision, source.topology_revision);
    assert_eq!(inner.layout_revision, source.layout_revision);

    // Map delivered corners and center through to_source_pixel -> NormPoint -> physical pixel.
    for delivered in [(0, 0), (50, 30), (99, 59)] {
        let physical = inner.to_source_pixel(delivered).unwrap();
        assert!(desktop_bounds.contains(physical.0, physical.1));

        let norm = NormPoint::from_pixel(desktop_bounds, physical.0, physical.1).unwrap();
        assert!((0.0..=1.0).contains(&norm.x) && (0.0..=1.0).contains(&norm.y));

        let back = norm.to_pixel(desktop_bounds).unwrap();
        assert_eq!(
            back, physical,
            "NormPoint round-trip drifted for {delivered:?}"
        );

        let round_trip_view = inner.to_view_pixel(physical).unwrap();
        assert!(
            round_trip_view.0.abs_diff(delivered.0) <= 1
                && round_trip_view.1.abs_diff(delivered.1) <= 1,
            "view round-trip drifted: delivered={delivered:?} back={round_trip_view:?}"
        );
    }

    // Out-of-bounds delivered coordinates and nested crop regions are rejected.
    assert!(inner.to_source_pixel((-1, 0)).is_err());
    assert!(inner.to_source_pixel((100, 0)).is_err());
    assert!(inner.to_source_pixel((0, 60)).is_err());
    assert!(
        outer
            .nested_crop(ViewId(12), rect(350, 0, 100, 50), (50, 25))
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// 2. Downscaled delivered raster (max_size) coordinate mapping
// ---------------------------------------------------------------------------

#[tokio::test]
async fn downscaled_delivered_raster_max_size_round_trips_to_physical_pixel() {
    let bounds = rect(0, 0, 1920, 1080);
    let desktop = FakeDesktop::with_monitors(vec![monitor("main", bounds, 1.0, true)]).unwrap();
    let obs = desktop
        .observe(CaptureRequest {
            monitor_id: Some("main".into()),
            max_size: Some((640, 360)),
        })
        .await
        .unwrap();

    assert_eq!(obs.bounds, bounds);
    assert_eq!(obs.frame.dimensions(), (640, 360));

    let stamp = make_stamp(
        obs.observation_id,
        obs.bounds,
        obs.frame.dimensions(),
        obs.captured_at,
    );
    let viewport = ObservationViewport::new(
        ViewId(1),
        &stamp,
        obs.bounds,
        obs.frame.dimensions(),
        vec![],
    )
    .unwrap();

    // Target a pixel in the downscaled 640x360 raster and map back to 1920x1080 physical pixels.
    let delivered = (320, 180);
    let expected_px = viewport.to_source_pixel(delivered).unwrap();
    assert!((expected_px.0 - 960).abs() <= 2, "got {expected_px:?}");
    assert!((expected_px.1 - 540).abs() <= 2, "got {expected_px:?}");

    let norm = NormPoint::from_pixel(obs.bounds, expected_px.0, expected_px.1).unwrap();
    assert_eq!(norm.to_pixel(obs.bounds).unwrap(), expected_px);

    // Apply Move on FakeDesktop and confirm the pointer landed on the exact physical pixel.
    desktop
        .apply(
            obs.observation_id,
            Primitive::Move { point: norm },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let after = desktop.observe(CaptureRequest::default()).await.unwrap();
    let landed = after.pointer.unwrap().point.to_pixel(bounds).unwrap();
    assert_eq!(landed, expected_px);

    // Zero max_size is rejected before any capture/input.
    assert!(
        desktop
            .observe(CaptureRequest {
                monitor_id: Some("main".into()),
                max_size: Some((0, 360)),
            })
            .await
            .is_err()
    );
    assert!(desktop.recorded().len() == 1);
}

// ---------------------------------------------------------------------------
// 3. UIA element bounds -> center -> normalize into same observation -> pixel
// ---------------------------------------------------------------------------

#[tokio::test]
async fn uia_element_bounds_center_normalizes_and_maps_to_physical_pixel() {
    // Include a negative-origin virtual desktop so signed math is exercised end-to-end.
    let desktop_bounds = rect(-1920, -240, 3840, 1440);
    let desktop = FakeDesktop::with_monitors(vec![
        monitor("left", rect(-1920, -240, 1920, 1080), 1.5, false),
        monitor("right", rect(0, 0, 1920, 1200), 1.0, true),
    ])
    .unwrap();
    let obs = desktop.observe(CaptureRequest::default()).await.unwrap();
    assert_eq!(obs.bounds, desktop_bounds);

    // Match the exact center normalization formula used by motor::center.
    let uia_center_norm = |el: Rect, screen: Rect| -> NormPoint {
        let axis = |origin: i32, len: u32, start: i32, size: u32| {
            let offset = i64::from(origin) - i64::from(start);
            assert!(len > 0 && offset >= 0 && offset + i64::from(len) <= i64::from(size));
            (offset as f64 + f64::from(len - 1) / 2.0) / f64::from((size - 1).max(1))
        };
        NormPoint {
            x: axis(el.x, el.width, screen.x, screen.width),
            y: axis(el.y, el.height, screen.y, screen.height),
        }
    };

    for el in [
        // Button on the negative-origin left monitor (odd & even extents).
        rect(-1500, -100, 121, 41),
        rect(-900, 200, 100, 40),
        // Button on the primary right monitor.
        rect(400, 300, 180, 50),
    ] {
        let norm = uia_center_norm(el, obs.bounds);
        let px = norm.to_pixel(obs.bounds).unwrap();
        let exact_cx = el.x + (el.width - 1) as i32 / 2;
        let exact_cy = el.y + (el.height - 1) as i32 / 2;
        assert!(
            px.0.abs_diff(exact_cx) <= 1 && px.1.abs_diff(exact_cy) <= 1,
            "element {el:?} center ({exact_cx}, {exact_cy}) mapped to {px:?}"
        );
        assert!(el.contains(px.0, px.1));

        desktop
            .apply(
                obs.observation_id,
                Primitive::Move { point: norm },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let after = desktop.observe(CaptureRequest::default()).await.unwrap();
        assert_eq!(
            after.pointer.unwrap().point.to_pixel(obs.bounds).unwrap(),
            px
        );
    }
}

// ---------------------------------------------------------------------------
// 4. Negative-origin virtual desktop coordinates (signed values preserved)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn negative_origin_virtual_desktop_preserves_signed_coordinates() {
    let left = monitor("left", rect(-2560, -320, 2560, 1440), 1.0, false);
    let main = monitor("main", rect(0, 0, 1920, 1080), 1.0, true);
    let mapper = CoordinateMapper::new(vec![left.clone(), main.clone()]).unwrap();
    let vbounds = mapper.bounds(None).unwrap();
    assert_eq!(vbounds, rect(-2560, -320, 4480, 1440));

    let desktop = FakeDesktop::with_monitors(vec![left, main]).unwrap();
    let obs = desktop.observe(CaptureRequest::default()).await.unwrap();
    assert_eq!(obs.bounds, vbounds);

    for signed_px in [(-2560, -320), (-1280, -1), (-1, 500), (0, 0), (1919, 1079)] {
        let norm = NormPoint::from_pixel(vbounds, signed_px.0, signed_px.1).unwrap();
        assert_eq!(norm.to_pixel(vbounds).unwrap(), signed_px);

        let abs_x = win32_plan::absolute(signed_px.0, vbounds.x, vbounds.width).unwrap();
        let abs_y = win32_plan::absolute(signed_px.1, vbounds.y, vbounds.height).unwrap();
        assert!((0..=65535).contains(&abs_x));
        assert!((0..=65535).contains(&abs_y));
        assert_eq!(
            vbounds.x + ((abs_x as u32 * vbounds.width) >> 16) as i32,
            signed_px.0
        );
        assert_eq!(
            vbounds.y + ((abs_y as u32 * vbounds.height) >> 16) as i32,
            signed_px.1
        );

        desktop
            .apply(
                obs.observation_id,
                Primitive::Move { point: norm },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let landed = desktop
            .observe(CaptureRequest::default())
            .await
            .unwrap()
            .pointer
            .unwrap()
            .point
            .to_pixel(vbounds)
            .unwrap();
        assert_eq!(landed, signed_px);
    }
}

// ---------------------------------------------------------------------------
// 5. Mixed-DPI monitors (100% / 150% / 200%, 0..65535 absolute mapping)
// ---------------------------------------------------------------------------

#[test]
fn mixed_dpi_three_monitors_map_logical_physical_and_absolute_16bit() {
    let m100 = monitor("dpi100", rect(-1920, 0, 1920, 1080), 1.0, false);
    let m150 = monitor("dpi150", rect(0, 0, 2880, 1620), 1.5, true);
    let m200 = monitor("dpi200", rect(2880, -300, 3840, 2160), 2.0, false);

    assert_eq!(m100.logical_bounds(), rect(0, 0, 1920, 1080));
    assert_eq!(m150.logical_bounds(), rect(0, 0, 1920, 1080));
    assert_eq!(m200.logical_bounds(), rect(0, 0, 1920, 1080));

    let mapper = CoordinateMapper::new(vec![m100, m150, m200]).unwrap();
    let vbounds = mapper.bounds(None).unwrap();
    assert_eq!(vbounds, rect(-1920, -300, 8640, 2160));

    for (id, logical_x, logical_y, expected_px) in [
        ("dpi100", 0.0, 0.0, (-1920, 0)),
        ("dpi100", 960.0, 540.0, (-960, 540)),
        ("dpi150", 100.0, 200.0, (150, 300)),
        ("dpi150", 1919.0, 1079.0, (2879, 1619)),
        ("dpi200", 0.0, 0.0, (2880, -300)),
        ("dpi200", 1000.0, 500.0, (4880, 700)),
    ] {
        let lp = LogicalPoint {
            monitor_id: id.into(),
            x: logical_x,
            y: logical_y,
        };
        let norm_virtual = mapper.from_logical(None, &lp).unwrap();
        let norm_local = mapper.from_logical(Some(id), &lp).unwrap();

        let px_v = mapper.to_physical(None, norm_virtual).unwrap();
        let px_l = mapper.to_physical(Some(id), norm_local).unwrap();
        assert_eq!(px_v, expected_px, "virtual mismatch for {id}");
        assert_eq!(px_l, expected_px, "local mismatch for {id}");

        let back_logical = mapper.to_logical(None, norm_virtual).unwrap();
        assert_eq!(back_logical.monitor_id, id);
        assert!((back_logical.x - logical_x).abs() <= 1.0);
        assert!((back_logical.y - logical_y).abs() <= 1.0);

        let abs_x = win32_plan::absolute(px_v.0, vbounds.x, vbounds.width).unwrap();
        let abs_y = win32_plan::absolute(px_v.1, vbounds.y, vbounds.height).unwrap();
        assert!((0..=65535).contains(&abs_x));
        assert!((0..=65535).contains(&abs_y));
        assert_eq!(
            vbounds.x + ((abs_x as u32 * vbounds.width) >> 16) as i32,
            px_v.0
        );
        assert_eq!(
            vbounds.y + ((abs_y as u32 * vbounds.height) >> 16) as i32,
            px_v.1
        );
    }

    // Coordinates outside the virtual desktop extent must fail cleanly.
    assert!(win32_plan::absolute(vbounds.x - 1, vbounds.x, vbounds.width).is_err());
    assert!(
        win32_plan::absolute(vbounds.x + vbounds.width as i32, vbounds.x, vbounds.width).is_err()
    );
    // Logical point out of monitor bounds or NaN must fail cleanly.
    assert!(
        mapper
            .from_logical(
                None,
                &LogicalPoint {
                    monitor_id: "dpi150".into(),
                    x: -1.0,
                    y: 0.0,
                }
            )
            .is_err()
    );
    assert!(
        mapper
            .from_logical(
                None,
                &LogicalPoint {
                    monitor_id: "dpi200".into(),
                    x: f64::NAN,
                    y: 0.0,
                }
            )
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// 6. Swapped mouse buttons handling
// ---------------------------------------------------------------------------

#[test]
fn swapped_mouse_buttons_flip_primary_and_secondary_only() {
    use win32_plan::physical_button;

    assert_eq!(physical_button(MouseButton::Left, false), MouseButton::Left);
    assert_eq!(
        physical_button(MouseButton::Right, false),
        MouseButton::Right
    );
    assert_eq!(
        physical_button(MouseButton::Middle, false),
        MouseButton::Middle
    );

    assert_eq!(physical_button(MouseButton::Left, true), MouseButton::Right);
    assert_eq!(physical_button(MouseButton::Right, true), MouseButton::Left);
    assert_eq!(
        physical_button(MouseButton::Middle, true),
        MouseButton::Middle
    );
}

// ---------------------------------------------------------------------------
// 7a. Evicted observation and topology change refuse with zero input
// ---------------------------------------------------------------------------

#[tokio::test]
async fn evicted_observation_and_topology_change_refuse_with_zero_input() {
    let desktop = FakeDesktop::new();
    let first = desktop.observe(CaptureRequest::default()).await.unwrap();
    // Fill past the 16-slot pool so `first` is evicted.
    for _ in 0..16 {
        desktop.observe(CaptureRequest::default()).await.unwrap();
    }
    let evicted = desktop
        .apply(
            first.observation_id,
            Primitive::Click {
                point: NormPoint { x: 0.5, y: 0.5 },
                button: MouseButton::Left,
                count: 1,
            },
            CancellationToken::new(),
        )
        .await;
    assert!(
        matches!(evicted, Err(DesktopError::StaleObservation(id)) if id == first.observation_id),
        "expected StaleObservation for evicted id, got {evicted:?}"
    );
    assert!(
        desktop.recorded().is_empty(),
        "zero input on evicted observation"
    );

    // Capture under original topology, then change monitor topology.
    let pre_topo = desktop.observe(CaptureRequest::default()).await.unwrap();
    desktop
        .set_monitors(vec![monitor("primary", rect(0, 0, 1920, 1080), 1.25, true)])
        .unwrap();
    let after_topo = desktop
        .apply(
            pre_topo.observation_id,
            Primitive::Click {
                point: NormPoint { x: 0.5, y: 0.5 },
                button: MouseButton::Left,
                count: 1,
            },
            CancellationToken::new(),
        )
        .await;
    assert!(
        matches!(
            after_topo,
            Err(DesktopError::StaleObservation(id)) if id == pre_topo.observation_id
        ),
        "expected StaleObservation after topology change, got {after_topo:?}"
    );
    assert!(
        desktop.recorded().is_empty(),
        "zero input after topology change"
    );
}

// ---------------------------------------------------------------------------
// 7b. ObservationIndex eviction and scope/revision mismatch refuse
// ---------------------------------------------------------------------------

#[test]
fn observation_index_eviction_and_scope_mismatch_refuse() {
    let scope = make_scope();
    let start = Instant::now();
    let mut index = ObservationIndex::new(scope);
    let bounds = rect(-1920, -240, 2880, 1600);
    for id in 1..=65 {
        index
            .publish(
                scope,
                Publication::Capture(make_stamp(id, bounds, (1440, 800), start)),
            )
            .unwrap();
    }
    let evicted = make_stamp(1, bounds, (1440, 800), start);
    assert_eq!(
        index.lookup(scope, evicted.observation),
        Err(RefusalCode::ObservationExpired)
    );

    let live = make_stamp(65, bounds, (1440, 800), start);
    let recipient = FrameRecipient::Client(ClientId(uuid::Uuid::from_u128(0xBB02)));
    let delivery = make_delivery(live.observation, recipient, 1);

    // Missing retained raster refuses with ObservationExpired.
    let no_raster = ProposalEvidence {
        observation: live.observation,
        retained: None,
        scene_revision: live.scene_revision,
        recipient,
        stream_generation: 1,
        delivery: Some(delivery),
        region: None,
        target_region: None,
    };
    assert_eq!(
        index.eligible(scope, &no_raster, Freshness::Desktop),
        Err(RefusalCode::ObservationExpired)
    );

    // Mismatched scene revision refuses with StaleContext.
    let stale_scene = ProposalEvidence {
        retained: Some(live.observation),
        scene_revision: live.scene_revision + 1,
        ..no_raster
    };
    assert_eq!(
        index.eligible(scope, &stale_scene, Freshness::Desktop),
        Err(RefusalCode::StaleContext)
    );

    // Foreign scope refuses with StaleContext.
    let foreign = ObservationScope {
        session_id: "other-session",
        ..scope
    };
    assert_eq!(
        index.lookup(foreign, live.observation),
        Err(RefusalCode::StaleContext)
    );
}

// ---------------------------------------------------------------------------
// 7c. ObservationViewport refuses wrong view, revision, recipient, missing delivery
// ---------------------------------------------------------------------------

#[test]
fn viewport_rejects_mismatched_view_revisions_recipient_and_missing_delivery() {
    let bounds = rect(-1280, 0, 2560, 720);
    let source = make_stamp(10, bounds, (1280, 360), Instant::now());
    let view = ObservationViewport::new(
        ViewId(42),
        &source,
        rect(-640, 0, 640, 360),
        (320, 180),
        vec![],
    )
    .unwrap();
    let recipient = FrameRecipient::Client(ClientId(uuid::Uuid::from_u128(0xCC03)));
    let receipt = make_delivery(source.observation, recipient, 1);
    let ctx = ViewContext {
        source: &source,
        regions: &view.regions,
        recipient,
        stream_generation: 1,
        delivered: Some((&view, receipt)),
    };
    let space = CoordinateSpace::ViewNormalized(view.view_id);
    let pt = NormPoint { x: 0.5, y: 0.5 };
    assert!(space.resolve(pt, &ctx, None).is_ok());

    // Wrong ViewId, missing delivery, foreign recipient, revision drifts.
    assert_eq!(
        CoordinateSpace::ViewNormalized(ViewId(99)).resolve(pt, &ctx, None),
        Err(RefusalCode::StaleContext)
    );
    assert_eq!(
        space.resolve(
            pt,
            &ViewContext {
                delivered: None,
                ..ctx
            },
            None
        ),
        Err(RefusalCode::ObservationExpired)
    );
    let foreign = FrameRecipient::Client(ClientId(uuid::Uuid::from_u128(0xDD04)));
    assert_eq!(
        space.resolve(
            pt,
            &ViewContext {
                recipient: foreign,
                ..ctx
            },
            None
        ),
        Err(RefusalCode::StaleContext)
    );
    for drifted in [
        ObservationStamp {
            topology_revision: source.topology_revision + 1,
            ..source
        },
        ObservationStamp {
            layout_revision: source.layout_revision + 1,
            ..source
        },
        ObservationStamp {
            bounds: rect(-1280, 1, 2560, 720),
            ..source
        },
    ] {
        assert_eq!(
            space.resolve(
                pt,
                &ViewContext {
                    source: &drifted,
                    ..ctx
                },
                None
            ),
            Err(RefusalCode::StaleContext)
        );
    }
    // `source_revision` drift is enforced at TargetBinding::check (covered in 7d).
    let source_rev_drift = ObservationStamp {
        source_revision: source.source_revision + 1,
        ..source
    };
    assert!(
        space
            .resolve(
                pt,
                &ViewContext {
                    source: &source_rev_drift,
                    ..ctx
                },
                None
            )
            .is_ok()
    );
}

// ---------------------------------------------------------------------------
// 7d. TargetBinding::check refuses every pinned dimension (no silent retarget)
// ---------------------------------------------------------------------------

#[test]
fn target_binding_preflight_refuses_every_pinned_dimension_without_retarget() {
    let target = make_target_binding();
    let sample = aries::desktop::viewport::ResolvedPoint {
        anchor: target.anchor.unwrap(),
        region: None,
    };
    let check = |live: &SurfaceEvidence,
                 sampled: Option<&aries::desktop::viewport::ResolvedPoint<'_>>| {
        target.check(SurfaceKind::Native, None, live, sampled)
    };
    assert_eq!(check(&target.evidence, Some(&sample)), CheckResult::Matched);

    // Each mutation changes one pinned invariant and must return Changed.
    type EvidenceMutation = (&'static str, fn(&mut SurfaceEvidence));
    let mutations: [EvidenceMutation; 10] = [
        ("binding_generation", |e| e.binding.binding_generation += 1),
        ("topology_revision", |e| e.topology_revision += 1),
        ("layout_revision", |e| e.layout_revision += 1),
        ("source_revision", |e| e.source_revision += 1),
        ("foreground_id", |e| {
            e.foreground.as_mut().unwrap().id = "0x999".into()
        }),
        ("foreground_owner_app", |e| {
            e.foreground.as_mut().unwrap().app = Some("other.exe".into())
        }),
        ("foreground_pid", |e| {
            e.foreground.as_mut().unwrap().process_id = Some(9999)
        }),
        ("foreground_lifetime", |e| {
            e.foreground.as_mut().unwrap().lifetime = Some("gen-2".into())
        }),
        ("outer_bounds", |e| {
            e.geometry.as_mut().unwrap().outer_bounds.x += 2
        }),
        ("visible_frame_bounds", |e| {
            e.geometry
                .as_mut()
                .unwrap()
                .visible_frame_bounds
                .as_mut()
                .unwrap()
                .width -= 4
        }),
    ];
    for (label, mutate) in mutations {
        let mut live = target.evidence.clone();
        mutate(&mut live);
        assert_eq!(
            check(&live, Some(&sample)),
            CheckResult::Changed,
            "mutation `{label}` must refuse"
        );
    }

    // Popup occluding the hit window invalidates the target.
    let mut occluded = target.evidence.clone();
    occluded.hit.as_mut().unwrap().id = "0xpopup".into();
    assert_eq!(check(&occluded, Some(&sample)), CheckResult::Changed);

    // Displaced anchor refuses (never silently adjusts).
    let displaced = aries::desktop::viewport::ResolvedPoint {
        anchor: (sample.anchor.0 + 1, sample.anchor.1),
        region: None,
    };
    assert_eq!(
        check(&target.evidence, Some(&displaced)),
        CheckResult::Changed
    );

    // Missing hit / geometry evidence returns Unavailable (never assumes Matched).
    assert_eq!(check(&target.evidence, None), CheckResult::Unavailable);
    let mut no_geom = target.evidence.clone();
    no_geom.geometry = None;
    assert_eq!(check(&no_geom, Some(&sample)), CheckResult::Unavailable);

    // Mismatched tile region refuses.
    let left_tile = ViewRegion {
        id: "left".into(),
        x: 0,
        y: 0,
        w: 320,
        h: 360,
        source_width: 640,
        source_height: 720,
    };
    let right_tile = ViewRegion {
        id: "right".into(),
        x: 320,
        ..left_tile.clone()
    };
    let right_sample = aries::desktop::viewport::ResolvedPoint {
        anchor: sample.anchor,
        region: Some(&right_tile),
    };
    assert_eq!(
        target.check(
            SurfaceKind::Native,
            Some(&left_tile),
            &target.evidence,
            Some(&right_sample),
        ),
        CheckResult::Changed
    );
}

// ---------------------------------------------------------------------------
// 7e. End-to-end ControlHandle/Host refuses stale foreground, bounds & obs id
// ---------------------------------------------------------------------------

#[tokio::test]
async fn control_host_refuses_stale_foreground_bounds_and_observation_with_zero_input() {
    let bounds = rect(0, 0, 1280, 720);
    let desktop = FakeDesktop::with_monitors(vec![monitor("main", bounds, 1.0, true)]).unwrap();
    desktop.set_active_window(Some(window("0x10", "Notes", "notepad.exe", bounds)));
    let (control, host, _wrapper) = start_control_with_fake(desktop.clone()).await;

    let obs = host.observe(CaptureRequest::default(), None).await.unwrap();
    let stale_env = env_for(&control).await;

    // 1. Stale observation ID refused with zero input.
    let bad_obs_env = Envelope {
        observation_id: Some(obs.observation_id + 99),
        ..stale_env.clone()
    };
    let res = control
        .submit(
            bad_obs_env,
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            res,
            ResultMsg::Nack { ref reason, .. }
                if reason.to_ascii_lowercase().contains("stale")
        ),
        "expected stale observation Nack, got {res:?}"
    );
    assert!(desktop.recorded().is_empty());

    // 2. Stale scene revision refused with zero input.
    let bad_scene_env = Envelope {
        scene_revision: stale_env.scene_revision + 5,
        ..stale_env.clone()
    };
    let res = control
        .submit(
            bad_scene_env,
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            res,
            ResultMsg::Nack { ref reason, .. }
                if reason.to_ascii_lowercase().contains("stale")
        ),
        "expected stale scene revision Nack, got {res:?}"
    );
    assert!(desktop.recorded().is_empty());

    // 3. Foreground window changed after observe -> refused with zero input.
    desktop.set_active_window(Some(window("0x20", "Other", "other.exe", bounds)));
    let res = host
        .submit(
            None,
            env_for(&control).await,
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        matches!(res, SubmissionOutcome::Rejected(_)),
        "changed foreground must be rejected, got {res:?}"
    );
    assert!(desktop.recorded().is_empty());

    // 4. Window bounds changed after fresh observe -> refused with zero input.
    host.observe(CaptureRequest::default(), None).await.unwrap();
    desktop.set_active_window(Some(window(
        "0x20",
        "Other",
        "other.exe",
        rect(40, 20, 1000, 600),
    )));
    let res = host
        .submit(
            None,
            env_for(&control).await,
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        matches!(res, SubmissionOutcome::Rejected(_)),
        "changed window bounds must be rejected, got {res:?}"
    );
    assert!(desktop.recorded().is_empty());

    control.stop().await.unwrap();
}

// ---------------------------------------------------------------------------
// 8. Fresh-frame-after-physical-input requirement
// ---------------------------------------------------------------------------

#[tokio::test]
async fn physical_input_requires_fresh_frame_after_resume_with_zero_input_before_refresh() {
    let bounds = rect(0, 0, 1280, 720);
    let desktop = FakeDesktop::with_monitors(vec![monitor("main", bounds, 1.0, true)]).unwrap();
    desktop.set_active_window(Some(window("0x30", "Doc", "editor.exe", bounds)));
    let (control, host, _wrapper) = start_control_with_fake(desktop.clone()).await;

    // Take an initial clean observation.
    let before = host.observe(CaptureRequest::default(), None).await.unwrap();
    let pre_takeover_env = env_for(&control).await;
    assert_eq!(pre_takeover_env.observation_id, Some(before.observation_id));

    // Enter Reviewing state via a risky Ask-mode click (zero input dispatched),
    // so physical user input triggers a real Owner takeover pause.
    let review_outcome = host
        .submit(
            None,
            pre_takeover_env.clone(),
            Update::Ready(Action::Click {
                target: Target::Query("Delete file".into()),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        matches!(review_outcome, SubmissionOutcome::Reviewing(_)),
        "expected Reviewing before physical takeover, got {review_outcome:?}"
    );
    assert!(desktop.recorded().is_empty(), "zero input during review");

    // Inject physical user input (button press off-overlay) to trigger takeover.
    desktop.inject_physical(InputKind::Button {
        button: MouseButton::Left,
        pressed: true,
        on_overlay: false,
    });
    timeout(Duration::from_secs(2), async {
        while control.status().await.unwrap().state != SessionState::Paused {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("physical input must pause the session");
    assert!(
        desktop.recorded().is_empty(),
        "zero input on physical takeover"
    );

    // Resume clears the pause but does NOT restore the pre-takeover observation.
    host.resume().await.unwrap();
    let after_resume = control.status().await.unwrap();
    assert_ne!(after_resume.state, SessionState::Paused);
    assert_eq!(
        after_resume.observation_id, None,
        "resume must require a fresh observation before acting"
    );

    // Submitting with the pre-takeover envelope must be refused with zero input.
    let stale_res = control
        .submit(
            pre_takeover_env.clone(),
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            stale_res,
            ResultMsg::Nack { ref reason, .. }
                if reason.to_ascii_lowercase().contains("stale")
        ),
        "pre-takeover observation must be rejected after physical input, got {stale_res:?}"
    );
    assert!(
        desktop.recorded().is_empty(),
        "zero input before fresh frame"
    );

    // Submitting with the post-resume envelope but reusing the old observation_id must also refuse.
    let post_resume_old_id = Envelope {
        observation_id: Some(before.observation_id),
        ..env_for(&control).await
    };
    let old_id_res = control
        .submit(
            post_resume_old_id,
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            old_id_res,
            ResultMsg::Nack { ref reason, .. }
                if reason.to_ascii_lowercase().contains("stale")
        ),
        "old observation_id must still be rejected after resume, got {old_id_res:?}"
    );
    assert!(
        desktop.recorded().is_empty(),
        "zero input with old observation_id"
    );

    // Once a fresh observation is taken after resume, the click succeeds.
    let fresh = host.observe(CaptureRequest::default(), None).await.unwrap();
    assert!(fresh.observation_id > before.observation_id);
    let ok_res = control
        .submit(
            env_for(&control).await,
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();
    assert!(
        !matches!(ok_res, ResultMsg::Nack { .. } | ResultMsg::Failed(_)),
        "expected action to succeed after fresh observation, got {ok_res:?}"
    );
    assert_eq!(desktop.recorded().len(), 1);

    control.stop().await.unwrap();
}

// ---------------------------------------------------------------------------
// 9. Post-click verification: capture failure reports AppliedUnverified, no retry
// ---------------------------------------------------------------------------

#[tokio::test]
async fn post_click_capture_failure_reports_applied_unverified_without_retry() {
    let bounds = rect(0, 0, 1280, 720);
    let desktop = FakeDesktop::with_monitors(vec![monitor("main", bounds, 1.0, true)]).unwrap();
    desktop.set_active_window(Some(window("0x40", "Canvas", "app.exe", bounds)));
    let (control, host, wrapper) = start_control_with_fake(desktop.clone()).await;

    host.observe(CaptureRequest::default(), None).await.unwrap();
    wrapper.arm_fail_after_apply();

    let res = control
        .submit(
            env_for(&control).await,
            Update::Ready(Action::Click {
                target: Target::Point(NormPoint { x: 0.5, y: 0.5 }),
                button: MouseButton::Left,
                count: 1,
            }),
        )
        .await
        .unwrap();

    assert!(
        matches!(
            res,
            ResultMsg::AppliedUnverified { ref reason, .. }
                if reason.to_ascii_lowercase().contains("capture")
        ),
        "expected AppliedUnverified after post-click capture failure, got {res:?}"
    );
    // Input must have been dispatched exactly once — never blindly retried.
    assert_eq!(
        desktop.recorded().len(),
        1,
        "post-click capture failure must never re-send input"
    );
    assert!(matches!(desktop.recorded()[0], Primitive::Click { .. }));

    control.stop().await.unwrap();
}
