//! Lock-free, zero-allocation-on-callback audio meter and capture diagnostics.
//!
//! Hardware capture callbacks call [`AudioMeter::publish_levels`] and
//! [`AudioMeter::record_dropped_frame`] / [`AudioMeter::record_xrun`] using only
//! atomics. Metadata (device name, negotiated format, last error) is written
//! outside the callback when opening or tearing down a stream.

use std::{
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Instant,
};

use super::VoiceDeviceState;

/// Number of log-spaced voice-focused frequency bands exposed to the UI meter.
pub const METER_BANDS: usize = 16;

/// Fixed analysis window length (16 ms at 16 kHz) stored on the stack.
const METER_WINDOW_SAMPLES: usize = 256;
const METER_SAMPLE_RATE_HZ: f64 = 16_000.0;
const MIN_BAND_HZ: f64 = 85.0;
const MAX_BAND_HZ: f64 = 7_500.0;

static MONOTONIC_ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

struct AnalyzerTables {
    window: [f32; METER_WINDOW_SAMPLES],
    coeffs: [f32; METER_BANDS],
    norm: f32,
}

static TABLES: LazyLock<AnalyzerTables> = LazyLock::new(|| {
    let mut window = [0.0f32; METER_WINDOW_SAMPLES];
    let denom = (METER_WINDOW_SAMPLES - 1) as f64;
    let mut window_sum = 0.0f64;
    for (n, slot) in window.iter_mut().enumerate() {
        let w = 0.5 * (1.0 - (2.0 * std::f64::consts::PI * n as f64 / denom).cos());
        *slot = w as f32;
        window_sum += w;
    }

    let mut coeffs = [0.0f32; METER_BANDS];
    let ratio = MAX_BAND_HZ / MIN_BAND_HZ;
    let band_denom = (METER_BANDS - 1) as f64;
    for (i, coeff) in coeffs.iter_mut().enumerate() {
        let freq = MIN_BAND_HZ * ratio.powf(i as f64 / band_denom);
        let omega = 2.0 * std::f64::consts::PI * freq / METER_SAMPLE_RATE_HZ;
        *coeff = (2.0 * omega.cos()) as f32;
    }

    AnalyzerTables {
        window,
        coeffs,
        norm: (window_sum * 0.5).max(1.0) as f32,
    }
});

/// Snapshot of real-time mic levels suitable for 60 Hz UI polling.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioMeterSnapshot {
    pub active: bool,
    pub seq: u64,
    pub last_update_ms: u64,
    pub rms: f32,
    pub peak_rms: f32,
    pub bands: [f32; METER_BANDS],
}

/// Capture endpoint diagnostics for debugging and UI error feedback.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioDiagnostics {
    pub device_name: Option<String>,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub sample_format: Option<String>,
    pub state: VoiceDeviceState,
    pub rms: f32,
    pub peak_rms: f32,
    pub frames_captured: u64,
    pub dropped_frames: u64,
    pub xrun_count: u64,
    pub last_error: Option<String>,
}

/// Shared lock-free meter state updated by capture callbacks and read by UI.
#[derive(Debug)]
pub struct AudioMeter {
    active: AtomicBool,
    seq: AtomicU64,
    last_update_ms: AtomicU64,
    rms_bits: AtomicU32,
    peak_rms_bits: AtomicU32,
    bands_bits: [AtomicU32; METER_BANDS],
    frames_captured: AtomicU64,
    dropped_frames: AtomicU64,
    xrun_count: AtomicU64,
    sample_rate_hz: AtomicU32,
    channels: AtomicU32,
    meta: Mutex<MeterMetadata>,
}

#[derive(Debug, Default)]
struct MeterMetadata {
    device_name: Option<String>,
    sample_format: Option<String>,
    last_error: Option<String>,
}

impl Default for AudioMeter {
    fn default() -> Self {
        Self {
            active: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            last_update_ms: AtomicU64::new(0),
            rms_bits: AtomicU32::new(0),
            peak_rms_bits: AtomicU32::new(0),
            bands_bits: std::array::from_fn(|_| AtomicU32::new(0)),
            frames_captured: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
            xrun_count: AtomicU64::new(0),
            sample_rate_hz: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            meta: Mutex::default(),
        }
    }
}

impl AudioMeter {
    pub fn new() -> Arc<Self> {
        let _ = Self::monotonic_ms();
        let _ = &*TABLES;
        Arc::new(Self::default())
    }

    /// Monotonic milliseconds since the first audio meter timestamp was queried.
    pub fn monotonic_ms() -> u64 {
        MONOTONIC_ORIGIN.elapsed().as_millis() as u64
    }

    /// Lock-free snapshot safe to call at 60 Hz from the UI thread.
    pub fn snapshot(&self) -> AudioMeterSnapshot {
        let seq = self.seq.load(Ordering::Acquire);
        let active = self.active.load(Ordering::Relaxed);
        let last_update_ms = self.last_update_ms.load(Ordering::Relaxed);
        let rms = load_unit_f32(&self.rms_bits);
        let peak_rms = load_unit_f32(&self.peak_rms_bits);
        let mut bands = [0.0f32; METER_BANDS];
        for (dst, src) in bands.iter_mut().zip(&self.bands_bits) {
            *dst = load_unit_f32(src);
        }
        AudioMeterSnapshot {
            active,
            seq,
            last_update_ms,
            rms,
            peak_rms,
            bands,
        }
    }

    /// Full capture diagnostics snapshot (reads non-callback metadata mutex).
    pub fn diagnostics(&self, state: VoiceDeviceState) -> AudioDiagnostics {
        let meta = self.meta.lock().unwrap_or_else(|e| e.into_inner());
        AudioDiagnostics {
            device_name: meta.device_name.clone(),
            sample_rate_hz: self.sample_rate_hz.load(Ordering::Relaxed),
            channels: self.channels.load(Ordering::Relaxed) as u16,
            sample_format: meta.sample_format.clone(),
            state,
            rms: load_unit_f32(&self.rms_bits),
            peak_rms: load_unit_f32(&self.peak_rms_bits),
            frames_captured: self.frames_captured.load(Ordering::Relaxed),
            dropped_frames: self.dropped_frames.load(Ordering::Relaxed),
            xrun_count: self.xrun_count.load(Ordering::Relaxed),
            last_error: meta.last_error.clone(),
        }
    }

    /// Publish one analyzed frame using only atomics (zero locks, zero allocs).
    pub fn publish_levels(&self, rms: f32, bands: &[f32; METER_BANDS]) {
        let rms = clamp_unit(rms);
        self.rms_bits.store(rms.to_bits(), Ordering::Relaxed);
        update_max_f32(&self.peak_rms_bits, rms);
        for (dst, &val) in self.bands_bits.iter().zip(bands) {
            dst.store(clamp_unit(val).to_bits(), Ordering::Relaxed);
        }
        self.last_update_ms
            .store(Self::monotonic_ms(), Ordering::Relaxed);
        self.active.store(true, Ordering::Relaxed);
        self.frames_captured.fetch_add(1, Ordering::Relaxed);
        self.seq.fetch_add(1, Ordering::Release);
    }

    /// Mark capture inactive and zero instantaneous levels while preserving
    /// cumulative diagnostics (`peak_rms`, `frames_captured`, `dropped_frames`).
    pub fn reset_levels(&self) {
        self.active.store(false, Ordering::Relaxed);
        self.rms_bits.store(0, Ordering::Relaxed);
        for slot in &self.bands_bits {
            slot.store(0, Ordering::Relaxed);
        }
        self.seq.fetch_add(1, Ordering::Release);
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Relaxed);
        self.seq.fetch_add(1, Ordering::Release);
    }

    pub fn record_dropped_frame(&self) {
        self.dropped_frames.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_xrun(&self) {
        self.xrun_count.fetch_add(1, Ordering::Relaxed);
    }

    /// Record negotiated input device metadata (call outside audio callback).
    pub fn record_device_open(
        &self,
        device_name: String,
        sample_rate_hz: u32,
        channels: u16,
        sample_format: String,
    ) {
        self.sample_rate_hz.store(sample_rate_hz, Ordering::Relaxed);
        self.channels.store(u32::from(channels), Ordering::Relaxed);
        let mut meta = self.meta.lock().unwrap_or_else(|e| e.into_inner());
        meta.device_name = Some(device_name);
        meta.sample_format = Some(sample_format);
    }

    /// Record the latest terminal capture/init error (call outside callback).
    pub fn record_error(&self, reason: String) {
        let mut meta = self.meta.lock().unwrap_or_else(|e| e.into_inner());
        meta.last_error = Some(reason);
    }

    /// Clear any previous error once capture recovers cleanly.
    pub fn clear_error(&self) {
        let mut meta = self.meta.lock().unwrap_or_else(|e| e.into_inner());
        meta.last_error = None;
    }
}

/// Stack-only RMS + 16-band Goertzel analyzer. Zero heap allocations per frame.
pub struct MeterAnalyzer {
    ring: [f32; METER_WINDOW_SAMPLES],
    pos: usize,
    filled: usize,
}

impl Default for MeterAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl MeterAnalyzer {
    pub fn new() -> Self {
        // Warm LazyLock tables outside the hardware callback thread.
        let _ = &*TABLES;
        Self {
            ring: [0.0; METER_WINDOW_SAMPLES],
            pos: 0,
            filled: 0,
        }
    }

    /// Analyze a 16 kHz mono `i16` PCM frame, returning `(rms, bands)`.
    /// Both `rms` and each band magnitude are normalized to `0.0..=1.0`.
    pub fn analyze_i16_frame(&mut self, samples: &[i16]) -> (f32, [f32; METER_BANDS]) {
        if samples.is_empty() {
            return (0.0, [0.0; METER_BANDS]);
        }
        let mut sum_sq = 0.0f64;
        for &sample in samples {
            let value = (f32::from(sample) / 32_768.0).clamp(-1.0, 1.0);
            sum_sq += f64::from(value) * f64::from(value);
            self.ring[self.pos] = value;
            self.pos = (self.pos + 1) % METER_WINDOW_SAMPLES;
            if self.filled < METER_WINDOW_SAMPLES {
                self.filled += 1;
            }
        }
        let rms = clamp_unit((sum_sq / samples.len() as f64).sqrt() as f32);

        let tables = &*TABLES;
        let start = if self.filled == METER_WINDOW_SAMPLES {
            self.pos
        } else {
            0
        };
        let count = self.filled;
        let mut bands = [0.0f32; METER_BANDS];
        for (dst, &coeff) in bands.iter_mut().zip(&tables.coeffs) {
            let mut s1 = 0.0f32;
            let mut s2 = 0.0f32;
            for (n, &w) in tables.window.iter().enumerate().take(count) {
                let idx = (start + n) % METER_WINDOW_SAMPLES;
                let s0 = self.ring[idx] * w + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
            *dst = clamp_unit(power.sqrt() / tables.norm);
        }
        (rms, bands)
    }
}

#[inline]
fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn load_unit_f32(slot: &AtomicU32) -> f32 {
    clamp_unit(f32::from_bits(slot.load(Ordering::Relaxed)))
}

#[inline]
fn update_max_f32(slot: &AtomicU32, candidate: f32) {
    let mut current = slot.load(Ordering::Relaxed);
    while clamp_unit(f32::from_bits(current)) < candidate {
        match slot.compare_exchange_weak(
            current,
            candidate.to_bits(),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(actual) => current = actual,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_produces_zero_rms_and_zero_bands() {
        let mut analyzer = MeterAnalyzer::new();
        let (rms, bands) = analyzer.analyze_i16_frame(&[0; 320]);
        assert_eq!(rms, 0.0);
        assert!(bands.iter().all(|&b| b == 0.0));
    }

    #[test]
    fn sine_wave_peaks_in_matching_frequency_band_and_updates_diagnostics() {
        let meter = AudioMeter::new();
        let mut analyzer = MeterAnalyzer::new();
        let freq = 1_242.0f64;
        let samples: Vec<i16> = (0..320)
            .map(|n| {
                let s = (2.0 * std::f64::consts::PI * freq * n as f64 / METER_SAMPLE_RATE_HZ).sin();
                (s * 0.5 * 32_767.0) as i16
            })
            .collect();
        let (rms, bands) = analyzer.analyze_i16_frame(&samples);
        assert!((rms - 0.353).abs() < 0.03, "unexpected rms {rms}");
        let (peak_band, &peak_val) = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert!((8..=10).contains(&peak_band), "peak_band={peak_band}");
        assert!(peak_val > 0.35, "peak_val={peak_val}");

        meter.record_device_open("Test Mic".into(), 48_000, 2, "f32".into());
        meter.publish_levels(rms, &bands);
        meter.record_dropped_frame();
        meter.record_xrun();
        let snap = meter.snapshot();
        assert!(snap.active);
        assert_eq!(snap.seq, 1);
        assert!((snap.rms - rms).abs() < 1e-6);
        assert!((snap.peak_rms - rms).abs() < 1e-6);
        assert_eq!(snap.bands, bands);

        meter.reset_levels();
        let after_reset = meter.snapshot();
        assert!(!after_reset.active);
        assert_eq!(after_reset.rms, 0.0);
        assert!(after_reset.bands.iter().all(|&b| b == 0.0));
        assert!((after_reset.peak_rms - rms).abs() < 1e-6);

        let diag = meter.diagnostics(VoiceDeviceState::Healthy);
        assert_eq!(diag.device_name.as_deref(), Some("Test Mic"));
        assert_eq!(diag.sample_rate_hz, 48_000);
        assert_eq!(diag.channels, 2);
        assert_eq!(diag.sample_format.as_deref(), Some("f32"));
        assert_eq!(diag.frames_captured, 1);
        assert_eq!(diag.dropped_frames, 1);
        assert_eq!(diag.xrun_count, 1);
    }

    #[test]
    fn non_finite_values_are_clamped_safely() {
        let meter = AudioMeter::new();
        let mut bands = [0.0; METER_BANDS];
        bands[0] = f32::NAN;
        bands[1] = f32::INFINITY;
        bands[2] = -2.0;
        bands[3] = 2.0;
        meter.publish_levels(f32::NAN, &bands);
        let snap = meter.snapshot();
        assert_eq!(snap.rms, 0.0);
        assert_eq!(snap.bands[0], 0.0);
        assert_eq!(snap.bands[1], 0.0);
        assert_eq!(snap.bands[2], 0.0);
        assert_eq!(snap.bands[3], 1.0);
    }
}
