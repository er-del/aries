//! Split live audio into bounded WAVs. Only a confirmed pause commits the
//! joined utterance. File transcription also flushes its last WAV on EOF.
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::{FutureExt, StreamExt, future::BoxFuture};
use tokio::time::{Duration, Instant, timeout_at};
use uuid::Uuid;

use super::{
    Ctx, Input, ModelError, Output, Pcm, ProfileConfig, Speech, SpeechEvent, keyword::open_epoch,
};
use crate::models::brain::transport::{Events, Transport, invalid_response, output};
use crate::models::exchange::{
    bounded::{BoundedWire, Reports},
    usage::Billing,
};

const RATE: usize = 16_000;
const BLOCK: usize = RATE / 50;
const PRE_ROLL: usize = 4 * BLOCK; // 80 ms, including the first loud block
const MIN_FLOOR: f32 = 160.0;
const MAX_FLOOR: f32 = 512.0;
pub(super) const MAX_SAMPLES: usize = RATE * 30;
const SILENCE: usize = RATE * 2 / 5;
const PREVIEW_CHARS: usize = 512;
const PREVIEW_INTERVAL: Duration = Duration::from_millis(100);

fn stream_rejected(message: &str) -> bool {
    let status = message
        .split_once(" (")
        .map_or(message, |(status, _)| status);
    matches!(status, "HTTP 400" | "HTTP 422" | "HTTP 501")
}

#[derive(Clone)]
pub(super) struct Transcriber {
    billing: Billing,
    local: bool,
    gemini: bool,
    endpoint: String,
    timeout_secs: Option<u64>,
    transport: Transport,
    model: String,
    streaming: Arc<AtomicBool>,
}

impl Transcriber {
    pub fn new(
        profile: &ProfileConfig,
        key: Option<&str>,
        billing: Billing,
    ) -> Result<Self, ModelError> {
        let endpoint = profile.endpoint_url()?;
        let transport = Transport::new(endpoint, key, "authorization")?.with_http_headers(&billing);
        if transport.websocket() {
            return Err(ModelError::Config(
                "Transcription requires an HTTP endpoint".into(),
            ));
        }
        let model = profile
            .model_id()
            .ok_or_else(|| ModelError::Config("Transcription requires a model".into()))?;
        Ok(Self {
            billing,
            timeout_secs: profile.timeout_secs,
            endpoint: endpoint.to_owned(),
            local: url::Url::parse(endpoint)
                .ok()
                .is_some_and(|url| super::loopback(&url)),
            gemini: false,
            transport,
            streaming: Arc::new(AtomicBool::new(model != "whisper-1")),
            model,
        })
    }

    pub fn new_gemini(
        profile: &ProfileConfig,
        key: Option<&str>,
        billing: Billing,
    ) -> Result<Self, ModelError> {
        let base = profile.endpoint_url()?;
        let model = profile
            .model_id()
            .unwrap_or_else(|| "gemini-3.5-flash-lite".into());
        let url = crate::models::brain::gemini_http::endpoint(base, &model);
        let transport = Transport::new(&url, key, "x-goog-api-key")?.with_http_headers(&billing);
        if transport.websocket() {
            return Err(ModelError::Config(
                "Transcription requires an HTTP endpoint".into(),
            ));
        }
        Ok(Self {
            billing,
            timeout_secs: profile.timeout_secs,
            endpoint: base.to_owned(),
            local: false,
            gemini: true,
            transport,
            streaming: Arc::new(AtomicBool::new(false)),
            model,
        })
    }

    async fn transcribe_gemini(
        &self,
        ctx: &Ctx,
        pcm: Pcm,
        can_upload: impl Fn() -> bool,
    ) -> Result<String, ModelError> {
        use base64::Engine as _;
        let wav = encode_wav(&pcm);
        let audio_b64 = base64::engine::general_purpose::STANDARD.encode(&wav);
        let language_hint = super::transcription_language(&self.billing)
            .map(|l| format!(" Language hint: {l}."))
            .unwrap_or_default();
        let prompt = format!(
            "Transcribe the speech verbatim. Return only the spoken words, with no quotes or extra commentary. If there is no clear speech, return an empty string.{language_hint}"
        );
        let body = serde_json::json!({
            "contents": [{
                "role": "user",
                "parts": [
                    { "text": prompt },
                    { "inlineData": { "mimeType": "audio/wav", "data": audio_b64 } }
                ]
            }]
        });
        let request = self.transport.post("").json(&body);
        let admitted = AtomicBool::new(false);
        let mut attempt = std::pin::pin!(BoundedWire::start(
            ctx,
            &self.billing,
            self.timeout_secs,
            Reports::Cumulative(None),
            || {
                admitted.store(true, Ordering::Relaxed);
                request
            },
        ));
        let mut records = std::future::poll_fn(|cx| {
            if !admitted.load(Ordering::Relaxed) && !can_upload() {
                return std::task::Poll::Ready(Err(ModelError::Cancelled));
            }
            attempt.as_mut().poll(cx).map_err(|e| e.error)
        })
        .await?;
        let mut text = String::new();
        while let Some(record) = records.next().await.map_err(|e| e.error)? {
            if let Some(parts) = record
                .pointer("/candidates/0/content/parts")
                .and_then(serde_json::Value::as_array)
            {
                for part in parts {
                    if part["thought"] != true
                        && let Some(chunk) = part["text"].as_str()
                    {
                        text.push_str(chunk);
                    }
                }
            }
        }
        let cleaned = text.trim().to_string();
        super::log_voice_debug(
            "stt_final",
            &format!(
                "gemini model={} chars={} text={:?}",
                self.model,
                cleaned.chars().count(),
                cleaned
            ),
        );
        Ok(cleaned)
    }

    fn local_server_unreachable(&self, error: &ModelError) -> ModelError {
        let detail = match error {
            ModelError::Io { os_error, message } if *os_error != 0 => {
                format!("{message} (OS error {os_error})")
            }
            ModelError::Io { message, .. } => (*message).to_string(),
            ModelError::Transport(message) => message.clone(),
            other => other.to_string(),
        };
        ModelError::Unavailable(format!(
            "Local speech server is not reachable at {}: {detail}. Start it, or turn off 'Voice stays on this PC'.",
            self.endpoint
        ))
    }

    fn map_local_send_error(&self, error: ModelError) -> ModelError {
        if !self.local {
            return error;
        }
        match &error {
            ModelError::Io {
                message: "HTTP request failed",
                ..
            } => self.local_server_unreachable(&error),
            ModelError::Transport(message) if message == "HTTP request failed" => {
                self.local_server_unreachable(&error)
            }
            _ => error,
        }
    }

    async fn transcribe(
        &self,
        ctx: &Ctx,
        pcm: Pcm,
        previews: Option<&Events<SpeechEvent>>,
        controlled: bool,
        can_upload: impl Fn() -> bool,
    ) -> Result<String, ModelError> {
        if self.gemini {
            return self.transcribe_gemini(ctx, pcm, can_upload).await;
        }
        let try_stream = self.streaming.load(Ordering::Relaxed);
        let language = super::transcription_language(&self.billing);
        let send = async |stream| {
            let boundary = Uuid::new_v4().simple().to_string();
            let request = self
                .transport
                .post("/audio/transcriptions")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(multipart(&boundary, &self.model, language, &pcm, stream));
            // Admission can wait behind another paid request. Recheck before
            // each attempt (including retry), but keep reading an admitted
            // response: it may contain a spoken Stop.
            let admitted = AtomicBool::new(false);
            let mut attempt = std::pin::pin!(BoundedWire::start(
                ctx,
                &self.billing,
                self.timeout_secs,
                Reports::Cumulative(None),
                || {
                    admitted.store(true, Ordering::Relaxed);
                    request
                },
            ));
            std::future::poll_fn(|cx| {
                if !admitted.load(Ordering::Relaxed) && !can_upload() {
                    return std::task::Poll::Ready(Err(ModelError::Cancelled));
                }
                attempt.as_mut().poll(cx).map_err(|e| e.error)
            })
            .await
        };
        let map_error = |error| self.map_local_send_error(error);
        let (mut records, retried_without_streaming) =
            match send(try_stream).await.map_err(map_error) {
                Ok(records) => (records, false),
                Err(ModelError::Http {
                    status: 400 | 422 | 501,
                    ..
                }) if try_stream => (send(false).await.map_err(map_error)?, true),
                Err(ModelError::Transport(ref msg)) if try_stream && stream_rejected(msg) => {
                    (send(false).await.map_err(map_error)?, true)
                }
                Err(error) => return Err(error),
            };
        let mut text = String::new();
        let mut due = None;
        let mut dirty = false;
        loop {
            let mut next = std::pin::pin!(records.next());
            // Coalesce each burst without cancelling the pending record read.
            let record = match (controlled, previews, due) {
                (true, Some(events), Some(at)) => match timeout_at(at, &mut next).await {
                    Ok(record) => record,
                    Err(_) => {
                        events.emit(SpeechEvent::Partial(preview(&text))).await?;
                        due = None;
                        next.await
                    }
                },
                _ => next.await,
            };
            let Some(record) = record.map_err(|e| e.error)? else {
                break;
            };
            match record["type"].as_str() {
                Some("transcript.text.delta") => {
                    let delta = record["delta"].as_str().ok_or_else(invalid_response)?;
                    if let Some(events) = previews
                        && !delta.is_empty()
                    {
                        text.push_str(delta);
                        if text.len() > PREVIEW_CHARS * 4 {
                            text = preview(&text);
                        }
                        let now = Instant::now();
                        if controlled {
                            due.get_or_insert(now + PREVIEW_INTERVAL);
                        } else if due.is_none_or(|at| now >= at) {
                            events.emit(SpeechEvent::Partial(preview(&text))).await?;
                            due = Some(now + PREVIEW_INTERVAL);
                            dirty = false;
                        } else {
                            dirty = true;
                        }
                    }
                }
                Some("transcript.text.done") | None => {
                    if let Some(final_text) = record["text"].as_str() {
                        super::log_voice_debug(
                            "stt_final",
                            &format!(
                                "local={} model={} chars={} text={:?}",
                                self.local,
                                self.model,
                                final_text.chars().count(),
                                final_text
                            ),
                        );
                        if retried_without_streaming {
                            self.streaming.store(false, Ordering::Relaxed);
                        }
                        if let Some(events) = previews
                            && dirty
                        {
                            events.emit(SpeechEvent::Partial(preview(&text))).await?;
                        }
                        return Ok(final_text.into());
                    }
                    return Err(invalid_response());
                }
                _ => {}
            }
        }
        Err(ModelError::Protocol(
            "Transcription ended without final text".into(),
        ))
    }
}

fn preview(text: &str) -> String {
    if let Some((index, ch)) = text.char_indices().rev().nth(PREVIEW_CHARS - 1)
        && index > 0
    {
        format!("…{}", &text[index + ch.len_utf8()..])
    } else {
        text.into()
    }
}

fn append_segment(text: &mut String, segment: &str) {
    if !text.is_empty()
        && !segment.is_empty()
        && !text.ends_with(char::is_whitespace)
        && !segment.starts_with(char::is_whitespace)
    {
        text.push(' ');
    }
    text.push_str(segment);
}

// Zero padding can share a block with a short clip. Keep it in the WAV
// and count the trailing samples toward the pause without diluting the RMS.
fn block_level(block: &[i16]) -> (f32, usize) {
    let Some(last) = block.iter().rposition(|&s| s != 0) else {
        return (0.0, block.len());
    };
    let first = block.iter().take_while(|&&s| s == 0).count();
    let signal = &block[first..=last];
    let energy: i64 = signal.iter().map(|&s| i64::from(s).pow(2)).sum();
    let rms = (energy as f32 / signal.len() as f32).sqrt();
    (rms, block.len() - last - 1)
}

struct VoiceGate {
    floor: f32,
    pre_roll: VecDeque<i16>,
    controlled: bool,
    pending_samples: usize,
    in_speech: bool,
    quiet: usize,
    samples: Vec<i16>,
}

impl VoiceGate {
    fn new() -> Self {
        Self {
            floor: MIN_FLOOR,
            controlled: false,
            pre_roll: VecDeque::with_capacity(PRE_ROLL),
            pending_samples: 0,
            in_speech: false,
            quiet: 0,
            samples: Vec::new(),
        }
    }

    // A clip consisting of just one loud block can also be confirmed by
    // digital silence or EOF. A lone spike amid mic noise doesn't qualify.
    fn isolated_burst(&self) -> bool {
        self.pending_samples != 0 && self.pending_samples == self.pre_roll.len()
    }

    fn starts(&mut self, block: &[i16], level: f32) -> bool {
        let loud = level >= 3.0 * self.floor;
        if (loud && self.pending_samples != 0) || (level == 0.0 && self.isolated_burst()) {
            self.pending_samples = 0;
            return true;
        }

        self.pending_samples = if loud { block.len() } else { 0 };
        // At startup the onset threshold can be below MAX_FLOOR. Let even
        // an unconfirmed peak in the ambient range inform the next block.
        if !loud || level <= MAX_FLOOR {
            // Adapt upward quickly within the ambient cap so a short warm-up noise
            // raises the noise floor before speech starts, while decaying slowly.
            let alpha = if level > self.floor { 0.40 } else { 0.05 };
            self.floor = (self.floor + alpha * (level - self.floor)).clamp(MIN_FLOOR, MAX_FLOOR);
        }
        if level == 0.0 && !self.controlled {
            self.pre_roll.clear();
        } else {
            let excess = (self.pre_roll.len() + block.len()).saturating_sub(if self.controlled {
                RATE / 10 + BLOCK
            } else {
                PRE_ROLL
            });
            self.pre_roll.drain(..excess);
            self.pre_roll.extend(block);
        }
        false
    }
}

enum Segment {
    Start,
    Early(Pcm),
    Retract,
    Upload { samples: Pcm, finish: bool },
}

fn segments(
    ctx: Ctx,
    mut pcm: Input<Pcm>,
    mut policy: Option<super::CapturePolicy>,
    local: bool,
) -> Output<(u64, Segment)> {
    output(ctx, move |events| async move {
        let mut gate = VoiceGate::new();
        gate.controlled = policy.is_some();
        let eot = policy.as_mut().and_then(|p| p.eot.take());
        let forwarding = policy.as_mut().and_then(|p| p.gate.take());
        let mut epoch = 0;
        let mut previous_tail = Vec::new();
        let mut extended = false;
        let (early, silence, minimum, check) = policy.map_or((SILENCE, SILENCE, 0, None), |cfg| {
            (cfg.early, cfg.silence, cfg.minimum, cfg.check)
        });
        let mut block = Vec::with_capacity(BLOCK);
        let mut speculative = false;
        let mut rolled = false;
        let mut voiced = 0;
        let mut frame = Vec::new().into_iter();
        loop {
            let mut eof = false;
            while block.len() < BLOCK {
                if let Some(sample) = frame.next() {
                    block.push(sample);
                    if gate.samples.len() + block.len() == MAX_SAMPLES {
                        break;
                    }
                    if gate.in_speech
                        && [
                            early,
                            if extended {
                                silence.saturating_mul(2)
                            } else {
                                silence
                            },
                        ]
                        .contains(&(gate.quiet + block.len()))
                        && block_level(&block).0 < 2.0 * gate.floor
                    {
                        break;
                    }
                } else if let Some(next) = pcm.next().await {
                    let Some(current) = open_epoch(forwarding.as_ref()) else {
                        continue;
                    };
                    if current != epoch {
                        // Never join pre-roll or an unfinished utterance across a closed gate.
                        epoch = current;
                        gate = VoiceGate::new();
                        gate.controlled = true;
                        block.clear();
                        previous_tail.clear();
                        extended = false;
                        speculative = false;
                        rolled = false;
                        voiced = 0;
                    }
                    tokio::task::consume_budget().await;
                    frame = next.into_iter();
                } else {
                    eof = true;
                    break;
                }
            }
            let emit = |segment| events.emit((epoch, segment));
            let (level, padding) = block_level(&block);
            if !gate.in_speech {
                let pending = gate.pending_samples;
                if !gate.starts(&block, level) {
                    gate.quiet = padding;
                    block.clear();
                    if !eof {
                        continue;
                    }
                    if !gate.isolated_burst() || minimum > 0 {
                        break;
                    }
                }
                voiced = pending;
                gate.samples.extend(gate.pre_roll.drain(..));
                super::log_voice_debug(
                    "vad_onset",
                    &format!(
                        "rms={level:.1} floor={:.1} pre_roll_samples={}",
                        gate.floor,
                        gate.samples.len()
                    ),
                );
                if voiced >= minimum {
                    emit(Segment::Start).await?;
                }
            }
            gate.samples.extend_from_slice(&block);
            if level < 2.0 * gate.floor {
                gate.quiet += block.len();
            } else {
                let previous = voiced;
                voiced += block.len() - padding;
                if previous < minimum && voiced >= minimum {
                    emit(Segment::Start).await?;
                }
                gate.quiet = padding;
                extended = false;
                if speculative {
                    emit(Segment::Retract).await?;
                    speculative = false;
                }
            }
            block.clear();
            let full = gate.samples.len() >= MAX_SAMPLES;
            let mut pause = gate.quiet >= silence && check.is_none_or(|test| test(&gate.samples));
            if pause
                && voiced >= minimum
                && let Some(sidecar) = &eot
                && open_epoch(forwarding.as_ref()) == Some(epoch)
            {
                // A low probability can extend this pause once, never shorten
                // the configured silence or defer an utterance indefinitely.
                if !extended {
                    extended = !sidecar.complete(&previous_tail, &gate.samples).await;
                }
                pause = !extended || gate.quiet >= silence.saturating_mul(2);
            }
            gate.in_speech = !pause;
            if gate.controlled && full && !pause {
                if eot.is_some() {
                    previous_tail =
                        gate.samples[MAX_SAMPLES - crate::models::wire::turn::WINDOW..].to_vec();
                }
                emit(Segment::Upload {
                    samples: std::mem::take(&mut gate.samples),
                    finish: false,
                })
                .await?;
                rolled = true;
                speculative = false;
            } else if eof || full || pause {
                if gate.controlled && pause {
                    let keep = gate.quiet.min(RATE / 10).min(gate.samples.len());
                    gate.pre_roll
                        .extend(&gate.samples[gate.samples.len() - keep..]);
                }
                // Only a real pause can commit a live utterance. A quiet tail
                // across the WAV boundary needs no additional transcription.
                let has_voice = gate.samples.len() > gate.quiet;
                if (!gate.controlled || pause) && (rolled || has_voice) && voiced >= minimum {
                    if !has_voice {
                        gate.samples.clear();
                    }
                    emit(Segment::Upload {
                        samples: std::mem::take(&mut gate.samples),
                        finish: true,
                    })
                    .await?;
                } else if speculative || rolled {
                    emit(Segment::Retract).await?;
                }
                gate.samples.clear();
                speculative = false;
                rolled = false;
                extended = false;
                previous_tail.clear();
            } else if !speculative
                && local
                && early < silence
                && gate.quiet >= early.max(1)
                && voiced >= minimum
                && gate.samples.len() > gate.quiet
            {
                speculative = true;
                emit(Segment::Early(gate.samples.clone())).await?;
            }
            if eof {
                break;
            }
        }
        Ok(())
    })
}

// Keep the microphone draining even while a committed upload or a Decider
// is pending. Bound the queue by utterance events, not by tiny PCM packets.
fn continuous(mut segments: Output<(u64, Segment)>) -> Output<(u64, Segment)> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = tx.closed() => break,
                next = segments.next() => {
                    let Some(event) = next else { break };
                    if tx.send(event).await.is_err() { break; }
                }
            }
        }
    });
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx)).boxed()
}

impl Speech for Transcriber {
    fn open(&self, ctx: Ctx, pcm: Input<Pcm>) -> Output<SpeechEvent> {
        super::capture(ctx, pcm, self.local, |ctx, pcm, policy| {
            self.recognize(ctx, pcm, policy)
        })
    }
}

impl Transcriber {
    fn recognize(
        &self,
        ctx: Ctx,
        pcm: Input<Pcm>,
        policy: Option<super::CapturePolicy>,
    ) -> Output<SpeechEvent> {
        let controlled = policy.is_some();
        let forwarding = policy.as_ref().and_then(|p| p.gate.clone());
        let free = self.local
            && self
                .billing
                .route()
                .is_none_or(|r| matches!(r.tariff, None | Some(crate::models::Tariff::FreeLocal)));
        let chunks = segments(ctx.clone(), pcm, policy, free);
        let mut chunks = if controlled {
            continuous(chunks)
        } else {
            chunks
        };
        let client = self.clone();
        output(ctx.clone(), move |events| async move {
            let gate = forwarding.as_ref();
            let request = |samples, preview: bool, epoch| {
                client
                    .transcribe(
                        &ctx,
                        samples,
                        preview.then_some(&events),
                        controlled,
                        move || open_epoch(gate) == Some(epoch),
                    )
                    .boxed()
            };
            // Dropping this single speculative future cancels its HTTP request.
            let mut active: Option<BoxFuture<'_, Result<String, ModelError>>> = None;
            let mut text: Option<String> = None;
            let mut prefix = String::new();
            let mut discard = false;
            let mut epoch = 0;
            loop {
                let chunk = tokio::select! {
                    biased;
                    chunk = chunks.next() => chunk,
                    result = async { active.as_mut().unwrap().await }, if active.is_some() => {
                        active = None;
                        // Retry a failed speculative upload only at commit.
                        if let Ok(done) = result {
                            let mut hypothesis = preview(&prefix);
                            append_segment(&mut hypothesis, &done);
                            events.emit(SpeechEvent::Partial(preview(&hypothesis))).await?;
                            text = Some(done);
                        }
                        continue;
                    }
                };
                let Some((current, segment)) = chunk.transpose()? else {
                    return Ok(());
                };
                // The continuous segmenter can run ahead of HTTP and the Owner.
                if open_epoch(gate) != Some(current) {
                    continue;
                }
                if current != epoch {
                    epoch = current;
                    active = None;
                    text = None;
                    prefix.clear();
                    discard = false;
                }
                match segment {
                    Segment::Start => events.emit(SpeechEvent::SpeechStarted).await?,
                    Segment::Early(samples) => {
                        if !discard {
                            active = Some(request(samples, prefix.is_empty(), epoch));
                        }
                    }
                    Segment::Retract => {
                        active = None;
                        text = None;
                        events.emit(SpeechEvent::Partial(String::new())).await?;
                    }
                    Segment::Upload { samples, finish } => {
                        if let Some(done) = text.take() {
                            append_segment(&mut prefix, &done);
                        } else if !discard && !samples.is_empty() {
                            let show_preview = finish && prefix.is_empty();
                            super::log_voice_debug(
                                "stt_upload",
                                &format!(
                                    "local={} model={} samples={} finish={finish}",
                                    client.local,
                                    client.model,
                                    samples.len()
                                ),
                            );
                            let upload = active
                                .take()
                                .unwrap_or_else(|| request(samples, show_preview, epoch));
                            match upload.await {
                                Ok(done) => append_segment(&mut prefix, &done),
                                Err(ModelError::Cancelled) if open_epoch(gate) != Some(epoch) => {
                                    continue;
                                }
                                Err(ModelError::DeadlineExceeded) if controlled => {
                                    // A missing segment invalidates the whole command.
                                    // Keep draining the same mic through its next pause.
                                    super::log_voice_debug(
                                        "stt_timeout",
                                        "speech upload timed out; dropping incomplete utterance",
                                    );
                                    tracing::warn!(
                                        "Speech upload timed out, dropping incomplete utterance"
                                    );
                                    prefix.clear();
                                    discard = true;
                                }
                                Err(error) => {
                                    super::log_voice_debug(
                                        "stt_error",
                                        &format!(
                                            "local={} model={} err={error}",
                                            client.local, client.model
                                        ),
                                    );
                                    return Err(error);
                                }
                            }
                        }
                        if finish {
                            if !discard {
                                events
                                    .emit(SpeechEvent::Final(std::mem::take(&mut prefix)))
                                    .await?;
                            }
                            discard = false;
                            events.emit(SpeechEvent::SpeechEnded).await?;
                        }
                    }
                }
            }
        })
    }
}

// The frozen reqwest feature set omits multipart. Each upload has a fresh
// boundary, model, optional language and stream fields, and a little-endian PCM WAV.
fn multipart(
    boundary: &str,
    model: &str,
    language: Option<&str>,
    pcm: &[i16],
    stream: bool,
) -> Vec<u8> {
    let field =
        |name: &str| format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"");
    let mut bytes = format!("{}\r\n\r\n{model}\r\n", field("model")).into_bytes();
    if let Some(language) = language {
        bytes.extend(format!("{}\r\n\r\n{language}\r\n", field("language")).bytes());
    }
    if stream {
        bytes.extend(format!("{}\r\n\r\ntrue\r\n", field("stream")).bytes());
    }
    bytes.extend(
        format!(
            "{}; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n",
            field("file")
        )
        .bytes(),
    );

    bytes.extend(encode_wav(pcm));
    bytes.extend(format!("\r\n--{boundary}--\r\n").bytes());
    bytes
}

/// Encode 16 kHz mono signed 16-bit little-endian PCM into a RIFF/WAVE buffer.
pub(super) fn encode_wav(pcm: &[i16]) -> Vec<u8> {
    let size = (pcm.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + size as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes()); // PCM
    bytes.extend(1_u16.to_le_bytes()); // mono
    bytes.extend((RATE as u32).to_le_bytes());
    bytes.extend((RATE as u32 * 2).to_le_bytes());
    bytes.extend(2_u16.to_le_bytes());
    bytes.extend(16_u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcriber(endpoint: &str) -> Transcriber {
        let profile = ProfileConfig {
            adapter: "openai-stt".into(),
            endpoint: Some(endpoint.into()),
            model: Some("whisper-1".into()),
            ..Default::default()
        };
        Transcriber::new(&profile, None, Billing::default()).unwrap()
    }

    #[test]
    fn local_send_errors_keep_kind_and_name_the_unreachable_endpoint() {
        let local = transcriber("http://127.0.0.1:8080/v1");
        assert!(local.local);

        let mapped = local.map_local_send_error(ModelError::Io {
            os_error: 10061,
            message: "HTTP request failed",
        });
        let ModelError::Unavailable(msg) = mapped else {
            panic!("expected Unavailable local speech error");
        };
        assert!(
            msg.contains("not reachable at http://127.0.0.1:8080/v1"),
            "{msg}"
        );
        assert!(
            msg.contains("10061") && msg.contains("HTTP request failed"),
            "{msg}"
        );
        assert!(msg.contains("Voice stays on this PC"), "{msg}");

        let transport =
            local.map_local_send_error(ModelError::Transport("HTTP request failed".into()));
        assert!(
            matches!(transport, ModelError::Unavailable(ref m) if m.contains("not reachable")),
            "{transport:?}"
        );

        // Specific failures keep their kind/message instead of becoming "unreachable".
        let http =
            local.map_local_send_error(ModelError::Transport("HTTP 400 (bad request)".into()));
        assert!(
            matches!(http, ModelError::Transport(ref m) if m == "HTTP 400 (bad request)"),
            "{http:?}"
        );
        let denied = local.map_local_send_error(ModelError::Http {
            status: 401,
            message: "denied".into(),
        });
        assert!(matches!(denied, ModelError::Http { status: 401, .. }));

        // Hosted endpoints pass send errors through untouched.
        let remote = transcriber("https://api.openai.com/v1");
        assert!(!remote.local);
        let passthrough =
            remote.map_local_send_error(ModelError::Transport("HTTP request failed".into()));
        assert!(
            matches!(passthrough, ModelError::Transport(ref m) if m == "HTTP request failed"),
            "{passthrough:?}"
        );
    }

    #[test]
    fn retry_only_recognized_http_statuses_with_or_without_details() {
        for status in ["HTTP 400", "HTTP 422", "HTTP 501"] {
            assert!(stream_rejected(status));
            assert!(stream_rejected(&format!("{status} (unsupported stream)")));
        }
        for other in [
            "HTTP 4000",
            "HTTP 401",
            "HTTP 503 (HTTP 422)",
            "HTTP request failed",
        ] {
            assert!(!stream_rejected(other));
        }
    }
}
