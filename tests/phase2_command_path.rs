//! End-to-end test proving `src/instant`, `src/grammar`, and `src/memory` execute
//! through the real `ControlHandle::command()` path (not just unit tests).

use std::sync::Arc;

use aries::{
    control::{ControlConfig, ExecutionMode, start_control},
    desktop::{FakeDesktop, Rect, WindowInfo},
    memory::{
        AnchorCorner, PATCH_SIZE, PatchSignature, ResolutionStep, SavedActionKind, UiMemoryStore,
        UiTheme,
    },
    models::{RoutingConfig, routing::build_models},
    overlay::NoopOverlay,
};
use image::{Rgba, RgbaImage};

fn make_marker_frame(width: u32, height: u32, marker_xy: (u32, u32), color: [u8; 4]) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([235, 235, 235, 255]));
    for dy in 0..24 {
        for dx in 0..24 {
            let x = marker_xy.0.saturating_sub(12) + dx;
            let y = marker_xy.1.saturating_sub(12) + dy;
            if x < width && y < height {
                img.put_pixel(x, y, Rgba(color));
            }
        }
    }
    img
}

fn isolated_home(test_name: &str) -> Option<std::path::PathBuf> {
    const CHILD: &str = "ARIES_P2_PATH_HOME";
    if let Some(dir) = std::env::var_os(CHILD) {
        return Some(std::path::PathBuf::from(dir));
    }
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--test-threads=1", "-q"])
        .env(CHILD, dir.path())
        .env("LOCALAPPDATA", dir.path())
        .status()
        .unwrap();
    assert!(status.success(), "child test {test_name} failed");
    None
}

#[tokio::test]
async fn real_command_path_routes_instant_and_saved_memory_with_zero_model_calls() {
    let Some(home) =
        isolated_home("real_command_path_routes_instant_and_saved_memory_with_zero_model_calls")
    else {
        return;
    };
    let store = UiMemoryStore::new(home.join("Aries"));
    let desktop = Arc::new(FakeDesktop::new());
    let win_bounds = Rect {
        x: 100,
        y: 80,
        width: 400,
        height: 300,
    };
    desktop.set_active_window(Some(WindowInfo {
        id: "fake".into(),
        title: "Test App".into(),
        app: Some("TestApp.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    // Save a frame where a blue button sits at (-50, -40) from BottomRight = (450, 340).
    let frame1 = make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]);
    desktop.set_frame(frame1.clone()).unwrap();

    // Seed a verified relative-position entry matching the host theme polarity.
    #[cfg(windows)]
    let theme = if aries::desktop::Win32Desktop::system_uses_light_theme() {
        UiTheme::Light
    } else {
        UiTheme::Dark
    };
    #[cfg(not(windows))]
    let theme = UiTheme::Light;
    let patch = PatchSignature::capture(&frame1, 450, 340, PATCH_SIZE).unwrap();
    let (corner, dx, dy) = AnchorCorner::nearest(win_bounds, 450, 340);
    store
        .upsert(
            "click submit button",
            "TestApp.exe",
            SavedActionKind::Click {
                button: "left".into(),
                count: 1,
            },
            None,
            Some(aries::memory::RelativePosition {
                corner,
                dx,
                dy,
                app_version: "1.0".into(),
                dpi: 96,
                theme,
                patch,
            }),
            false,
        )
        .unwrap();

    let cfg = ControlConfig {
        execution_mode: ExecutionMode::Standard,
        ..ControlConfig::default()
    };
    // Brain is disabled — proving neither command makes a model call.
    let control = start_control(
        cfg,
        desktop.clone(),
        Arc::new(NoopOverlay::new()),
        None,
        build_models(&RoutingConfig::default()).unwrap(),
    )
    .await
    .unwrap();

    // 1. Instant command through the real ControlHandle::command path.
    control.command("zoom in".into()).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    let recorded = desktop.recorded();
    assert!(
        recorded
            .iter()
            .any(|p| matches!(p, aries::desktop::Primitive::Key { chord } if chord.iter().any(|k| k.eq_ignore_ascii_case("Ctrl")))),
        "expected zoom in Ctrl+= key chord, got {recorded:?}"
    );

    // 2. Saved-position memory hit after moving AND resizing the window.
    let moved_bounds = Rect {
        x: 320,
        y: 160,
        width: 560,
        height: 420,
    };
    desktop.set_active_window(Some(WindowInfo {
        id: "fake".into(),
        title: "Test App".into(),
        app: Some("TestApp.exe".into()),
        editable: None,
        bounds: Some(moved_bounds),
    }));
    // Same (-50, -40) offset from BottomRight -> (320+560-50, 160+420-40) = (830, 540).
    let frame2 = make_marker_frame(1280, 720, (830, 540), [20, 110, 230, 255]);
    desktop.set_frame(frame2).unwrap();
    control.command("click submit button".into()).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // 3. Stale entry (patch changed at target spot) must be discarded without clicking.
    let stale_frame = make_marker_frame(1280, 720, (120, 120), [220, 30, 30, 255]);
    desktop.set_frame(stale_frame).unwrap();
    let _ = control.command("click submit button".into()).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let log = store.read_resolutions().unwrap();
    assert!(
        log.iter()
            .any(|r| r.step == ResolutionStep::Direct && r.model_calls == 0),
        "expected Direct instant log entry, got {log:?}"
    );
    assert!(
        log.iter()
            .any(|r| r.step == ResolutionStep::SavedPosition && r.model_calls == 0),
        "expected SavedPosition log entry, got {log:?}"
    );
    assert!(
        log.iter().any(|r| r.discarded_stale),
        "expected stale entry discard in log, got {log:?}"
    );
    assert!(store.find("click submit button", "TestApp.exe").unwrap().is_none());

    control.stop().await.unwrap();
}
