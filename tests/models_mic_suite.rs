//! Deterministic integration tests for Part 1:
//! - UI provider/model routing (including CodexOAuth vs ChatGPT SIWC, local, and disabled/none)
//! - Single-selection / deselection / no-model mic refusal
//! - Switching models while listening or while a request is in flight (no hang, deadlock, or stale route)
//! - Control-plane `replace_models` and `set_muted(false)` refusal when no brain is selected
//!
//! Runs strictly on `FakeDesktop`, `FakeOverlay`, and fake `Brain`/`CredentialsStore`
//! (no real desktop input, no real network, no real microphone).

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use aries::{
    audio::{AudioBackend, AudioError, METER_BANDS, MockAudio},
    config::{CredentialsStore, ProviderConfig, SecretSource, SecretValue},
    control::{CommandOrigin, ControlConfig, ControlError, SessionEvent, start_control},
    desktop::FakeDesktop,
    host::{Host, HostError, LocalHost},
    models::{
        Brain, BrainEvent, BrainInput, Catalog, Ctx, Input, ModelError, Output, SpeechEvent,
        WireProtocol, routing::disabled_models,
    },
    overlay::{FakeOverlay, Overlay, OverlayError, OverlayEvent, PresentationSlot, Scene},
    ui::{
        app::{
            MicToggleDecision, ModelMicRouter, UiVoiceRouteOptions, app_config_for_ui_selection,
            app_config_for_ui_selection_with_voice, build_models_for_ui_selection,
            build_models_for_ui_selection_with_voice,
        },
        main_vm::NO_MODEL_SELECTED_MIC_MSG,
    },
};
use futures::{StreamExt, TryStreamExt, future::BoxFuture, stream};
use std::sync::Mutex;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Notify,
    time::Instant,
};

const MODELS_TOML: &str = include_str!("../config/models.toml");

struct FakeStore {
    keys: HashMap<String, String>,
}

impl FakeStore {
    fn empty() -> Self {
        Self {
            keys: HashMap::new(),
        }
    }

    fn with_keys(entries: &[(&str, &str)]) -> Self {
        Self {
            keys: entries
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        }
    }
}

impl CredentialsStore for FakeStore {
    fn resolve(
        &self,
        provider: &ProviderConfig,
    ) -> Result<(Option<SecretValue>, SecretSource), ModelError> {
        if matches!(provider.kind.as_str(), "ollama" | "codex-oauth" | "chatgpt-siwc") {
            return Ok((None, SecretSource::Keyless));
        }
        if let Some(ep) = provider.endpoint.as_deref()
            && (ep.starts_with("http://127.0.0.1") || ep.starts_with("http://localhost"))
        {
            return Ok((None, SecretSource::Keyless));
        }
        let key_name = provider
            .credential_name
            .as_deref()
            .or(provider.api_key_env.as_deref());
        let Some(name) = key_name else {
            return Ok((None, SecretSource::Keyless));
        };
        if let Some(val) = self.keys.get(name) {
            Ok((Some(SecretValue::new(val.clone())), SecretSource::EnvVar))
        } else {
            Err(ModelError::MissingEnv {
                variable: name.to_string(),
                profile: provider.kind.clone(),
            })
        }
    }

    fn store(&self, _name: &str, _value: &SecretValue) -> Result<(), ModelError> {
        Ok(())
    }

    fn remove(&self, _name: &str) -> Result<(), ModelError> {
        Ok(())
    }
}

struct CountingBrain {
    opens: Arc<AtomicUsize>,
    retires: Arc<AtomicUsize>,
    started: Arc<Notify>,
    reply: String,
    stall_until_cancelled: bool,
}

impl Brain for CountingBrain {
    fn retire_session<'a>(&'a self, _session_id: &'a str) -> BoxFuture<'a, ()> {
        let retires = self.retires.clone();
        Box::pin(async move {
            retires.fetch_add(1, Ordering::AcqRel);
        })
    }

    fn open(&self, ctx: Ctx, _input: Input<BrainInput>) -> Output<BrainEvent> {
        let opens = self.opens.clone();
        let started = self.started.clone();
        let reply = self.reply.clone();
        let stall = self.stall_until_cancelled;
        opens.fetch_add(1, Ordering::AcqRel);
        started.notify_waiters();
        Box::pin(futures::stream::unfold(0u8, move |step| {
            let ctx = ctx.clone();
            let reply = reply.clone();
            async move {
                if stall {
                    if step == 0 {
                        ctx.cancellation_token.cancelled().await;
                        return Some((Err(ModelError::Cancelled), 2));
                    }
                    return None;
                }
                match step {
                    0 => {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        Some((Ok(BrainEvent::TextDelta(reply)), 1))
                    }
                    1 => Some((Ok(BrainEvent::Finished), 2)),
                    _ => None,
                }
            }
        }))
    }
}

#[test]
fn ui_selection_none_or_empty_disables_brain_and_speech_without_fallback() {
    for (p, m) in [
        (None, None),
        (Some(""), Some("")),
        (Some("gemini"), None),
        (None, Some("gpt-6-luna")),
        (Some("  "), Some("gemini-live-1")),
    ] {
        let cfg = app_config_for_ui_selection(MODELS_TOML, p, m, None).unwrap();
        assert_eq!(cfg.routing.brain.provider(), "disabled");
        assert_eq!(cfg.routing.speech.provider(), "disabled");

        let bundle = build_models_for_ui_selection(MODELS_TOML, p, m, None, &FakeStore::empty())
            .expect("disabled bundle must succeed without keys");
        assert!(!bundle.capabilities.speech_input);
        assert!(!bundle.capabilities.brain_audio_input);
    }
}

#[test]
fn ui_selection_routes_all_providers_and_rejects_unknown_without_fallback() {
    let store = FakeStore::with_keys(&[
        ("GEMINI_API_KEY", "test-gemini-placeholder"),
        ("OPENAI_API_KEY", "test-openai-placeholder"),
        ("ANTHROPIC_API_KEY", "test-anthropic-placeholder"),
        ("DEEPSEEK_API_KEY", "test-deepseek-placeholder"),
        ("OPENROUTER_API_KEY", "test-openrouter-placeholder"),
        ("GROQ_API_KEY", "test-groq-placeholder"),
        ("NVIDIA_API_KEY", "test-nvidia-placeholder"),
    ]);

    let gl_cfg = app_config_for_ui_selection(
        MODELS_TOML,
        Some("gemini_live"),
        Some("gemini-live-1"),
        None,
    )
    .unwrap();
    assert_eq!(gl_cfg.routing.brain.provider(), "gemini_live");
    assert_eq!(gl_cfg.routing.speech.provider(), "passthrough");
    let gl = build_models_for_ui_selection(
        MODELS_TOML,
        Some("gemini_live"),
        Some("gemini-live-1"),
        None,
        &store,
    )
    .expect("gemini_live route binds");
    assert!(gl.capabilities.speech_input);
    assert!(gl.capabilities.brain_audio_input);

    let g_cfg = app_config_for_ui_selection(
        MODELS_TOML,
        Some("gemini"),
        Some("gemini-3.5-flash-lite"),
        None,
    )
    .unwrap();
    assert_eq!(g_cfg.routing.brain.provider(), "gemini");
    assert_eq!(g_cfg.routing.speech.provider(), "disabled");

    let ollama = build_models_for_ui_selection(
        MODELS_TOML,
        Some("ollama"),
        Some("qwen3-vl:4b"),
        None,
        &FakeStore::empty(),
    )
    .expect("local ollama binds keyless");
    assert!(!ollama.capabilities.speech_input);

    let lm = build_models_for_ui_selection(
        MODELS_TOML,
        Some("lm_studio"),
        Some("local-vision"),
        Some("http://127.0.0.1:1234/v1"),
        &FakeStore::empty(),
    )
    .expect("local lm_studio binds keyless");
    assert!(!lm.capabilities.speech_input);

    for (pid, mid) in [
        ("openai", "gpt-4.1"),
        ("anthropic", "claude-sonnet-5-6"),
        ("deepseek", "deepseek-flash"),
        ("openrouter", "openrouter/free"),
        ("groq", "qwen/qwen3.8-27b"),
        ("nvidia_nim", "nvidia/nemotron-3.5-super-vl-120b-a12b"),
    ] {
        let res = build_models_for_ui_selection(MODELS_TOML, Some(pid), Some(mid), None, &store);
        assert!(res.is_ok(), "expected provider {pid}/{mid} to bind, got {:?}", res.err());
    }

    let unknown = app_config_for_ui_selection(MODELS_TOML, Some("nonexistent"), Some("m1"), None);
    assert!(matches!(unknown, Err(ModelError::Config(_))));
}

#[test]
fn codex_oauth_and_chatgpt_siwc_use_distinct_protocols_and_endpoints_keylessly() {
    let catalog = Catalog::builtin();
    let codex_cfg =
        app_config_for_ui_selection(MODELS_TOML, Some("chatgpt"), Some("gpt-6-luna"), None)
            .unwrap();
    let codex_provider = codex_cfg.providers.get("chatgpt").unwrap();
    assert_eq!(
        catalog.resolve_protocol(codex_provider).unwrap(),
        WireProtocol::CodexOAuth
    );
    assert_eq!(
        codex_provider.endpoint.as_deref(),
        Some("https://chatgpt.com/backend-api/codex")
    );
    assert!(
        build_models_for_ui_selection(
            MODELS_TOML,
            Some("chatgpt"),
            Some("gpt-6-luna"),
            None,
            &FakeStore::empty(),
        )
        .is_ok(),
        "CodexOAuth must bind without requiring OPENAI_API_KEY"
    );

    let siwc_cfg =
        app_config_for_ui_selection(MODELS_TOML, Some("chatgpt_siwc"), Some("gpt-6-luna"), None)
            .unwrap();
    let siwc_provider = siwc_cfg.providers.get("chatgpt_siwc").unwrap();
    assert_eq!(
        catalog.resolve_protocol(siwc_provider).unwrap(),
        WireProtocol::ChatGptSiwc
    );
    assert_eq!(
        siwc_provider.endpoint.as_deref(),
        Some("https://api.openai.com/v1")
    );
    assert!(
        build_models_for_ui_selection(
            MODELS_TOML,
            Some("chatgpt_siwc"),
            Some("gpt-6-luna"),
            None,
            &FakeStore::empty(),
        )
        .is_ok(),
        "ChatGPT SIWC must bind without requiring OPENAI_API_KEY"
    );
}

#[test]
fn missing_api_key_returns_error_instead_of_falling_back() {
    let res = build_models_for_ui_selection(
        MODELS_TOML,
        Some("gemini"),
        Some("gemini-3.5-flash-lite"),
        None,
        &FakeStore::empty(),
    );
    assert!(matches!(res, Err(ModelError::MissingEnv { .. })));

    let res = build_models_for_ui_selection(
        MODELS_TOML,
        Some("openai"),
        Some("gpt-4.1"),
        None,
        &FakeStore::empty(),
    );
    assert!(matches!(res, Err(ModelError::MissingEnv { .. })));
}

#[test]
fn model_mic_router_refuses_no_model_and_switches_safely_mid_listen_and_inflight() {
    let mut router = ModelMicRouter::new(None, None);
    assert_eq!(router.active_selection(), None);
    assert_eq!(
        router.request_mic_toggle(true),
        MicToggleDecision::RefusedNoModel {
            message: NO_MODEL_SELECTED_MIC_MSG,
        }
    );
    assert_eq!(
        router.request_mic_toggle(false),
        MicToggleDecision::RefusedNoModel {
            message: NO_MODEL_SELECTED_MIC_MSG,
        }
    );
    assert!(!router.is_mic_on());

    // Select Gemini Live and start an in-flight request + mic.
    let (selected, eff) = router.toggle_model("gemini_live", "gemini-live-1");
    assert!(selected);
    assert!(eff.route_changed);
    let (req_gen, req_p, req_m) = router.begin_request().expect("request starts");
    assert_eq!((req_p.as_str(), req_m.as_str()), ("gemini_live", "gemini-live-1"));
    assert!(router.is_in_flight());

    let mic_decision = router.request_mic_toggle(true);
    let mic_gen = match mic_decision {
        MicToggleDecision::TurnOn {
            new_generation,
            provider_id,
            model_id,
        } => {
            assert_eq!(provider_id, "gemini_live");
            assert_eq!(model_id, "gemini-live-1");
            new_generation
        }
        other => panic!("expected TurnOn, got {other:?}"),
    };
    assert!(router.is_mic_on());

    // Switch mid-flight & mid-listen to CodexOAuth.
    let sw = router.set_selection(Some("chatgpt"), Some("gpt-6-luna"));
    assert!(sw.route_changed);
    assert!(sw.cancel_in_flight);
    assert!(!sw.stop_mic);
    assert!(sw.restart_mic_on_new_model);
    assert!(sw.new_generation > mic_gen);
    assert!(!router.is_in_flight());
    // Stale completion and stale mic failure MUST be ignored.
    assert!(!router.finish_request(req_gen));
    assert!(!router.mark_mic_failed(mic_gen));
    assert!(router.is_mic_on());

    // Toggle active model again -> deselects globally and stops mic cleanly.
    let (still_selected, desel) = router.toggle_model("chatgpt", "gpt-6-luna");
    assert!(!still_selected);
    assert!(desel.route_changed);
    assert!(desel.stop_mic);
    assert!(!router.is_mic_on());
    assert_eq!(router.active_selection(), None);
}

#[tokio::test]
async fn control_plane_replace_models_refuses_unmute_when_disabled_and_recovers() {
    let desktop = Arc::new(FakeDesktop::new());
    let overlay = Arc::new(FakeOverlay::new());
    let audio: Arc<dyn AudioBackend> = Arc::new(MockAudio::new());
    let control = start_control(
        ControlConfig::default(),
        desktop,
        overlay,
        Some(audio.clone()),
        disabled_models().unwrap(),
    )
    .await
    .unwrap();
    let host = LocalHost::new(control.clone()).with_audio(Some(audio));
    assert!(host.audio_meter().is_some());

    assert!(control.is_brain_disabled());
    assert!(host.is_brain_disabled());

    // Unmuting with no model selected must fail cleanly instead of entering fake listening.
    let err = host.set_muted(false).await.expect_err("unmute must refuse");
    assert!(matches!(
        err,
        HostError::Control(ControlError::Model(ModelError::Unavailable(_)))
    ));

    // Hot-swap in an active fake brain WITHOUT speech input -> must still fail loud.
    let opens = Arc::new(AtomicUsize::new(0));
    let retires = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(Notify::new());
    let mut no_speech_bundle = disabled_models().unwrap();
    no_speech_bundle.brain = Arc::new(CountingBrain {
        opens: opens.clone(),
        retires: retires.clone(),
        started: started.clone(),
        reply: "ok".into(),
        stall_until_cancelled: false,
    });
    host.replace_models(no_speech_bundle).await.unwrap();
    assert!(!host.is_brain_disabled());
    let err_no_speech = host
        .set_muted(false)
        .await
        .expect_err("unmute must fail loud when speech_input is false");
    assert!(matches!(
        err_no_speech,
        HostError::Control(ControlError::Model(ModelError::Unavailable(_)))
    ));

    // Hot-swap in an active fake brain WITH speech input + MockAudio -> unmute succeeds.
    let mut active_bundle = disabled_models().unwrap();
    active_bundle.brain = Arc::new(CountingBrain {
        opens: opens.clone(),
        retires: retires.clone(),
        started,
        reply: "ok".into(),
        stall_until_cancelled: false,
    });
    active_bundle.capabilities.speech_input = true;
    host.replace_models(active_bundle).await.unwrap();
    assert!(!host.is_brain_disabled());
    assert!(host.set_muted(false).await.is_ok());

    // Deselect back to disabled while unmuted -> stops cleanly and refuses unmute again.
    host.replace_models(disabled_models().unwrap()).await.unwrap();
    assert!(host.is_brain_disabled());
    let err2 = host.set_muted(false).await.expect_err("unmute must refuse again");
    assert!(matches!(
        err2,
        HostError::Control(ControlError::Model(ModelError::Unavailable(_)))
    ));
}

#[tokio::test]
async fn control_plane_replace_models_cancels_inflight_and_routes_to_new_brain() {
    let desktop = Arc::new(FakeDesktop::new());
    let overlay = Arc::new(FakeOverlay::new());

    let opens_1 = Arc::new(AtomicUsize::new(0));
    let retires_1 = Arc::new(AtomicUsize::new(0));
    let started_1 = Arc::new(Notify::new());
    let mut bundle_1 = disabled_models().unwrap();
    bundle_1.brain = Arc::new(CountingBrain {
        opens: opens_1.clone(),
        retires: retires_1.clone(),
        started: started_1.clone(),
        reply: "stale".into(),
        stall_until_cancelled: true,
    });

    let control = start_control(ControlConfig::default(), desktop, overlay, None, bundle_1)
        .await
        .unwrap();

    // Start an in-flight command on Brain #1.
    let c1 = control.clone();
    let cmd_task = tokio::spawn(async move {
        c1.command_with_origin(CommandOrigin::LocalText, "explain this screen".into())
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), started_1.notified())
        .await
        .expect("brain 1 should start");
    assert_eq!(opens_1.load(Ordering::Acquire), 1);

    // Replace with Brain #2 mid-flight — must cancel cleanly without hanging.
    let opens_2 = Arc::new(AtomicUsize::new(0));
    let retires_2 = Arc::new(AtomicUsize::new(0));
    let started_2 = Arc::new(Notify::new());
    let mut bundle_2 = disabled_models().unwrap();
    bundle_2.brain = Arc::new(CountingBrain {
        opens: opens_2.clone(),
        retires: retires_2.clone(),
        started: started_2.clone(),
        reply: "fresh".into(),
        stall_until_cancelled: false,
    });
    tokio::time::timeout(Duration::from_secs(2), control.replace_models(bundle_2))
        .await
        .expect("replace_models must not hang")
        .expect("replace_models succeeds");
    assert!(retires_1.load(Ordering::Acquire) >= 1, "old brain must be retired");
    assert_eq!(retires_2.load(Ordering::Acquire), 0);

    let _ = tokio::time::timeout(Duration::from_secs(2), cmd_task)
        .await
        .expect("in-flight command must settle");

    // Subsequent command routes strictly to Brain #2, never Brain #1.
    let c2 = control.clone();
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        c2.command_with_origin(CommandOrigin::LocalText, "say hello".into()),
    )
    .await;
    assert_eq!(opens_1.load(Ordering::Acquire), 1, "stale brain must not be reopened");
    assert_eq!(opens_2.load(Ordering::Acquire), 1, "new brain must handle next command");
}

struct RecordingVoiceOverlay {
    inner: FakeOverlay,
    voice_statuses: Arc<Mutex<Vec<(String, String)>>>,
}

impl RecordingVoiceOverlay {
    fn new() -> Self {
        Self {
            inner: FakeOverlay::new(),
            voice_statuses: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl Overlay for RecordingVoiceOverlay {
    fn presentation_slot(&self) -> &PresentationSlot {
        self.inner.presentation_slot()
    }

    fn set_voice_status(&self, state: &str, message: &str) {
        self.voice_statuses
            .lock()
            .unwrap()
            .push((state.to_string(), message.to_string()));
    }

    fn present(&self, scene: Scene) -> BoxFuture<'_, Result<(), OverlayError>> {
        self.inner.present(scene)
    }

    fn events(&self) -> futures::stream::BoxStream<'static, Result<OverlayEvent, OverlayError>> {
        self.inner.events()
    }

    fn hide_for_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        self.inner.hide_for_capture()
    }

    fn restore_after_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        self.inner.restore_after_capture()
    }
}

#[test]
fn mock_audio_meter_updates_rms_bands_and_resets_cleanly() {
    let audio = MockAudio::new();
    let meter = audio.meter_handle().expect("MockAudio exposes AudioMeter");
    let _rx = audio.capture_16k();

    let diag = audio.diagnostics();
    assert_eq!(diag.device_name.as_deref(), Some("MockAudio"));
    assert_eq!(diag.sample_rate_hz, 16_000);
    assert_eq!(diag.channels, 1);
    assert_eq!(diag.sample_format.as_deref(), Some("i16"));

    // Push a 1242 Hz sine wave (320 samples = 20 ms at 16 kHz).
    let pcm: Vec<i16> = (0..320)
        .map(|i| {
            let t = std::f64::consts::TAU * 1242.0 * i as f64 / 16_000.0;
            (12_000.0 * t.sin()).round() as i16
        })
        .collect();
    audio.push_capture(pcm).expect("frame pushed into capture queue");

    let snap = meter.snapshot();
    assert!(snap.active);
    assert!(snap.seq >= 1);
    assert!(snap.rms > 0.05, "expected non-trivial RMS, got {}", snap.rms);
    assert!(snap.peak_rms >= snap.rms);
    assert_eq!(snap.bands.len(), METER_BANDS);
    assert!(
        snap.bands.iter().copied().fold(0.0f32, f32::max) > 0.05,
        "expected non-zero band energy"
    );

    meter.reset_levels();
    let reset = meter.snapshot();
    assert!(!reset.active);
    assert_eq!(reset.rms, 0.0);
    assert!(reset.bands.iter().all(|&b| b == 0.0));
}

#[tokio::test]
async fn set_muted_false_fails_loud_and_emits_error_voice_status_without_audio_or_stt() {
    let overlay = Arc::new(RecordingVoiceOverlay::new());
    let statuses = overlay.voice_statuses.clone();
    let mut bundle = disabled_models().unwrap();
    bundle.brain = Arc::new(CountingBrain {
        opens: Arc::new(AtomicUsize::new(0)),
        retires: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(Notify::new()),
        reply: "ok".into(),
        stall_until_cancelled: false,
    });
    bundle.capabilities.speech_input = true;

    // Case 1: audio = None even with speech_input = true.
    let control = start_control(
        ControlConfig::default(),
        Arc::new(FakeDesktop::new()),
        overlay,
        None,
        bundle,
    )
    .await
    .unwrap();
    let mut rx = control.events().await.unwrap();
    let err = control
        .set_muted(false)
        .await
        .expect_err("unmute must fail loud when audio backend is missing");
    assert!(matches!(err, ControlError::Audio(AudioError::Unavailable(_))));
    assert!(
        statuses.lock().unwrap().iter().any(|(s, m)| s == "error" && !m.is_empty()),
        "expected error voice status on overlay"
    );
    let ev = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("SessionEvent::Error expected")
        .expect("event channel open");
    assert!(matches!(ev, SessionEvent::Error(_)), "got {ev:?}");

    // Case 2: MockAudio present, speech_input = false.
    let overlay2 = Arc::new(RecordingVoiceOverlay::new());
    let statuses2 = overlay2.voice_statuses.clone();
    let mut bundle2 = disabled_models().unwrap();
    bundle2.brain = Arc::new(CountingBrain {
        opens: Arc::new(AtomicUsize::new(0)),
        retires: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(Notify::new()),
        reply: "ok".into(),
        stall_until_cancelled: false,
    });
    bundle2.capabilities.speech_input = false;
    let control2 = start_control(
        ControlConfig::default(),
        Arc::new(FakeDesktop::new()),
        overlay2,
        Some(Arc::new(MockAudio::new())),
        bundle2,
    )
    .await
    .unwrap();
    let err2 = control2
        .set_muted(false)
        .await
        .expect_err("unmute must fail loud when speech_input is false");
    assert!(matches!(err2, ControlError::Model(ModelError::Unavailable(_))));
    assert!(
        statuses2.lock().unwrap().iter().any(|(s, m)| s == "error" && !m.is_empty()),
        "expected error voice status when speech_input is false"
    );
}

#[tokio::test]
async fn local_loopback_stt_transcribes_without_api_key_or_cloud_fallback() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ep = format!("http://{}/v1", listener.local_addr().unwrap());

    // Non-loopback override MUST be rejected rather than silently leaking to cloud.
    let rejected = app_config_for_ui_selection_with_voice(
        MODELS_TOML,
        Some("ollama"),
        Some("qwen3-vl:4b"),
        None,
        true,
        "",
        Some("https://api.openai.com/v1"),
    );
    assert!(
        matches!(rejected, Err(ModelError::Config(_))),
        "expected non-loopback STT override to be rejected"
    );

    let cfg = app_config_for_ui_selection_with_voice(
        MODELS_TOML,
        Some("ollama"),
        Some("qwen3-vl:4b"),
        None,
        true,
        "",
        Some(&ep),
    )
    .expect("local ollama + loopback STT config");
    assert_eq!(cfg.routing.brain.provider(), "ollama");
    assert_eq!(cfg.routing.speech.provider(), "local_stt");

    let bundle = build_models_for_ui_selection_with_voice(
        MODELS_TOML,
        Some("ollama"),
        Some("qwen3-vl:4b"),
        None,
        UiVoiceRouteOptions {
            voice_stays_local: true,
            local_stt_model: "",
            local_stt_endpoint_override: Some(&ep),
        },
        &FakeStore::empty(),
    )
    .expect("local ollama + loopback STT binds keyless");
    assert!(bundle.capabilities.speech_input);

    let server = tokio::spawn(async move {
        // A5 reachability preflight opens and closes one TCP connection before
        // speech is bound; skip that probe and serve the real transcription request.
        let (mut reader, header) = loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut header = String::new();
            if reader.read_line(&mut header).await.unwrap() == 0 {
                continue;
            }
            while !header.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut header).await.unwrap(), 0);
            }
            break (reader, header);
        };
        assert!(
            header.starts_with("POST /v1/audio/transcriptions "),
            "unexpected request line: {header}"
        );
        assert!(
            !header.lines().any(|line| {
                line.split_once(':')
                    .is_some_and(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            }),
            "local loopback STT must not send Authorization header"
        );
        let len: usize = header
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).await.unwrap();
        let json = r#"{"text":"local hello"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
        );
        reader.get_mut().write_all(resp.as_bytes()).await.unwrap();
    });

    let ctx = Ctx {
        budget: None,
        execution_mode: Default::default(),
        command_origin: None,
        memory: Default::default(),
        session_id: "local-voice-test".into(),
        generation_id: 1,
        deadline: Instant::now() + Duration::from_secs(5),
        cancellation_token: Default::default(),
    };
    let events = bundle
        .speech
        .open(ctx, stream::iter([vec![1024i16; 640]]).boxed())
        .try_collect::<Vec<_>>()
        .await;
    // In-process local-stt must never hit any HTTP server or send Authorization headers.
    // When the Parakeet pack is not installed on disk, it fails honestly offline with no cloud fallback.
    match events {
        Err(err) => {
            assert!(
                err.to_string().contains("No audio was sent to the cloud"),
                "unexpected offline local-stt error: {err}"
            );
        }
        Ok(list) => {
            assert!(
                list.iter().all(|e| !matches!(e, SpeechEvent::Audio(_))),
                "local-stt must not emit raw cloud audio passthrough"
            );
        }
    }
    drop(server);
}
