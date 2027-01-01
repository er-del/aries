//! Concurrent turn-context gathering helpers for Aries.
//!
//! Adapted pattern from `reference/benson`'s `JarvisOrchestrator.cs`
//! (`Task.WhenAll(triageTask, controlsTask, cdpTask, visualTask)`; see
//! `THIRD_PARTY_NOTICES.md`).
//!
//! Win32 UI Automation in Aries runs out-of-process in a supervised
//! `COINIT_MULTITHREADED` worker (`src/desktop/semantic/uia.rs`), so the
//! parent process holds no COM apartment that could conflict with
//! `spawn_blocking` screen capture. Callers must still preserve Aries's
//! single-authoritative-capture contract:
//! - The visual lane supplies the sole authoritative `Observation` for pixel
//!   grounding.
//! - Any concurrently sampled [`SemanticSnapshot`] must pass
//!   [`semantic_matches_observation`] before being bound to that observation.

use std::time::Duration;

use tokio::time::Instant;

use crate::{
    desktop::{SemanticSnapshot, WindowIdentity},
    surface::SurfaceBindingRef,
};

/// Wall-clock timings for one concurrent turn-preparation pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnPrepTimings {
    pub total: Duration,
    pub triage: Duration,
    pub controls: Duration,
    pub browser: Duration,
    pub visual: Duration,
}

impl TurnPrepTimings {
    /// Sum of individual branch durations as if executed sequentially.
    pub fn sequential_sum(&self) -> Duration {
        self.triage
            .saturating_add(self.controls)
            .saturating_add(self.browser)
            .saturating_add(self.visual)
    }

    /// Wall-clock time saved compared with running every branch sequentially.
    pub fn saved(&self) -> Duration {
        self.sequential_sum().saturating_sub(self.total)
    }
}

/// Typed outputs and wall-clock timings returned by [`prepare_turn`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnPrepOutput<T, C, B, V> {
    pub triage: T,
    pub controls: C,
    pub browser: B,
    pub visual: V,
    pub timings: TurnPrepTimings,
}

async fn timed<F: Future>(future: F) -> (F::Output, Duration) {
    let started = Instant::now();
    let output = future.await;
    (output, started.elapsed())
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Run four independent turn-preparation lanes concurrently on the current task.
///
/// Blocking desktop/GDI work should be wrapped by the caller in
/// `tokio::task::spawn_blocking` so its `JoinHandle` runs on the blocking pool
/// alongside async UIA worker IPC and model triage futures.
pub async fn prepare_turn<T, C, B, V, FT, FC, FB, FV>(
    triage: FT,
    controls: FC,
    browser: FB,
    visual: FV,
) -> TurnPrepOutput<T, C, B, V>
where
    FT: Future<Output = T>,
    FC: Future<Output = C>,
    FB: Future<Output = B>,
    FV: Future<Output = V>,
{
    let started = Instant::now();
    let (
        (triage, triage_elapsed),
        (controls, controls_elapsed),
        (browser, browser_elapsed),
        (visual, visual_elapsed),
    ) = tokio::join!(
        timed(triage),
        timed(controls),
        timed(browser),
        timed(visual)
    );
    let timings = TurnPrepTimings {
        total: started.elapsed(),
        triage: triage_elapsed,
        controls: controls_elapsed,
        browser: browser_elapsed,
        visual: visual_elapsed,
    };
    tracing::debug!(
        target: "aries::control::turn_prep",
        total_ms = millis(timings.total),
        triage_ms = millis(timings.triage),
        controls_ms = millis(timings.controls),
        browser_ms = millis(timings.browser),
        visual_ms = millis(timings.visual),
        saved_ms = millis(timings.saved()),
        "turn_prep_completed"
    );
    TurnPrepOutput {
        triage,
        controls,
        browser,
        visual,
        timings,
    }
}

/// Run visual screenshot capture and UIA/semantic controls concurrently when
/// triage and browser lanes are not needed.
pub async fn prepare_visual_and_controls<V, C, FV, FC>(
    visual: FV,
    controls: FC,
) -> TurnPrepOutput<(), C, (), V>
where
    FV: Future<Output = V>,
    FC: Future<Output = C>,
{
    prepare_turn(
        std::future::ready(()),
        controls,
        std::future::ready(()),
        visual,
    )
    .await
}

/// Verify that a concurrently sampled [`SemanticSnapshot`] matches the
/// authoritative observation's surface binding, topology revision, foreground
/// window identity, and monotonic sampling order (mirroring
/// `Owner::publish_semantic` and `SemanticCoordinator::snapshot`).
pub fn semantic_matches_observation(
    snapshot: &SemanticSnapshot,
    expected_binding: SurfaceBindingRef,
    expected_topology: u64,
    observed_window: Option<&WindowIdentity>,
    previous_sampled_mono_us: Option<u64>,
) -> bool {
    snapshot.binding == expected_binding
        && snapshot.topology_revision == expected_topology
        && observed_window.is_some_and(|window| *window == snapshot.window)
        && previous_sampled_mono_us.is_none_or(|prev| snapshot.sampled_mono_us >= prev)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::sync::Barrier;

    use super::*;

    fn sample_snapshot(
        binding: SurfaceBindingRef,
        topology_revision: u64,
        window: WindowIdentity,
        sampled_mono_us: u64,
    ) -> SemanticSnapshot {
        SemanticSnapshot {
            binding,
            sampled_mono_us,
            topology_revision,
            window,
            nodes: Vec::new(),
            truncated: false,
        }
    }

    #[tokio::test]
    async fn prepare_turn_runs_independent_futures_concurrently() {
        let barrier = Arc::new(Barrier::new(4));
        let b1 = Arc::clone(&barrier);
        let b2 = Arc::clone(&barrier);
        let b3 = Arc::clone(&barrier);
        let b4 = Arc::clone(&barrier);

        let out = tokio::time::timeout(
            Duration::from_secs(2),
            prepare_turn(
                async move {
                    b1.wait().await;
                    "triage"
                },
                async move {
                    b2.wait().await;
                    "controls"
                },
                async move {
                    b3.wait().await;
                    "browser"
                },
                async move {
                    b4.wait().await;
                    "visual"
                },
            ),
        )
        .await
        .expect("all four lanes must overlap without deadlocking");

        assert_eq!(out.triage, "triage");
        assert_eq!(out.controls, "controls");
        assert_eq!(out.browser, "browser");
        assert_eq!(out.visual, "visual");
    }

    #[tokio::test(start_paused = true)]
    async fn prepare_turn_records_timings_and_preserves_outputs() {
        let out = prepare_turn(
            async {
                tokio::time::sleep(Duration::from_millis(15)).await;
                "triage"
            },
            async {
                tokio::time::sleep(Duration::from_millis(40)).await;
                42usize
            },
            async {
                tokio::time::sleep(Duration::from_millis(25)).await;
                Some("https://example.com")
            },
            async {
                tokio::time::sleep(Duration::from_millis(60)).await;
                "frame"
            },
        )
        .await;

        assert_eq!(out.triage, "triage");
        assert_eq!(out.controls, 42);
        assert_eq!(out.browser, Some("https://example.com"));
        assert_eq!(out.visual, "frame");
        assert_eq!(out.timings.triage, Duration::from_millis(15));
        assert_eq!(out.timings.controls, Duration::from_millis(40));
        assert_eq!(out.timings.browser, Duration::from_millis(25));
        assert_eq!(out.timings.visual, Duration::from_millis(60));
        assert_eq!(out.timings.total, Duration::from_millis(60));
        assert_eq!(out.timings.sequential_sum(), Duration::from_millis(140));
        assert_eq!(out.timings.saved(), Duration::from_millis(80));
    }

    #[tokio::test]
    async fn prepare_visual_and_controls_overlaps_both_lanes() {
        let barrier = Arc::new(Barrier::new(2));
        let b_vis = Arc::clone(&barrier);
        let b_ctl = Arc::clone(&barrier);

        let out = tokio::time::timeout(
            Duration::from_secs(2),
            prepare_visual_and_controls(
                async move {
                    b_vis.wait().await;
                    99u64
                },
                async move {
                    b_ctl.wait().await;
                    vec!["ok"]
                },
            ),
        )
        .await
        .expect("visual and controls lanes must overlap");

        assert_eq!(out.visual, 99);
        assert_eq!(out.controls, vec!["ok"]);
    }

    #[test]
    fn semantic_matches_observation_validates_binding_topology_window_and_order() {
        let binding = SurfaceBindingRef {
            surface_id: 7,
            binding_generation: 3,
        };
        let other_binding = SurfaceBindingRef {
            surface_id: 7,
            binding_generation: 4,
        };
        let window = WindowIdentity {
            id: "0x42".into(),
            app: Some("editor.exe".into()),
            process_id: Some(7),
            lifetime: None,
        };
        let other_window = WindowIdentity {
            id: "0x99".into(),
            app: Some("browser.exe".into()),
            process_id: Some(9),
            lifetime: None,
        };
        let snap = sample_snapshot(binding, 5, window.clone(), 1_000);

        assert!(semantic_matches_observation(
            &snap,
            binding,
            5,
            Some(&window),
            None
        ));
        assert!(semantic_matches_observation(
            &snap,
            binding,
            5,
            Some(&window),
            Some(1_000)
        ));
        assert!(semantic_matches_observation(
            &snap,
            binding,
            5,
            Some(&window),
            Some(999)
        ));
        assert!(!semantic_matches_observation(
            &snap,
            other_binding,
            5,
            Some(&window),
            None
        ));
        assert!(!semantic_matches_observation(
            &snap,
            binding,
            6,
            Some(&window),
            None
        ));
        assert!(!semantic_matches_observation(&snap, binding, 5, None, None));
        assert!(!semantic_matches_observation(
            &snap,
            binding,
            5,
            Some(&other_window),
            None
        ));
        assert!(!semantic_matches_observation(
            &snap,
            binding,
            5,
            Some(&window),
            Some(1_001)
        ));
    }
}
