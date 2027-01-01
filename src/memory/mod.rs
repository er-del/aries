//! Four-tier UI memory and resolution logging.
//!
//! Lookup order:
//! 1. Direct API / keyboard shortcut (`crate::instant`)
//! 2. Saved UI Automation selector (via warm supervised UIA worker)
//! 3. Saved window-relative position (tagged with app version, DPI, theme, and pixel patch)
//! 4. Model fallback (reusing DeskDive's `Brain` providers) -> verify -> save for next time

pub mod resolver;
pub mod session_journal;
pub mod store;

pub use resolver::{
    BrainModelLookup, ExecOutcome, FourTierResolver, MemoryBackend, ModelLookup, ModelProposal,
    ResolutionResult, WindowContext, format_transcript_prompt,
};
pub use session_journal::{
    JournalAction, MAX_JOURNAL_ACTIONS, MAX_JOURNAL_RECENT_ITEMS, SessionJournal, TurnSource,
};
pub use store::{
    AnchorCorner, FORMAT_VERSION, MEMORY_FILENAME, MemoryEntry, MemoryError, PATCH_MAD_THRESHOLD,
    PATCH_SIZE, PatchSignature, RESOLUTION_LOG_FILENAME, RelativePosition, ResolutionRecord,
    ResolutionStep, SavedActionKind, UiMemoryFile, UiMemoryStore, UiTheme,
    is_cacheable_action_phrase, normalize_app, normalize_phrase,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        desktop::{
            Rect,
            semantic::uia::{SelectorMatch, UiaSelector},
        },
        instant::Intent,
    };
    use futures::future::BoxFuture;
    use image::{Rgba, RgbaImage};
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    };
    use std::time::Duration;

    fn make_frame(width: u32, height: u32, marker_xy: (u32, u32), color: [u8; 4]) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(width, height, Rgba([240, 240, 240, 255]));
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

    struct FakeBackend {
        frame: Mutex<RgbaImage>,
        selector_rect: Mutex<Option<SelectorMatch>>,
        clicks: Mutex<Vec<(i32, i32)>>,
        intents: Mutex<Vec<Intent>>,
        verify_next: AtomicBool,
    }

    impl FakeBackend {
        fn new(frame: RgbaImage) -> Self {
            Self {
                frame: Mutex::new(frame),
                selector_rect: Mutex::new(None),
                clicks: Mutex::new(Vec::new()),
                intents: Mutex::new(Vec::new()),
                verify_next: AtomicBool::new(true),
            }
        }
    }

    impl MemoryBackend for FakeBackend {
        fn execute_intent<'a>(
            &'a self,
            intent: &'a Intent,
            _ctx: &'a WindowContext,
        ) -> BoxFuture<'a, Result<ExecOutcome, String>> {
            self.intents.lock().unwrap().push(intent.clone());
            Box::pin(async {
                Ok(ExecOutcome {
                    verified: true,
                    target_is_password: false,
                    detail: "direct".into(),
                })
            })
        }

        fn find_selector<'a>(
            &'a self,
            _selector: &'a UiaSelector,
            _ctx: &'a WindowContext,
            _timeout: Duration,
        ) -> BoxFuture<'a, Result<Option<SelectorMatch>, String>> {
            let found = self.selector_rect.lock().unwrap().clone();
            Box::pin(async move { Ok(found) })
        }

        fn capture_frame<'a>(
            &'a self,
            _ctx: &'a WindowContext,
        ) -> BoxFuture<'a, Result<RgbaImage, String>> {
            let img = self.frame.lock().unwrap().clone();
            Box::pin(async move { Ok(img) })
        }

        fn execute_at<'a>(
            &'a self,
            _action: &'a SavedActionKind,
            point: Option<(i32, i32)>,
            _ctx: &'a WindowContext,
        ) -> BoxFuture<'a, Result<ExecOutcome, String>> {
            if let Some(p) = point {
                self.clicks.lock().unwrap().push(p);
            }
            let verified = self.verify_next.load(Ordering::SeqCst);
            Box::pin(async move {
                Ok(ExecOutcome {
                    verified,
                    target_is_password: false,
                    detail: "executed".into(),
                })
            })
        }
    }

    struct FakeModel {
        calls: AtomicU32,
        proposal: Mutex<Option<ModelProposal>>,
    }

    impl ModelLookup for FakeModel {
        fn locate<'a>(
            &'a self,
            _phrase: &'a str,
            _ctx: &'a WindowContext,
            _frame: Option<&'a RgbaImage>,
        ) -> BoxFuture<'a, Result<Option<ModelProposal>, String>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let p = self.proposal.lock().unwrap().clone();
            Box::pin(async move { Ok(p) })
        }
    }

    fn base_ctx(bounds: Rect) -> WindowContext {
        WindowContext {
            app: "TestApp.exe".into(),
            window_id: "0x100".into(),
            window_class: Some("TestWindow".into()),
            bounds,
            app_version: "1.0".into(),
            dpi: 96,
            theme: UiTheme::Light,
            pointer: Some((bounds.x + 10, bounds.y + 10)),
        }
    }

    #[tokio::test]
    async fn repeated_request_makes_zero_model_calls_and_logs_steps() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiMemoryStore::new(dir.path());
        let resolver = FourTierResolver::new(store.clone());
        let ctx = base_ctx(Rect {
            x: 100,
            y: 100,
            width: 400,
            height: 300,
        });
        let backend = FakeBackend::new(make_frame(400, 300, (350, 260), [20, 120, 220, 255]));
        *backend.selector_rect.lock().unwrap() = Some(SelectorMatch {
            rect: Some(Rect {
                x: 420,
                y: 340,
                width: 60,
                height: 32,
            }),
            protected: false,
        });
        let model = FakeModel {
            calls: AtomicU32::new(0),
            proposal: Mutex::new(Some(ModelProposal {
                action: SavedActionKind::Click {
                    button: "left".into(),
                    count: 1,
                },
                target_point: Some((450, 356)),
                selector: Some(UiaSelector {
                    app: "TestApp".into(),
                    window_class: Some("TestWindow".into()),
                    control_type: "button".into(),
                    name: Some("Save".into()),
                    automation_id: Some("btnSave".into()),
                }),
                is_password: false,
            })),
        };

        let first = resolver
            .resolve_and_execute("click save", &ctx, &backend, &model)
            .await
            .unwrap();
        assert_eq!(first.record.step, ResolutionStep::Model);
        assert_eq!(first.record.model_calls, 1);
        assert!(first.saved);

        let second = resolver
            .resolve_and_execute("click save", &ctx, &backend, &model)
            .await
            .unwrap();
        assert_eq!(second.record.step, ResolutionStep::UiaSelector);
        assert_eq!(second.record.model_calls, 0);
        assert_eq!(model.calls.load(Ordering::SeqCst), 1);

        let log = store.read_resolutions().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].step, ResolutionStep::Model);
        assert_eq!(log[0].model_calls, 1);
        assert_eq!(log[1].step, ResolutionStep::UiaSelector);
        assert_eq!(log[1].model_calls, 0);
    }

    #[tokio::test]
    async fn saved_position_and_selector_survive_window_move_and_resize() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiMemoryStore::new(dir.path());
        let resolver = FourTierResolver::new(store.clone());

        // Learn a relative-position-only target near bottom-right corner of a 400x300 window at (100,100).
        let ctx1 = base_ctx(Rect {
            x: 100,
            y: 100,
            width: 400,
            height: 300,
        });
        let backend = FakeBackend::new(make_frame(400, 300, (350, 260), [30, 180, 90, 255]));
        let model = FakeModel {
            calls: AtomicU32::new(0),
            proposal: Mutex::new(Some(ModelProposal {
                action: SavedActionKind::Click {
                    button: "left".into(),
                    count: 1,
                },
                target_point: Some((450, 360)), // (-50, -40) from BottomRight
                selector: None,
                is_password: false,
            })),
        };
        let learned = resolver
            .resolve_and_execute("press submit", &ctx1, &backend, &model)
            .await
            .unwrap();
        assert_eq!(learned.record.step, ResolutionStep::Model);
        assert!(learned.saved);

        // Move AND resize window to (320, 180) with size 600x450; same button stays (-50, -40) from BottomRight.
        let ctx2 = base_ctx(Rect {
            x: 320,
            y: 180,
            width: 600,
            height: 450,
        });
        *backend.frame.lock().unwrap() = make_frame(600, 450, (550, 410), [30, 180, 90, 255]);
        let hit = resolver
            .resolve_and_execute("press submit", &ctx2, &backend, &model)
            .await
            .unwrap();
        assert_eq!(hit.record.step, ResolutionStep::SavedPosition);
        assert_eq!(hit.record.model_calls, 0);
        assert_eq!(model.calls.load(Ordering::SeqCst), 1);
        assert_eq!(*backend.clicks.lock().unwrap().last().unwrap(), (870, 590));
    }

    #[tokio::test]
    async fn stale_position_is_discarded_without_clicking_wrong_spot_and_refound() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiMemoryStore::new(dir.path());
        let resolver = FourTierResolver::new(store);
        let ctx = base_ctx(Rect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        });
        let backend = FakeBackend::new(make_frame(400, 300, (350, 260), [250, 40, 40, 255]));
        let model = FakeModel {
            calls: AtomicU32::new(0),
            proposal: Mutex::new(Some(ModelProposal {
                action: SavedActionKind::Click {
                    button: "left".into(),
                    count: 1,
                },
                target_point: Some((350, 260)),
                selector: None,
                is_password: false,
            })),
        };
        resolver
            .resolve_and_execute("press buy", &ctx, &backend, &model)
            .await
            .unwrap();
        backend.clicks.lock().unwrap().clear();

        // Replace frame so old spot no longer matches, and button moved to (80, 60).
        *backend.frame.lock().unwrap() = make_frame(400, 300, (80, 60), [10, 10, 220, 255]);
        *model.proposal.lock().unwrap() = Some(ModelProposal {
            action: SavedActionKind::Click {
                button: "left".into(),
                count: 1,
            },
            target_point: Some((80, 60)),
            selector: None,
            is_password: false,
        });

        let recovered = resolver
            .resolve_and_execute("press buy", &ctx, &backend, &model)
            .await
            .unwrap();
        assert_eq!(recovered.record.step, ResolutionStep::Model);
        assert!(recovered.record.discarded_stale);
        assert_eq!(recovered.record.model_calls, 1);
        // Crucial: must NOT have clicked the stale (350, 260) spot!
        assert_eq!(*backend.clicks.lock().unwrap(), vec![(80, 60)]);
    }

    #[tokio::test]
    async fn password_fields_are_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiMemoryStore::new(dir.path());
        let resolver = FourTierResolver::new(store.clone());
        let ctx = base_ctx(Rect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        });
        let backend = FakeBackend::new(make_frame(400, 300, (200, 150), [255, 255, 255, 255]));
        let model = FakeModel {
            calls: AtomicU32::new(0),
            proposal: Mutex::new(Some(ModelProposal {
                action: SavedActionKind::Type {
                    text: "super-secret".into(),
                },
                target_point: Some((200, 150)),
                selector: Some(UiaSelector {
                    app: "TestApp".into(),
                    window_class: None,
                    control_type: "password".into(),
                    name: Some("Password".into()),
                    automation_id: Some("passwordInput".into()),
                }),
                is_password: true,
            })),
        };
        let res = resolver
            .resolve_and_execute("enter password", &ctx, &backend, &model)
            .await
            .unwrap();
        assert!(!res.saved);
        assert!(store.find("enter password", "TestApp").unwrap().is_none());
        assert_eq!(
            store
                .upsert(
                    "enter secret",
                    "TestApp",
                    SavedActionKind::Type { text: "x".into() },
                    None,
                    None,
                    true,
                )
                .unwrap_err()
                .to_string(),
            MemoryError::PasswordFieldRefused.to_string()
        );
    }

    #[test]
    fn memory_file_migrates_v0_and_rejects_future_versions() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiMemoryStore::new(dir.path());
        std::fs::write(
            store.memory_path(),
            r#"{"entries":[{"id":"1","phrase":"open mail","app":"edge","action":{"open":{"target":"https://example.com"}}}]}"#,
        )
        .unwrap();
        let migrated = store.load().unwrap();
        assert_eq!(migrated.format_version, FORMAT_VERSION);
        assert_eq!(migrated.entries.len(), 1);
        assert!(migrated.entries[0].verified);

        std::fs::write(
            store.memory_path(),
            format!(
                r#"{{"format_version":{},"entries":[]}}"#,
                FORMAT_VERSION + 99
            ),
        )
        .unwrap();
        assert!(matches!(
            store.load(),
            Err(MemoryError::UnsupportedVersion { .. })
        ));
    }

    #[tokio::test]
    async fn direct_instant_commands_use_zero_model_calls() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiMemoryStore::new(dir.path());
        let resolver = FourTierResolver::new(store);
        let ctx = base_ctx(Rect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        });
        let backend = FakeBackend::new(make_frame(800, 600, (100, 100), [0, 0, 0, 255]));
        let model = FakeModel {
            calls: AtomicU32::new(0),
            proposal: Mutex::new(None),
        };
        for cmd in [
            "minimize this",
            "scroll down 2",
            "next tab",
            "zoom in",
            "close",
        ] {
            let res = resolver
                .resolve_and_execute(cmd, &ctx, &backend, &model)
                .await
                .unwrap();
            assert_eq!(res.record.step, ResolutionStep::Direct, "{cmd}");
            assert_eq!(res.record.model_calls, 0, "{cmd}");
        }
        assert_eq!(model.calls.load(Ordering::SeqCst), 0);
    }
}
