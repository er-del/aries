//! Offline local STT verification: feeds a recorded 16 kHz mono WAV through the real
//! `aries::models::speech::build` path (`local-stt` / `sherpa-onnx`) with port 8080 closed
//! and zero network access.

use std::time::Duration;

use aries::{
    audio::VoiceSessionState,
    models::{
        Ctx, ProfileConfig, SpeechEvent,
        speech::{self, local_sherpa::LocalSherpaSpeech},
    },
    ui::stt_models::{SttInstallState, find_spec},
};
use futures::{StreamExt, stream};
use tokio::time::Instant;

fn make_ctx() -> Ctx {
    Ctx {
        budget: None,
        memory: Default::default(),
        execution_mode: Default::default(),
        command_origin: None,
        session_id: "local-stt-offline-test".into(),
        generation_id: 1,
        deadline: Instant::now() + Duration::from_secs(30),
        cancellation_token: Default::default(),
    }
}

/// Generate a deterministic 1-second 16 kHz mono PCM test waveform.
fn synthetic_16k_wav_pcm() -> Vec<i16> {
    (0..16_000)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            let env = if (0.1..0.8).contains(&t) { 1.0 } else { 0.0 };
            (env * (t * 440.0 * std::f32::consts::TAU).sin() * 12_000.0) as i16
        })
        .collect()
}

#[tokio::test]
async fn real_local_stt_builds_and_fails_honestly_without_cloud_fallback_when_pack_missing() {
    let missing_dir = tempfile::tempdir().expect("tempdir");
    let profile: ProfileConfig = toml::from_str(&format!(
        "adapter = \"local-stt\"\nmodel = \"parakeet-tdt-0.6b-v2\"\nendpoint = \"{}\"\n",
        missing_dir.path().display().to_string().replace('\\', "/")
    ))
    .expect("valid profile");

    let speech = LocalSherpaSpeech::new(&profile).expect("must construct without HTTP server");
    let mut events = aries::models::Speech::open(
        &speech,
        make_ctx(),
        stream::iter(vec![synthetic_16k_wav_pcm()]).boxed(),
    );

    let mut saw_error = false;
    while let Some(item) = events.next().await {
        if let Err(err) = item {
            let msg = err.to_string();
            assert!(
                msg.contains("No audio was sent to the cloud"),
                "error must reassure user no cloud fallback occurred: {msg}"
            );
            saw_error = true;
        }
    }
    assert!(saw_error, "incomplete local pack must emit a clear error");
    assert_eq!(
        speech.session_state(),
        VoiceSessionState::Idle,
        "VoiceSessionState must recover to Idle after STT error"
    );
}

#[tokio::test]
async fn real_local_stt_adapter_dispatches_via_speech_build() {
    let missing_dir = tempfile::tempdir().expect("tempdir");
    let profile: ProfileConfig = toml::from_str(&format!(
        "adapter = \"local-stt\"\nmodel = \"parakeet-tdt-0.6b-v2\"\nendpoint = \"{}\"\n",
        missing_dir.path().display().to_string().replace('\\', "/")
    ))
    .expect("valid profile");

    let adapter = speech::build(&profile, None)
        .expect("local-stt adapter must build without external HTTP server or API key");

    let mut events = adapter.open(
        make_ctx(),
        stream::iter(vec![synthetic_16k_wav_pcm()]).boxed(),
    );
    let first = events.next().await.expect("must emit result");
    let err = first.expect_err("missing pack must fail locally, not succeed via cloud");
    assert!(
        err.to_string().contains("No audio was sent to the cloud"),
        "unexpected error: {err}"
    );
}

#[test]
fn single_file_tinyasr_is_never_falsely_marked_installed() {
    let spec = find_spec("tinyasr:en-es-it-pt").expect("tinyasr spec exists");
    let state = aries::ui::stt_models::check_installed(spec);
    assert_ne!(
        state,
        SttInstallState::Ready,
        "single-file TinyASR .tzf.gz cannot run in sherpa-onnx and must not report Installed"
    );
}

#[tokio::test]
async fn real_local_stt_decodes_wav_offline_when_model_pack_present() {
    let Some(model_dir) = std::env::var_os("ARIES_TEST_LOCAL_STT_MODEL_DIR") else {
        // Explicit skip when user hasn't downloaded the ~660 MB Parakeet pack yet.
        return;
    };
    let profile: ProfileConfig = toml::from_str(&format!(
        "adapter = \"local-stt\"\nmodel = \"parakeet-tdt-0.6b-v2\"\nendpoint = \"{}\"\n",
        model_dir.to_string_lossy().replace('\\', "/")
    ))
    .expect("valid profile");

    let adapter = speech::build(&profile, None).expect("build local-stt");
    let mut events = adapter.open(
        make_ctx(),
        stream::iter(vec![synthetic_16k_wav_pcm()]).boxed(),
    );
    while let Some(item) = events.next().await {
        match item {
            Ok(SpeechEvent::Final(_)) | Ok(SpeechEvent::Partial(_)) | Ok(_) => {}
            Err(err) => panic!("offline sherpa-onnx decode failed: {err}"),
        }
    }
}
