//! In-process local speech-to-text powered by the official `k2-fsa` `sherpa-onnx` crate.
//!
//! Zero external HTTP server, zero Python runtime, zero network traffic, zero cloud fallback.
//! Drives [`crate::audio::VoiceSessionMachine`] through `Idle -> Listening -> Transcribing -> Idle`
//! with redacted stage logging and guaranteed recovery to `Idle` on every error or cancellation.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use futures::{StreamExt, stream};

use crate::{
    audio::{VoiceSessionEvent, VoiceSessionMachine, VoiceStage, log_voice_stage},
    models::{Ctx, Input, ModelError, Output, Pcm, ProfileConfig, Speech, SpeechEvent},
};

pub const MODEL_FILES: &[&str] = &[
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];

/// Expected sample rate for `sherpa-onnx` NeMo Parakeet TDT models.
pub const SAMPLE_RATE_HZ: i32 = 16_000;

/// Resolve the on-disk directory containing the 4 required `sherpa-onnx` transducer files.
pub fn resolve_model_dir(model_id: &str) -> Result<PathBuf, String> {
    if let Ok(override_dir) = std::env::var("ARIES_LOCAL_STT_MODEL_DIR") {
        let p = PathBuf::from(override_dir.trim());
        if !p.as_os_str().is_empty() {
            return Ok(p);
        }
    }
    let slug = match model_id.trim() {
        "parakeet:v2" | "parakeet-tdt-0.6b-v2" | "parakeet-v2" => "parakeet-v2",
        "parakeet:v3" | "parakeet-tdt-0.6b-v3" | "parakeet-v3" | "" => "parakeet-v3",
        other => other,
    };
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    Ok(base.join("Aries").join("models").join("stt").join(slug))
}

/// Ensure all 4 required files exist and are non-empty inside `dir`.
pub fn check_pack_files_present(dir: &Path) -> Result<(), String> {
    for name in MODEL_FILES {
        let path = dir.join(name);
        let meta = std::fs::metadata(&path).map_err(|_| {
            format!(
                "Local STT model pack incomplete: missing {} in {}. No audio was sent to the cloud.",
                name,
                dir.display()
            )
        })?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(format!(
                "Local STT model file {} is empty or invalid in {}. No audio was sent to the cloud.",
                name,
                dir.display()
            ));
        }
    }
    Ok(())
}

fn create_recognizer(dir: &Path) -> Result<sherpa_onnx::OfflineRecognizer, String> {
    check_pack_files_present(dir)?;
    let mut config = sherpa_onnx::OfflineRecognizerConfig::default();
    config.model_config.transducer = sherpa_onnx::OfflineTransducerModelConfig {
        encoder: Some(dir.join("encoder.int8.onnx").to_string_lossy().into_owned()),
        decoder: Some(dir.join("decoder.int8.onnx").to_string_lossy().into_owned()),
        joiner: Some(dir.join("joiner.int8.onnx").to_string_lossy().into_owned()),
    };
    config.model_config.tokens = Some(dir.join("tokens.txt").to_string_lossy().into_owned());
    config.model_config.model_type = Some("nemo_transducer".to_owned());
    config.model_config.provider = Some("cpu".to_owned());
    config.model_config.num_threads = 2;
    config.model_config.debug = false;

    sherpa_onnx::OfflineRecognizer::create(&config).ok_or_else(|| {
        format!(
            "Failed to load local sherpa-onnx model from {}. No audio was sent to the cloud.",
            dir.display()
        )
    })
}

/// Transcribe mono 16 kHz signed PCM samples entirely in-process (zero network).
pub fn transcribe_pcm_in_process(dir: &Path, pcm: &[i16]) -> Result<String, String> {
    let recognizer = create_recognizer(dir)?;
    let samples: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32_768.0).collect();
    let stream = recognizer.create_stream();
    stream.accept_waveform(SAMPLE_RATE_HZ, &samples);
    recognizer.decode(&stream);
    let result = stream
        .get_result()
        .ok_or_else(|| "sherpa-onnx produced no transcription result".to_owned())?;
    Ok(result.text.trim().to_owned())
}

/// Smoke-test a downloaded model pack by loading it in-process with `sherpa-onnx`
/// and running a short 16 kHz decode. Must succeed before UI shows "Installed".
pub fn smoke_test_model_pack(dir: &Path) -> Result<String, String> {
    let probe: Vec<i16> = vec![0; SAMPLE_RATE_HZ as usize / 2]; // 0.5 s silence probe
    transcribe_pcm_in_process(dir, &probe)
}

/// In-process `sherpa-onnx` implementation of [`Speech`].
/// Never falls back to any cloud STT endpoint.
pub struct LocalSherpaSpeech {
    model_id: String,
    model_dir: PathBuf,
    session: Arc<Mutex<VoiceSessionMachine>>,
}

impl LocalSherpaSpeech {
    pub fn new(profile: &ProfileConfig) -> Result<Self, ModelError> {
        let model_id = profile
            .model_id()
            .unwrap_or_else(|| "parakeet-tdt-0.6b-v2".into());
        let model_dir = profile
            .endpoint
            .as_deref()
            .filter(|e| {
                !e.trim().is_empty() && !e.starts_with("http") && !e.starts_with("local://")
            })
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                resolve_model_dir(&model_id)
                    .unwrap_or_else(|_| PathBuf::from("models/stt/parakeet-v2"))
            });
        Ok(Self {
            model_id,
            model_dir,
            session: Arc::new(Mutex::new(VoiceSessionMachine::default())),
        })
    }

    pub fn session_state(&self) -> crate::audio::VoiceSessionState {
        self.session.lock().unwrap().state()
    }
}

impl Speech for LocalSherpaSpeech {
    fn open(&self, ctx: Ctx, mut pcm: Input<Pcm>) -> Output<SpeechEvent> {
        let model_dir = self.model_dir.clone();
        let model_id = self.model_id.clone();
        let session = Arc::clone(&self.session);
        let cancel = ctx.cancellation_token.clone();

        {
            let mut sm = session.lock().unwrap();
            let _ = sm.handle(VoiceSessionEvent::StartListening);
            log_voice_stage(
                VoiceStage::Mic,
                sm.state(),
                &format!("local_sherpa open model={model_id}"),
            );
        }

        let work = async move {
            let mut audio_buf: Vec<i16> = Vec::new();
            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        let mut sm = session.lock().unwrap();
                        let _ = sm.handle(VoiceSessionEvent::Cancel);
                        return vec![Err(ModelError::Cancelled)];
                    }
                    chunk = pcm.next() => {
                        match chunk {
                            Some(samples) => audio_buf.extend_from_slice(&samples),
                            None => break,
                        }
                    }
                }
            }

            {
                let mut sm = session.lock().unwrap();
                let _ = sm.handle(VoiceSessionEvent::SpeechEnded);
                log_voice_stage(
                    VoiceStage::Stt,
                    sm.state(),
                    &format!(
                        "transcribing {} samples from {}",
                        audio_buf.len(),
                        model_dir.display()
                    ),
                );
            }

            if audio_buf.is_empty() {
                let mut sm = session.lock().unwrap();
                let _ = sm.handle(VoiceSessionEvent::Cancel);
                return Vec::new();
            }

            let decoded = tokio::task::spawn_blocking(move || {
                transcribe_pcm_in_process(&model_dir, &audio_buf)
            })
            .await;

            match decoded {
                Ok(Ok(text)) => {
                    let mut sm = session.lock().unwrap();
                    let _ = sm.handle(VoiceSessionEvent::TranscriptReady);
                    // Text-only STT completes its own session leg; Brain/TTS manage the rest.
                    let _ = sm.handle(VoiceSessionEvent::ReplyReady { has_audio: false });
                    log_voice_stage(
                        VoiceStage::Stt,
                        sm.state(),
                        &format!("local_sherpa ok chars={}", text.chars().count()),
                    );
                    if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![Ok(SpeechEvent::Final(text))]
                    }
                }
                Ok(Err(msg)) => {
                    let mut sm = session.lock().unwrap();
                    let _ = sm.handle(VoiceSessionEvent::Error {
                        stage: VoiceStage::Stt,
                        message: msg.clone(),
                    });
                    vec![Err(ModelError::Unavailable(msg))]
                }
                Err(join_err) => {
                    let msg = format!(
                        "Local STT task failed: {join_err}. No audio was sent to the cloud."
                    );
                    let mut sm = session.lock().unwrap();
                    let _ = sm.handle(VoiceSessionEvent::Error {
                        stage: VoiceStage::Stt,
                        message: msg.clone(),
                    });
                    vec![Err(ModelError::Unavailable(msg))]
                }
            }
        };

        stream::once(work).flat_map(stream::iter).boxed()
    }
}
