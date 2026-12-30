use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{RgbImage, RgbaImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use serde_json::Value;

use crate::{control::ResultMsg, models::ModelError};

/// HTTP Brain image settings. Aggregate and Realtime set their own limits.
#[derive(Clone, Debug)]
pub struct Vision {
    pub vision_max_edge: u32,
    pub image_detail: String,
}

impl Default for Vision {
    fn default() -> Self {
        Self {
            vision_max_edge: 1600,
            image_detail: "high".into(),
        }
    }
}

impl From<&crate::config::ProviderConfig> for Vision {
    fn from(provider: &crate::config::ProviderConfig) -> Self {
        let defaults = Self::default();
        Self {
            vision_max_edge: provider.vision_max_edge.unwrap_or(defaults.vision_max_edge),
            image_detail: provider
                .vision_detail
                .clone()
                .unwrap_or(defaults.image_detail),
        }
    }
}

impl Vision {
    pub(in crate::models) fn validate(self) -> Result<Self, ModelError> {
        if self.vision_max_edge == 0
            || !matches!(
                self.image_detail.as_str(),
                "auto" | "high" | "low" | "original"
            )
        {
            return Err(ModelError::Config(
                "Invalid brain viewport size or image detail".into(),
            ));
        }
        Ok(self)
    }
}

// ScreenshotPolicy — adapted from Benson's ScreenshotPolicy.cs (MIT).

/// Longest side of a picture accepted by Anthropic's high-resolution image tier.
#[allow(dead_code)]
pub(in crate::models) const HIGH_RES_MAX_LONG_EDGE: u32 = 2576;

/// Wide enough when the app lists its controls: names guide targeting and the picture shows layout.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) const STANDARD_WIDTH: u32 = 1280;

/// Used when targeting relies purely on the screenshot so small controls stay legible.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) const SHARP_WIDTH: u32 = 1920;

/// JPEG quality (1-100) for standard screenshots when UIA controls suffice.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) const STANDARD_JPEG_QUALITY: u8 = 65;

/// JPEG quality (1-100) for high-resolution / visual-only screenshots.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) const HIGH_RES_JPEG_QUALITY: u8 = 80;

const DEFAULT_JPEG_QUALITY: u8 = 88;
const STANDARD_FILTER_MAX_QUALITY: u8 = 70;
const REALTIME_MIN_EDGE: u32 = 1440;
const REALTIME_MAX_BYTES: usize = 384 * 1024;
const IMAGE_PATCH_SIZE: u32 = 28;

/// Model ID substrings on the high-resolution image tier (extend as new families launch).
#[cfg_attr(not(test), allow(dead_code))]
const HIGH_RES_TIER_FAMILIES: &[&str] = &[
    "haiku-5", "sonnet-5", "opus-5", "fable-5", "mythos-5", "opus-4-7", "opus-4.7", "opus-4-8",
    "opus-4.8",
];

/// Models on the high-resolution image tier (Claude Opus 4.7/4.8 and Claude 5 families).
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) fn supports_high_res_tier(model_id: &str) -> bool {
    let normalized = model_id.to_ascii_lowercase();
    HIGH_RES_TIER_FAMILIES
        .iter()
        .any(|family| normalized.contains(family))
}

/// Target long-edge width for a screenshot based on visual reliance and model tier.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) fn width_for(goes_by_picture: bool, model_id: &str) -> u32 {
    if goes_by_picture && supports_high_res_tier(model_id) {
        SHARP_WIDTH
    } else {
        STANDARD_WIDTH
    }
}

/// JPEG quality tier: standard (65) when UIA controls suffice, high-res (80) when visual-only.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) fn quality_for(goes_by_picture: bool) -> u8 {
    if goes_by_picture {
        HIGH_RES_JPEG_QUALITY
    } else {
        STANDARD_JPEG_QUALITY
    }
}

/// Fast bilinear/triangle resize for standard non-sharp encodes; CatmullRom for crisp text.
fn filter_for_quality(quality: u8) -> FilterType {
    if quality <= STANDARD_FILTER_MAX_QUALITY {
        FilterType::Triangle
    } else {
        FilterType::CatmullRom
    }
}

/// Anthropic's visual-token estimate: one token per 28x28 patch, rounded up per side.
pub(in crate::models) fn estimated_image_tokens(width: u32, height: u32) -> usize {
    if width == 0 || height == 0 {
        return 0;
    }
    let cols = width.div_ceil(IMAGE_PATCH_SIZE) as usize;
    let rows = height.div_ceil(IMAGE_PATCH_SIZE) as usize;
    cols.saturating_mul(rows)
}

/// Estimated base64 upload payload size in bytes for a raw JPEG byte length.
pub(in crate::models) fn estimated_base64_upload_bytes(jpeg_bytes: usize) -> usize {
    if jpeg_bytes == 0 {
        return 0;
    }
    jpeg_bytes.div_ceil(3).saturating_mul(4)
}

/// Compact diagnostic line summarizing screenshot size, timings, and estimated image tokens.
pub(in crate::models) fn metrics_line(
    width: u32,
    height: u32,
    bytes: usize,
    capture_ms: u64,
    encode_ms: Option<f64>,
    high_res: bool,
    reused: bool,
) -> String {
    let tokens = estimated_image_tokens(width, height);
    let kb = (bytes as f64 / 1024.0).round() as u64;
    let encode = match encode_ms {
        Some(ms) => format!("encode {} ms", ms.max(0.0).round() as u64),
        None => "encode cached".to_owned(),
    };
    let source = if reused {
        "reused".to_owned()
    } else {
        format!("capture {capture_ms} ms")
    };
    let high_res_suffix = if high_res { ", high-res" } else { "" };
    format!(
        "Screenshot {width}x{height} px, {source}, {encode}, {kb} KB, about {tokens} image tokens{high_res_suffix}"
    )
}

/// Encode off the async executor, preserving aspect ratio without upscaling.
pub async fn jpeg(frame: Arc<RgbaImage>, limit: u32) -> Result<String, ModelError> {
    encode(
        frame,
        limit,
        usize::MAX,
        DEFAULT_JPEG_QUALITY,
        filter_for_quality(DEFAULT_JPEG_QUALITY),
        false,
    )
    .await
}

/// Encode using Benson's adaptive sizing and JPEG quality policy for the active model.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) async fn jpeg_adaptive(
    frame: Arc<RgbaImage>,
    goes_by_picture: bool,
    model_id: &str,
) -> Result<String, ModelError> {
    let high_res = goes_by_picture && supports_high_res_tier(model_id);
    let limit = width_for(goes_by_picture, model_id);
    let quality = quality_for(goes_by_picture);
    let filter = filter_for_quality(quality);
    encode(frame, limit, usize::MAX, quality, filter, high_res).await
}

/// Encode off the async executor with an explicit maximum edge and JPEG quality (1-100).
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::models) async fn jpeg_with_quality(
    frame: Arc<RgbaImage>,
    limit: u32,
    quality: u8,
) -> Result<String, ModelError> {
    let quality = quality.clamp(1, 100);
    let filter = filter_for_quality(quality);
    encode(frame, limit, usize::MAX, quality, filter, false).await
}

pub(in crate::models) async fn realtime_jpeg(
    frame: Arc<RgbaImage>,
    limit: u32,
) -> Result<String, ModelError> {
    // Allow sharper desktop screenshots so small buttons/tabs stay legible
    // while keeping payloads compact enough for Live WebSocket sessions.
    encode(
        frame,
        limit.max(REALTIME_MIN_EDGE),
        REALTIME_MAX_BYTES,
        DEFAULT_JPEG_QUALITY,
        filter_for_quality(DEFAULT_JPEG_QUALITY),
        false,
    )
    .await
}

fn fit_dimensions(width: u32, height: u32, limit: u32) -> (u32, u32) {
    let ratio = (f64::from(limit) / f64::from(width)).min(f64::from(limit) / f64::from(height));
    let new_w = ((f64::from(width) * ratio).round() as u32).max(1);
    let new_h = ((f64::from(height) * ratio).round() as u32).max(1);
    (new_w, new_h)
}

fn rgba_to_rgb(frame: &RgbaImage) -> RgbImage {
    let mut rgb = Vec::with_capacity(frame.width() as usize * frame.height() as usize * 3);
    for px in frame.as_raw().as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    RgbImage::from_raw(frame.width(), frame.height(), rgb)
        .expect("rgb buffer length matches image dimensions")
}

async fn encode(
    frame: Arc<RgbaImage>,
    limit: u32,
    max_bytes: usize,
    quality: u8,
    filter: FilterType,
    high_res: bool,
) -> Result<String, ModelError> {
    tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let (width, height) = frame.dimensions();
        if width == 0 || height == 0 {
            return Err(ModelError::Protocol("Empty screen capture".into()));
        }
        let mut rgb = if width.max(height) > limit {
            let (new_w, new_h) = fit_dimensions(width, height, limit);
            let resized = image::imageops::resize(frame.as_ref(), new_w, new_h, filter);
            rgba_to_rgb(&resized)
        } else {
            rgba_to_rgb(frame.as_ref())
        };
        let mut bytes = Vec::with_capacity(96 * 1024);
        let mut quality = quality.clamp(1, 100);
        loop {
            bytes.clear();
            JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode_image(&rgb)
                .map_err(|_| ModelError::Protocol("Cannot encode screen capture".into()))?;
            if estimated_base64_upload_bytes(bytes.len()) <= max_bytes {
                if tracing::enabled!(tracing::Level::DEBUG) {
                    let encode_ms = started.elapsed().as_secs_f64() * 1000.0;
                    tracing::debug!(
                        "{}",
                        metrics_line(
                            rgb.width(),
                            rgb.height(),
                            bytes.len(),
                            0,
                            Some(encode_ms),
                            high_res,
                            false,
                        )
                    );
                }
                return Ok(STANDARD.encode(&bytes));
            }
            if quality > 72 {
                quality = quality.saturating_sub(8);
                continue;
            }
            rgb = image::imageops::resize(
                &rgb,
                (rgb.width() * 4 / 5).max(1),
                (rgb.height() * 4 / 5).max(1),
                filter,
            );
        }
    })
    .await
    .map_err(|_| ModelError::Unavailable("Image encoder".into()))?
}

pub fn tool_result(result: ResultMsg) -> Value {
    result.wire_payload()
}

pub(in crate::models) fn pcm(encoded: &str) -> Result<crate::models::Pcm, ModelError> {
    use super::transport::invalid_response;
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid_response())?;
    if !bytes.len().is_multiple_of(2) {
        return Err(invalid_response());
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| i16::from_le_bytes(*s))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;

    #[tokio::test]
    async fn jpeg_encoding_matches_dynamic_image_reference_for_shared_frames() {
        for ((w, h), limit) in [
            ((1920, 1080), 1024),
            ((1080, 1920), 1024),
            ((1366, 768), 1024),
            ((640, 480), 1024),
            ((1, 500), 100),
        ] {
            let raw = RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([
                    ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0xff) as u8,
                    ((x.wrapping_add(y).wrapping_mul(13)) & 0xff) as u8,
                    ((y.wrapping_mul(7)) & 0xff) as u8,
                    255,
                ])
            });
            let shared = Arc::new(raw);
            let _keep_shared = Arc::clone(&shared);

            let actual = jpeg(Arc::clone(&shared), limit).await.unwrap();

            let dyn_img = DynamicImage::ImageRgba8(Arc::unwrap_or_clone(shared));
            let dyn_img = if dyn_img.width().max(dyn_img.height()) > limit {
                dyn_img.resize(limit, limit, FilterType::CatmullRom)
            } else {
                dyn_img
            };
            let rgb = dyn_img.into_rgb8();
            let mut ref_bytes = Vec::new();
            JpegEncoder::new_with_quality(&mut ref_bytes, 88)
                .encode_image(&rgb)
                .unwrap();
            let expected = STANDARD.encode(ref_bytes);

            assert_eq!(actual, expected, "JPEG mismatch for {w}x{h} limit={limit}");
        }
    }

    fn synthetic_frame(width: u32, height: u32) -> Arc<RgbaImage> {
        Arc::new(RgbaImage::from_fn(width, height, |x, y| {
            let fine = ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0xff) as u8;
            let checker = if ((x / 4) + (y / 4)).is_multiple_of(2) {
                220u8
            } else {
                32u8
            };
            image::Rgba([
                fine.wrapping_add(checker / 2),
                ((x.wrapping_add(y).wrapping_mul(13)) & 0xff) as u8,
                ((y.wrapping_mul(7)) ^ checker as u32) as u8,
                255,
            ])
        }))
    }

    #[test]
    fn screenshot_policy_supports_high_res_tier_matches_claude_families() {
        for model in [
            "claude-haiku-5",
            "claude-sonnet-5-20260101",
            "CLAUDE-OPUS-5",
            "fable-5",
            "mythos-5",
            "claude-opus-4-7",
            "anthropic/claude-opus-4.7",
            "opus-4-8",
            "claude-opus-4.8",
        ] {
            assert!(supports_high_res_tier(model), "expected high-res for {model}");
        }
        for model in [
            "",
            "claude-sonnet-4-6",
            "claude-opus-4-6",
            "claude-opus-4.5",
            "claude-haiku-4-5",
            "gpt-5",
        ] {
            assert!(
                !supports_high_res_tier(model),
                "expected standard tier for {model}"
            );
        }
    }

    #[test]
    fn screenshot_policy_width_quality_and_filter_tiers() {
        assert_eq!(width_for(false, "claude-opus-5"), STANDARD_WIDTH);
        assert_eq!(width_for(true, "claude-sonnet-4-6"), STANDARD_WIDTH);
        assert_eq!(width_for(true, "claude-opus-5"), SHARP_WIDTH);
        assert_eq!(width_for(true, "claude-opus-4-7"), SHARP_WIDTH);

        assert_eq!(quality_for(false), STANDARD_JPEG_QUALITY);
        assert_eq!(quality_for(true), HIGH_RES_JPEG_QUALITY);

        assert_eq!(filter_for_quality(STANDARD_JPEG_QUALITY), FilterType::Triangle);
        assert_eq!(filter_for_quality(70), FilterType::Triangle);
        assert_eq!(filter_for_quality(71), FilterType::CatmullRom);
        assert_eq!(filter_for_quality(HIGH_RES_JPEG_QUALITY), FilterType::CatmullRom);
    }

    #[test]
    fn screenshot_policy_estimates_tokens_and_base64_size() {
        assert_eq!(estimated_image_tokens(0, 100), 0);
        assert_eq!(estimated_image_tokens(100, 0), 0);
        assert_eq!(estimated_image_tokens(28, 28), 1);
        assert_eq!(estimated_image_tokens(29, 28), 2);
        assert_eq!(estimated_image_tokens(1280, 720), 46 * 26);
        assert_eq!(estimated_image_tokens(1920, 1080), 69 * 39);

        assert_eq!(estimated_base64_upload_bytes(0), 0);
        assert_eq!(estimated_base64_upload_bytes(1), 4);
        assert_eq!(estimated_base64_upload_bytes(2), 4);
        assert_eq!(estimated_base64_upload_bytes(3), 4);
        assert_eq!(estimated_base64_upload_bytes(4), 8);
        assert_eq!(estimated_base64_upload_bytes(1024), 1368);
    }

    #[test]
    fn screenshot_policy_metrics_line_formats_all_states() {
        assert_eq!(
            metrics_line(1280, 720, 1536, 42, Some(12.5), false, false),
            "Screenshot 1280x720 px, capture 42 ms, encode 13 ms, 2 KB, about 1196 image tokens"
        );
        assert_eq!(
            metrics_line(1920, 1080, 20480, 99, None, true, true),
            "Screenshot 1920x1080 px, reused, encode cached, 20 KB, about 2691 image tokens, high-res"
        );
    }

    #[tokio::test]
    async fn jpeg_adaptive_standard_is_smaller_than_sharp() {
        let frame = synthetic_frame(2560, 1440);
        let standard = jpeg_adaptive(Arc::clone(&frame), false, "claude-opus-5")
            .await
            .unwrap();
        let sharp = jpeg_adaptive(Arc::clone(&frame), true, "claude-opus-5")
            .await
            .unwrap();

        let standard_bytes = STANDARD.decode(&standard).unwrap();
        let sharp_bytes = STANDARD.decode(&sharp).unwrap();
        let standard_img =
            image::load_from_memory_with_format(&standard_bytes, image::ImageFormat::Jpeg).unwrap();
        let sharp_img =
            image::load_from_memory_with_format(&sharp_bytes, image::ImageFormat::Jpeg).unwrap();

        assert_eq!((standard_img.width(), standard_img.height()), (1280, 720));
        assert_eq!((sharp_img.width(), sharp_img.height()), (1920, 1080));
        assert!(
            standard.len() < sharp.len(),
            "expected standard payload ({}) < sharp payload ({})",
            standard.len(),
            sharp.len()
        );
    }

    #[tokio::test]
    async fn jpeg_with_quality_respects_quality_and_clamps() {
        let frame = synthetic_frame(1280, 720);
        let low = jpeg_with_quality(Arc::clone(&frame), 1280, STANDARD_JPEG_QUALITY)
            .await
            .unwrap();
        let high = jpeg_with_quality(Arc::clone(&frame), 1280, DEFAULT_JPEG_QUALITY)
            .await
            .unwrap();
        let clamped = jpeg_with_quality(Arc::clone(&frame), 640, 0).await.unwrap();

        let clamped_bytes = STANDARD.decode(&clamped).unwrap();
        let clamped_img =
            image::load_from_memory_with_format(&clamped_bytes, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((clamped_img.width(), clamped_img.height()), (640, 360));
        assert!(
            low.len() < high.len(),
            "expected q{STANDARD_JPEG_QUALITY} payload ({}) < q{DEFAULT_JPEG_QUALITY} payload ({})",
            low.len(),
            high.len()
        );
    }
}
