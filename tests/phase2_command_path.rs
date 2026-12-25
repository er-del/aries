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
        .env("ARIES_UI_MEMORY_DIR", dir.path().join("Aries"))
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
        ui_memory_enabled: true,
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
    assert!(
        store
            .find("click submit button", "TestApp.exe")
            .unwrap()
            .is_none()
    );

    control.stop().await.unwrap();
}

#[tokio::test]
async fn verified_model_click_saves_to_memory_and_repeat_uses_zero_model_calls() {
    use aries::{
        control::{Action, Envelope, Update},
        desktop::{MouseButton, NormPoint},
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Output, Target, Verdict,
            Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let Some(home) =
        isolated_home("verified_model_click_saves_to_memory_and_repeat_uses_zero_model_calls")
    else {
        return;
    };

    struct MockClickBrain {
        calls: Arc<AtomicUsize>,
    }
    impl Brain for MockClickBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            let calls = Arc::clone(&self.calls);
            Box::pin(stream::unfold(
                (input, calls, ctx, false),
                |(mut input, calls, ctx, sent)| async move {
                    if sent {
                        return None;
                    }
                    let mut saw_text = false;
                    let mut obs_id: Option<u64> = None;
                    while let Some(ev) = input.next().await {
                        match ev {
                            BrainInput::Text(_) => saw_text = true,
                            BrainInput::Observation { observation, .. } => {
                                obs_id = Some(observation.observation_id)
                            }
                            _ => {}
                        }
                        if saw_text && let Some(oid) = obs_id {
                            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                            return Some((
                                Ok(BrainEvent::Update {
                                    envelope: Envelope {
                                        session_id: ctx.session_id.clone(),
                                        generation_id: ctx.generation_id,
                                        seq: n as u64,
                                        command_id: format!("mock-{n}"),
                                        observation_id: Some(oid),
                                        scene_revision: 1,
                                    },
                                    update: Update::Ready(Action::Click {
                                        target: Target::Point(NormPoint {
                                            x: 450.0 / 1280.0,
                                            y: 340.0 / 720.0,
                                        }),
                                        button: MouseButton::Left,
                                        count: 1,
                                    }),
                                }),
                                (input, calls, ctx, true),
                            ));
                        }
                    }
                    None
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async {
                Ok(Verdict::Confirmed {
                    reason: "clicked".into(),
                })
            })
        }
    }

    let model_calls = Arc::new(AtomicUsize::new(0));
    let store = UiMemoryStore::new(home.join("Aries"));
    assert!(!home.join("Aries").join("ui_memory.json").exists());

    let desktop = Arc::new(FakeDesktop::new());
    let win_bounds = Rect {
        x: 100,
        y: 80,
        width: 400,
        height: 300,
    };
    desktop.set_active_window(Some(WindowInfo {
        id: "fake".into(),
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    let frame = make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]);
    desktop.set_frame(frame).unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(MockClickBrain {
        calls: Arc::clone(&model_calls),
    });
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let cfg = ControlConfig {
        execution_mode: ExecutionMode::Standard,
        ui_memory_enabled: true,
        ..ControlConfig::default()
    };
    let control = start_control(
        cfg,
        desktop.clone(),
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    // 1. First command (empty memory) -> waits for real terminal CommandOutcome.
    let outcome1 = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(
            aries::control::CommandOrigin::LocalText,
            "click save button".into(),
        ),
    )
    .await
    .expect("step 1 timed out")
    .unwrap();
    assert_eq!(outcome1, aries::control::CommandOutcome::Completed);
    assert_eq!(
        model_calls.load(Ordering::SeqCst),
        1,
        "first call must hit model"
    );
    let mem = store.load().unwrap();
    assert_eq!(
        mem.entries.len(),
        1,
        "verified click must be saved to ui_memory.json"
    );
    assert_eq!(mem.entries[0].phrase, "click save button");

    // 2. Repeat command -> resolves from ui_memory.json with 0 additional model calls and clicks the right spot!
    let outcome2 = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(
            aries::control::CommandOrigin::LocalText,
            "click save button".into(),
        ),
    )
    .await
    .expect("step 2 timed out")
    .unwrap();
    assert_eq!(outcome2, aries::control::CommandOutcome::Completed);
    assert_eq!(
        model_calls.load(Ordering::SeqCst),
        1,
        "repeat must use 0 model calls"
    );
    let recorded = desktop.recorded();
    let click_points: Vec<NormPoint> = recorded
        .iter()
        .filter_map(|p| match p {
            aries::desktop::Primitive::Click { point, .. } => Some(*point),
            _ => None,
        })
        .collect();
    assert_eq!(click_points.len(), 2, "expected 2 clicks total");
    let repeat_pt = click_points[1];
    assert!(
        (repeat_pt.x - 450.0 / 1280.0).abs() < 0.01 && (repeat_pt.y - 340.0 / 720.0).abs() < 0.01,
        "repeat clicked wrong spot: {repeat_pt:?}"
    );

    let log = store.read_resolutions().unwrap();
    assert!(
        log.iter()
            .any(|r| r.step == ResolutionStep::SavedPosition && r.model_calls == 0),
        "expected SavedPosition 0-model-call log entry, got {log:?}"
    );
    control.stop().await.unwrap();
}

#[tokio::test]
async fn two_click_command_saves_nothing() {
    use aries::{
        control::{Action, CommandOrigin, Envelope, Update},
        desktop::{MouseButton, NormPoint},
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Output, Target, Verdict,
            Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) = isolated_home("two_click_command_saves_nothing") else {
        return;
    };

    struct TwoClickBrain;
    impl Brain for TwoClickBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            Box::pin(stream::unfold(
                (input, ctx, 0u8, None::<u64>),
                |(mut input, ctx, sent, mut oid)| async move {
                    if sent >= 2 {
                        return None;
                    }
                    if sent == 0 {
                        let mut saw_text = false;
                        while let Some(ev) = input.next().await {
                            match ev {
                                BrainInput::Text(_) => saw_text = true,
                                BrainInput::Observation { observation, .. } => {
                                    oid = Some(observation.observation_id);
                                }
                                _ => {}
                            }
                            if saw_text && oid.is_some() {
                                break;
                            }
                        }
                    } else {
                        while let Some(ev) = input.next().await {
                            if matches!(ev, BrainInput::ToolResult { .. }) {
                                break;
                            }
                        }
                    }
                    let obs_id = oid?;
                    let idx = sent + 1;
                    let pt = if idx == 1 {
                        (450.0 / 1280.0, 340.0 / 720.0)
                    } else {
                        (480.0 / 1280.0, 350.0 / 720.0)
                    };
                    Some((
                        Ok(BrainEvent::Update {
                            envelope: Envelope {
                                session_id: ctx.session_id.clone(),
                                generation_id: ctx.generation_id,
                                seq: u64::from(idx),
                                command_id: format!("two-{idx}"),
                                observation_id: Some(obs_id),
                                scene_revision: 1,
                            },
                            update: Update::Ready(Action::Click {
                                target: Target::Point(NormPoint { x: pt.0, y: pt.1 }),
                                button: MouseButton::Left,
                                count: 1,
                            }),
                        }),
                        (input, ctx, idx, oid),
                    ))
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async { Ok(Verdict::Confirmed { reason: "ok".into() }) })
        }
    }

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
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    desktop
        .set_frame(make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]))
        .unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(TwoClickBrain);
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop,
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "open menu and select".into()),
    )
    .await
    .expect("two-click command timed out")
    .unwrap();

    assert!(
        store.load().unwrap().entries.is_empty(),
        "multi-click command must NOT save any single click to ui_memory.json"
    );
    control.stop().await.unwrap();
}

#[tokio::test]
async fn unconfirmed_or_failed_click_saves_nothing() {
    use aries::{
        control::{Action, CommandOrigin, Envelope, Update},
        desktop::{MouseButton, NormPoint},
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Output, Target, Verdict,
            Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) = isolated_home("unconfirmed_or_failed_click_saves_nothing") else {
        return;
    };

    struct OneClickBrain;
    impl Brain for OneClickBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            Box::pin(stream::unfold(
                (input, ctx, false),
                |(mut input, ctx, sent)| async move {
                    if sent {
                        return None;
                    }
                    let mut saw_text = false;
                    let mut oid = None;
                    while let Some(ev) = input.next().await {
                        match ev {
                            BrainInput::Text(_) => saw_text = true,
                            BrainInput::Observation { observation, .. } => {
                                oid = Some(observation.observation_id)
                            }
                            _ => {}
                        }
                        if saw_text && let Some(obs_id) = oid {
                            return Some((
                                Ok(BrainEvent::Update {
                                    envelope: Envelope {
                                        session_id: ctx.session_id.clone(),
                                        generation_id: ctx.generation_id,
                                        seq: 1,
                                        command_id: "unc-1".into(),
                                        observation_id: Some(obs_id),
                                        scene_revision: 1,
                                    },
                                    update: Update::Ready(Action::Click {
                                        target: Target::Point(NormPoint {
                                            x: 450.0 / 1280.0,
                                            y: 340.0 / 720.0,
                                        }),
                                        button: MouseButton::Left,
                                        count: 1,
                                    }),
                                }),
                                (input, ctx, true),
                            ));
                        }
                    }
                    None
                },
            ))
        }
    }

    struct UncertainVerify;
    impl Verify for UncertainVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async {
                Ok(Verdict::Uncertain {
                    reason: "no visible change".into(),
                })
            })
        }
    }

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
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    desktop
        .set_frame(make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]))
        .unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(OneClickBrain);
    models.verify = Arc::new(UncertainVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop,
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "click save button".into()),
    )
    .await
    .expect("unconfirmed click timed out")
    .unwrap();

    assert!(
        store.load().unwrap().entries.is_empty(),
        "unconfirmed click must NOT be saved to ui_memory.json"
    );
    control.stop().await.unwrap();
}

#[tokio::test]
async fn password_field_click_is_never_saved() {
    use aries::{
        control::{Action, CommandOrigin, Envelope, Update},
        desktop::{MouseButton, NormPoint},
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Output, Target, Verdict,
            Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) = isolated_home("password_field_click_is_never_saved") else {
        return;
    };

    struct OneClickBrain;
    impl Brain for OneClickBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            Box::pin(stream::unfold(
                (input, ctx, false),
                |(mut input, ctx, sent)| async move {
                    if sent {
                        return None;
                    }
                    let mut saw_text = false;
                    let mut oid = None;
                    while let Some(ev) = input.next().await {
                        match ev {
                            BrainInput::Text(_) => saw_text = true,
                            BrainInput::Observation { observation, .. } => {
                                oid = Some(observation.observation_id)
                            }
                            _ => {}
                        }
                        if saw_text && let Some(obs_id) = oid {
                            return Some((
                                Ok(BrainEvent::Update {
                                    envelope: Envelope {
                                        session_id: ctx.session_id.clone(),
                                        generation_id: ctx.generation_id,
                                        seq: 1,
                                        command_id: "pw-1".into(),
                                        observation_id: Some(obs_id),
                                        scene_revision: 1,
                                    },
                                    update: Update::Ready(Action::Click {
                                        target: Target::Point(NormPoint {
                                            x: 450.0 / 1280.0,
                                            y: 340.0 / 720.0,
                                        }),
                                        button: MouseButton::Left,
                                        count: 1,
                                    }),
                                }),
                                (input, ctx, true),
                            ));
                        }
                    }
                    None
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async {
                Ok(Verdict::Confirmed {
                    reason: "clicked".into(),
                })
            })
        }
    }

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
        title: "Sign In - Password".into(),
        app: Some("Auth.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    desktop
        .set_frame(make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]))
        .unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(OneClickBrain);
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop,
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "click password input".into()),
    )
    .await
    .expect("password click timed out")
    .unwrap();

    assert!(
        store.load().unwrap().entries.is_empty(),
        "password field click must NEVER be saved to ui_memory.json"
    );
    control.stop().await.unwrap();
}

#[tokio::test]
async fn describe_the_draft_saves_nothing_even_if_it_clicks() {
    use aries::{
        control::{Action, CommandOrigin, Envelope, Update},
        desktop::{MouseButton, NormPoint},
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Output, Target, Verdict,
            Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) = isolated_home("describe_the_draft_saves_nothing_even_if_it_clicks") else {
        return;
    };

    struct OneClickBrain;
    impl Brain for OneClickBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            Box::pin(stream::unfold(
                (input, ctx, false),
                |(mut input, ctx, sent)| async move {
                    if sent {
                        return None;
                    }
                    let mut saw_text = false;
                    let mut oid = None;
                    while let Some(ev) = input.next().await {
                        match ev {
                            BrainInput::Text(_) => saw_text = true,
                            BrainInput::Observation { observation, .. } => {
                                oid = Some(observation.observation_id)
                            }
                            _ => {}
                        }
                        if saw_text && let Some(obs_id) = oid {
                            return Some((
                                Ok(BrainEvent::Update {
                                    envelope: Envelope {
                                        session_id: ctx.session_id.clone(),
                                        generation_id: ctx.generation_id,
                                        seq: 1,
                                        command_id: "desc-1".into(),
                                        observation_id: Some(obs_id),
                                        scene_revision: 1,
                                    },
                                    update: Update::Ready(Action::Click {
                                        target: Target::Point(NormPoint {
                                            x: 450.0 / 1280.0,
                                            y: 340.0 / 720.0,
                                        }),
                                        button: MouseButton::Left,
                                        count: 1,
                                    }),
                                }),
                                (input, ctx, true),
                            ));
                        }
                    }
                    None
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async {
                Ok(Verdict::Confirmed {
                    reason: "clicked".into(),
                })
            })
        }
    }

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
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    desktop
        .set_frame(make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]))
        .unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(OneClickBrain);
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop,
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "describe the draft".into()),
    )
    .await
    .expect("describe command timed out")
    .unwrap();

    assert!(
        store.load().unwrap().entries.is_empty(),
        "descriptive phrase 'describe the draft' must NOT be saved even if it clicks"
    );
    control.stop().await.unwrap();
}

#[tokio::test]
async fn multi_click_command_preserves_earlier_saved_entry() {
    use std::sync::atomic::{AtomicU8, Ordering};
    use aries::{
        control::{Action, CommandOrigin, Envelope, Update},
        desktop::{MouseButton, NormPoint},
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Output, Target, Verdict,
            Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) = isolated_home("multi_click_command_preserves_earlier_saved_entry") else {
        return;
    };

    struct ScriptedBrain {
        phase: Arc<AtomicU8>,
    }
    impl Brain for ScriptedBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            let phase = Arc::clone(&self.phase);
            Box::pin(stream::unfold(
                (input, ctx, phase, 0u8, None::<u64>),
                |(mut input, ctx, phase, sent, mut oid)| async move {
                    let current = phase.load(Ordering::SeqCst);
                    let max_clicks = if current == 0 { 1 } else { 2 };
                    if sent >= max_clicks {
                        return None;
                    }
                    if sent == 0 {
                        let mut saw_text = false;
                        while let Some(ev) = input.next().await {
                            match ev {
                                BrainInput::Text(_) => saw_text = true,
                                BrainInput::Observation { observation, .. } => {
                                    oid = Some(observation.observation_id);
                                }
                                _ => {}
                            }
                            if saw_text && oid.is_some() {
                                break;
                            }
                        }
                    } else {
                        while let Some(ev) = input.next().await {
                            if matches!(ev, BrainInput::ToolResult { .. }) {
                                break;
                            }
                        }
                    }
                    let obs_id = oid?;
                    let idx = sent + 1;
                    let pt = if idx == 1 {
                        (450.0 / 1280.0, 340.0 / 720.0)
                    } else {
                        (475.0 / 1280.0, 355.0 / 720.0)
                    };
                    Some((
                        Ok(BrainEvent::Update {
                            envelope: Envelope {
                                session_id: ctx.session_id.clone(),
                                generation_id: ctx.generation_id,
                                seq: u64::from(current) * 10 + u64::from(idx),
                                command_id: format!("p{current}-c{idx}"),
                                observation_id: Some(obs_id),
                                scene_revision: 1,
                            },
                            update: Update::Ready(Action::Click {
                                target: Target::Point(NormPoint { x: pt.0, y: pt.1 }),
                                button: MouseButton::Left,
                                count: 1,
                            }),
                        }),
                        (input, ctx, phase, idx, oid),
                    ))
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async { Ok(Verdict::Confirmed { reason: "ok".into() }) })
        }
    }

    let phase = Arc::new(AtomicU8::new(0));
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
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    desktop
        .set_frame(make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]))
        .unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(ScriptedBrain {
        phase: Arc::clone(&phase),
    });
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop,
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    // 1. Single confirmed click saves an entry.
    let outcome1 = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "click save button".into()),
    )
    .await
    .expect("step 1 timed out")
    .unwrap();
    assert_eq!(outcome1, aries::control::CommandOutcome::Completed);
    let saved_before = store.load().unwrap().entries;
    assert_eq!(saved_before.len(), 1);
    let earlier_id = saved_before[0].id.clone();

    // 2. Subsequent multi-click command must NOT save itself AND must NOT delete the earlier entry.
    phase.store(1, Ordering::SeqCst);
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "open menu and pick".into()),
    )
    .await
    .expect("step 2 timed out")
    .unwrap();

    let saved_after = store.load().unwrap().entries;
    assert_eq!(saved_after.len(), 1, "earlier entry must still exist");
    assert_eq!(saved_after[0].id, earlier_id);
    assert_eq!(saved_after[0].phrase, "click save button");
    control.stop().await.unwrap();
}

#[tokio::test]
async fn semantic_action_click_saves_pre_click_patch_and_repeat_uses_zero_model_calls() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use aries::{
        control::{CommandOrigin, Envelope, Update},
        desktop::NormPoint,
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Motor, MotorGoal,
            MotorEvent, Output, Verdict, Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) =
        isolated_home("semantic_action_click_saves_pre_click_patch_and_repeat_uses_zero_model_calls")
    else {
        return;
    };

    struct SemanticClickBrain {
        calls: Arc<AtomicUsize>,
    }
    impl Brain for SemanticClickBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            let calls = Arc::clone(&self.calls);
            Box::pin(stream::unfold(
                (input, ctx, calls, false),
                |(mut input, ctx, calls, sent)| async move {
                    if sent {
                        return None;
                    }
                    let mut saw_text = false;
                    let mut oid = None;
                    while let Some(ev) = input.next().await {
                        match ev {
                            BrainInput::Text(_) => saw_text = true,
                            BrainInput::Observation { observation, .. } => {
                                oid = Some(observation.observation_id)
                            }
                            _ => {}
                        }
                        if saw_text && let Some(obs_id) = oid {
                            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                            return Some((
                                Ok(BrainEvent::Update {
                                    envelope: Envelope {
                                        session_id: ctx.session_id.clone(),
                                        generation_id: ctx.generation_id,
                                        seq: n as u64,
                                        command_id: format!("sem-{n}"),
                                        observation_id: Some(obs_id),
                                        scene_revision: 1,
                                    },
                                    update: Update::SemanticAction {
                                        intent: "click".into(),
                                        target: "Save button".into(),
                                        expected_effect: "Save button clicked".into(),
                                    },
                                }),
                                (input, ctx, calls, true),
                            ));
                        }
                    }
                    None
                },
            ))
        }
    }

    struct FixedPointMotor;
    impl Motor for FixedPointMotor {
        fn run(
            &self,
            _ctx: Ctx,
            _goal: MotorGoal,
            observations: Input<aries::desktop::Observation>,
        ) -> Output<MotorEvent> {
            Box::pin(stream::unfold(
                (observations, false),
                |(mut observations, sent)| async move {
                    if sent {
                        return None;
                    }
                    let obs = observations.next().await?;
                    Some((
                        Ok(MotorEvent::Target {
                            observation_id: obs.observation_id,
                            point: NormPoint {
                                x: 450.0 / 1280.0,
                                y: 340.0 / 720.0,
                            },
                            bounds: None,
                        }),
                        (observations, true),
                    ))
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async {
                Ok(Verdict::Confirmed {
                    reason: "button clicked".into(),
                })
            })
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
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
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(win_bounds),
    }));
    let pre_frame = make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]);
    desktop.set_frame(pre_frame.clone()).unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(SemanticClickBrain {
        calls: Arc::clone(&calls),
    });
    models.motor = Arc::new(FixedPointMotor);
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop.clone(),
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    let expected_patch = PatchSignature::capture(&pre_frame, 450, 340, PATCH_SIZE).unwrap();

    // 1. First call: semantic_action click -> resolved via motor -> saved with exact pre-click patch.
    let outcome1 = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "click save button".into()),
    )
    .await
    .expect("step 1 timed out")
    .unwrap();
    assert_eq!(outcome1, aries::control::CommandOutcome::Completed);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let entries = store.load().unwrap().entries;
    assert_eq!(entries.len(), 1);
    let saved_pos = entries[0].position.as_ref().expect("saved relative position");
    assert_eq!(saved_pos.patch, expected_patch, "patch must come from pre-click frame");
    assert_eq!(saved_pos.corner.resolve(win_bounds, saved_pos.dx, saved_pos.dy), (450, 340));

    // 2. Repeat: 0 model calls, exact same spot clicked.
    let outcome2 = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "click save button".into()),
    )
    .await
    .expect("step 2 timed out")
    .unwrap();
    assert_eq!(outcome2, aries::control::CommandOutcome::Completed);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "repeat must make 0 model calls");
    let clicks: Vec<NormPoint> = desktop
        .recorded()
        .iter()
        .filter_map(|p| match p {
            aries::desktop::Primitive::Click { point, .. } => Some(*point),
            _ => None,
        })
        .collect();
    assert_eq!(clicks.len(), 2);
    assert!(
        (clicks[1].x - 450.0 / 1280.0).abs() < 0.01 && (clicks[1].y - 340.0 / 720.0).abs() < 0.01
    );
    control.stop().await.unwrap();
}

#[tokio::test]
async fn semantic_action_two_click_saves_nothing() {
    use aries::{
        control::{CommandOrigin, Envelope, Update},
        desktop::NormPoint,
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Motor, MotorGoal,
            MotorEvent, Output, Verdict, Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) = isolated_home("semantic_action_two_click_saves_nothing") else {
        return;
    };

    struct TwoSemanticBrain;
    impl Brain for TwoSemanticBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            Box::pin(stream::unfold(
                (input, ctx, 0u8, None::<u64>),
                |(mut input, ctx, sent, mut oid)| async move {
                    if sent >= 2 {
                        return None;
                    }
                    if sent == 0 {
                        let mut saw_text = false;
                        while let Some(ev) = input.next().await {
                            match ev {
                                BrainInput::Text(_) => saw_text = true,
                                BrainInput::Observation { observation, .. } => {
                                    oid = Some(observation.observation_id)
                                }
                                _ => {}
                            }
                            if saw_text && oid.is_some() {
                                break;
                            }
                        }
                    } else {
                        while let Some(ev) = input.next().await {
                            if matches!(ev, BrainInput::ToolResult { .. }) {
                                break;
                            }
                        }
                    }
                    let obs_id = oid?;
                    let idx = sent + 1;
                    Some((
                        Ok(BrainEvent::Update {
                            envelope: Envelope {
                                session_id: ctx.session_id.clone(),
                                generation_id: ctx.generation_id,
                                seq: u64::from(idx),
                                command_id: format!("sem2-{idx}"),
                                observation_id: Some(obs_id),
                                scene_revision: 1,
                            },
                            update: Update::SemanticAction {
                                intent: "click".into(),
                                target: format!("Button {idx}"),
                                expected_effect: "clicked".into(),
                            },
                        }),
                        (input, ctx, idx, oid),
                    ))
                },
            ))
        }
    }

    struct FixedPointMotor;
    impl Motor for FixedPointMotor {
        fn run(
            &self,
            _ctx: Ctx,
            _goal: MotorGoal,
            observations: Input<aries::desktop::Observation>,
        ) -> Output<MotorEvent> {
            Box::pin(stream::unfold(
                (observations, false),
                |(mut observations, sent)| async move {
                    if sent {
                        return None;
                    }
                    let obs = observations.next().await?;
                    Some((
                        Ok(MotorEvent::Target {
                            observation_id: obs.observation_id,
                            point: NormPoint {
                                x: 450.0 / 1280.0,
                                y: 340.0 / 720.0,
                            },
                            bounds: None,
                        }),
                        (observations, true),
                    ))
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async { Ok(Verdict::Confirmed { reason: "ok".into() }) })
        }
    }

    let store = UiMemoryStore::new(home.join("Aries"));
    let desktop = Arc::new(FakeDesktop::new());
    desktop.set_active_window(Some(WindowInfo {
        id: "fake".into(),
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(Rect {
            x: 100,
            y: 80,
            width: 400,
            height: 300,
        }),
    }));
    desktop
        .set_frame(make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]))
        .unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(TwoSemanticBrain);
    models.motor = Arc::new(FixedPointMotor);
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop,
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "open file menu".into()),
    )
    .await
    .expect("two semantic clicks timed out")
    .unwrap();

    assert!(store.load().unwrap().entries.is_empty());
    control.stop().await.unwrap();
}

#[tokio::test]
async fn semantic_action_password_field_is_never_saved() {
    use aries::{
        control::{CommandOrigin, Envelope, Update},
        desktop::NormPoint,
        models::{
            Brain, BrainEvent, BrainInput, Check, Ctx, Input, ModelBundle, Motor, MotorGoal,
            MotorEvent, Output, Verdict, Verify,
        },
    };
    use futures::{StreamExt, future::BoxFuture, stream};

    let Some(home) = isolated_home("semantic_action_password_field_is_never_saved") else {
        return;
    };

    struct PasswordSemanticBrain;
    impl Brain for PasswordSemanticBrain {
        fn open(&self, ctx: Ctx, input: Input<BrainInput>) -> Output<BrainEvent> {
            Box::pin(stream::unfold(
                (input, ctx, false),
                |(mut input, ctx, sent)| async move {
                    if sent {
                        return None;
                    }
                    let mut saw_text = false;
                    let mut oid = None;
                    while let Some(ev) = input.next().await {
                        match ev {
                            BrainInput::Text(_) => saw_text = true,
                            BrainInput::Observation { observation, .. } => {
                                oid = Some(observation.observation_id)
                            }
                            _ => {}
                        }
                        if saw_text && let Some(obs_id) = oid {
                            return Some((
                                Ok(BrainEvent::Update {
                                    envelope: Envelope {
                                        session_id: ctx.session_id.clone(),
                                        generation_id: ctx.generation_id,
                                        seq: 1,
                                        command_id: "sem-pw-1".into(),
                                        observation_id: Some(obs_id),
                                        scene_revision: 1,
                                    },
                                    update: Update::SemanticAction {
                                        intent: "click".into(),
                                        target: "password textbox".into(),
                                        expected_effect: "focused password textbox".into(),
                                    },
                                }),
                                (input, ctx, true),
                            ));
                        }
                    }
                    None
                },
            ))
        }
    }

    struct FixedPointMotor;
    impl Motor for FixedPointMotor {
        fn run(
            &self,
            _ctx: Ctx,
            _goal: MotorGoal,
            observations: Input<aries::desktop::Observation>,
        ) -> Output<MotorEvent> {
            Box::pin(stream::unfold(
                (observations, false),
                |(mut observations, sent)| async move {
                    if sent {
                        return None;
                    }
                    let obs = observations.next().await?;
                    Some((
                        Ok(MotorEvent::Target {
                            observation_id: obs.observation_id,
                            point: NormPoint {
                                x: 450.0 / 1280.0,
                                y: 340.0 / 720.0,
                            },
                            bounds: None,
                        }),
                        (observations, true),
                    ))
                },
            ))
        }
    }

    struct AlwaysConfirmedVerify;
    impl Verify for AlwaysConfirmedVerify {
        fn assess(
            &self,
            _ctx: Ctx,
            _input: Check,
        ) -> BoxFuture<'static, Result<Verdict, aries::models::ModelError>> {
            Box::pin(async { Ok(Verdict::Confirmed { reason: "ok".into() }) })
        }
    }

    let store = UiMemoryStore::new(home.join("Aries"));
    let desktop = Arc::new(FakeDesktop::new());
    desktop.set_active_window(Some(WindowInfo {
        id: "fake".into(),
        title: "Editor".into(),
        app: Some("Editor.exe".into()),
        editable: None,
        bounds: Some(Rect {
            x: 100,
            y: 80,
            width: 400,
            height: 300,
        }),
    }));
    desktop
        .set_frame(make_marker_frame(1280, 720, (450, 340), [20, 110, 230, 255]))
        .unwrap();

    let mut models: ModelBundle = build_models(&RoutingConfig::default()).unwrap();
    models.brain = Arc::new(PasswordSemanticBrain);
    models.motor = Arc::new(FixedPointMotor);
    models.verify = Arc::new(AlwaysConfirmedVerify);

    let control = start_control(
        ControlConfig {
            execution_mode: ExecutionMode::Standard,
            ui_memory_enabled: true,
            ..ControlConfig::default()
        },
        desktop,
        Arc::new(NoopOverlay::new()),
        None,
        models,
    )
    .await
    .unwrap();

    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        control.command_with_origin(CommandOrigin::LocalText, "click login field".into()),
    )
    .await
    .expect("password semantic click timed out")
    .unwrap();

    assert!(store.load().unwrap().entries.is_empty());
    control.stop().await.unwrap();
}
