use std::sync::Mutex;

use super::{meter::MeterAnalyzer, *};

/// Deterministic, device-free audio. One capture stream is active at a time.
pub struct MockAudio {
    capture: Mutex<Option<mpsc::Sender<Result<Pcm, AudioError>>>>,
    output: Mutex<Output>,
    meter: Arc<AudioMeter>,
    analyzer: Mutex<MeterAnalyzer>,
}

impl Default for MockAudio {
    fn default() -> Self {
        Self {
            capture: Mutex::default(),
            output: Mutex::default(),
            meter: AudioMeter::new(),
            analyzer: Mutex::new(MeterAnalyzer::new()),
        }
    }
}

#[derive(Default)]
struct Output {
    pending: Vec<Pcm>,
    key: Option<PlaybackKey>,
    position: Option<PlaybackPosition>,
    interrupted: Option<PlaybackPosition>,
    flushes: usize,
}

impl MockAudio {
    pub fn new() -> Self {
        Self::default()
    }

    /// Inject a microphone frame into the open capture stream.
    pub fn push_capture(&self, pcm: Pcm) -> Result<(), AudioError> {
        let (rms, bands) = self
            .analyzer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .analyze_i16_frame(&pcm);
        let result = self
            .capture
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .ok_or_else(|| AudioError::Capture(std::io::ErrorKind::NotConnected.to_string()))?
            .try_send(Ok(pcm))
            .map_err(|error| AudioError::Capture(error.to_string()));
        match result {
            Ok(()) => {
                self.meter.publish_levels(rms, &bands);
                Ok(())
            }
            Err(error) => {
                self.meter.record_dropped_frame();
                Err(error)
            }
        }
    }

    pub fn set_playback_position(&self, position: Option<PlaybackPosition>) {
        self.output.lock().unwrap().position = position;
    }
    pub fn playback_key(&self) -> Option<PlaybackKey> {
        self.output.lock().unwrap().key
    }
    pub fn heard_prefix(&self) -> Option<PlaybackPosition> {
        self.output.lock().unwrap().interrupted
    }

    pub fn playback(&self) -> Vec<Pcm> {
        self.output.lock().unwrap().pending.clone()
    }

    /// Simulate the device finishing every pending frame.
    pub fn take_playback(&self) -> Vec<Pcm> {
        std::mem::take(&mut self.output.lock().unwrap().pending)
    }

    pub fn flush_count(&self) -> usize {
        self.output.lock().unwrap().flushes
    }
}

impl AudioBackend for MockAudio {
    fn capture_16k(&self) -> BoxStream<'static, Result<Pcm, AudioError>> {
        let (tx, rx) = mpsc::channel(QUEUE_DEPTH);
        *self.capture.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        self.meter.reset_levels();
        self.meter.record_device_open(
            "MockAudio".to_owned(),
            TAP_MIC_RATE_HZ,
            1,
            "i16".to_owned(),
        );
        capture_stream(rx)
    }

    fn play_24k(&self, pcm: Pcm) -> BoxFuture<'_, Result<(), AudioError>> {
        let generation = self.flush_count();
        Box::pin(async move {
            let mut output = self.output.lock().unwrap();
            if !pcm.is_empty() && generation == output.flushes {
                output.pending.push(pcm);
            }
            Ok(())
        })
    }

    fn play_keyed_24k(&self, key: PlaybackKey, pcm: Pcm) -> BoxFuture<'_, Result<(), AudioError>> {
        self.output.lock().unwrap().key = Some(key);
        self.play_24k(pcm)
    }
    fn playback_position(&self) -> Option<PlaybackPosition> {
        self.output.lock().unwrap().position
    }
    fn playback_precision(&self) -> PlaybackPrecision {
        self.playback_position()
            .map_or(PlaybackPrecision::Unknown, |p| p.precision)
    }
    fn interrupted(&self, prefix: PlaybackPosition) {
        self.output.lock().unwrap().interrupted = Some(prefix);
    }
    fn flush_playback(&self) -> BoxFuture<'_, Result<(), AudioError>> {
        Box::pin(async {
            let mut output = self.output.lock().unwrap();
            output.pending.clear();
            output.position = None;
            output.key = None;
            output.flushes += 1;
            Ok(())
        })
    }

    fn is_playing(&self) -> bool {
        !self
            .output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .is_empty()
    }

    fn meter_handle(&self) -> Option<Arc<AudioMeter>> {
        Some(self.meter.clone())
    }
}
