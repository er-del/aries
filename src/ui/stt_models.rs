//! Local on-device speech-to-text model catalog and real streaming downloader.
//! Stores weights under `%LOCALAPPDATA%\Aries\models\stt\<slug>\`.
//! Supports checking disk state, real HTTP download with progress/cancel, removal,
//! and honest detection of whether a local Python STT runtime is available.
//!
//! Model lineup adapted from Freefall (MIT License, Copyright (c) 2026 Freefall contributors).

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::StreamExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Default local loopback OpenAI-compatible STT endpoint (e.g. faster-whisper / whisper.cpp / speaches).
pub const DEFAULT_LOCAL_STT_ENDPOINT: &str = "http://127.0.0.1:8080/v1";

/// Environment variable allowing the user to override the local loopback STT endpoint.
pub const LOCAL_STT_ENDPOINT_ENV: &str = "ARIES_LOCAL_STT_URL";

/// Return `true` only when `raw` is an `http`/`https` URL targeting localhost/loopback.
pub fn is_loopback_url(raw: &str) -> bool {
    crate::models::speech::is_loopback_endpoint(raw)
}

/// Resolve the local STT loopback endpoint from an explicit override or `ARIES_LOCAL_STT_URL`.
/// Rejects non-loopback URLs so local-mode audio never silently leaves the PC.
/// Returns `Ok(None)` when neither override is set (callers can fall back to `DEFAULT_LOCAL_STT_ENDPOINT`).
pub fn resolve_local_stt_endpoint(explicit: Option<&str>) -> Result<Option<String>, String> {
    let raw = explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var(LOCAL_STT_ENDPOINT_ENV)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    let Some(url) = raw else {
        return Ok(None);
    };
    if !is_loopback_url(&url) {
        return Err(format!(
            "Local STT endpoint must be a loopback http/https URL (127.0.0.1, localhost, or ::1): {url}"
        ));
    }
    Ok(Some(url))
}

/// Map a local STT catalog ID (or empty string) to the in-process `sherpa-onnx` model ID.
pub fn local_stt_model_id_for_spec(id: &str) -> &'static str {
    match id.trim() {
        "parakeet:v2" | "" => "parakeet-tdt-0.6b-v2",
        "parakeet:v3" => "parakeet-tdt-0.6b-v3",
        "canary:180m-flash" => "canary-180m-flash",
        "whisper:small" => "whisper-small",
        "whisper:turbo" => "whisper-large-v3-turbo",
        "tinyasr:en-es-it-pt" => "tinyasr-en-es-it-pt",
        _ => "parakeet-tdt-0.6b-v2",
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LocalSttModelSpec {
    pub id: &'static str,
    pub slug: &'static str,
    pub name: &'static str,
    pub size_label: &'static str,
    pub note: &'static str,
    pub recommended: bool,
    /// Official direct download URL for the primary model archive/weights.
    pub download_url: &'static str,
    pub filename: &'static str,
    /// Hugging Face hub cache folder name (`models--<org>--<repo>`) for auto-discovery.
    pub hf_cache_dir: &'static str,
    /// Optional legacy `~/.cache/whisper/<file>` filename.
    pub whisper_cache_file: Option<&'static str>,
}

pub const LOCAL_STT_MODELS: &[LocalSttModelSpec] = &[
    LocalSttModelSpec {
        id: "parakeet:v2",
        slug: "parakeet-v2",
        name: "Parakeet v2 (English, Default)",
        size_label: "661 MB",
        note: "Default. Complete 4-file sherpa-onnx pack (encoder, decoder, joiner, tokens). Runs offline in-process.",
        recommended: true,
        download_url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/1ab9323565ddb038682214b292f588070a538ce2/encoder.int8.onnx",
        filename: "encoder.int8.onnx",
        hf_cache_dir: "models--csukuangfj--sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
        whisper_cache_file: None,
    },
    LocalSttModelSpec {
        id: "parakeet:v3",
        slug: "parakeet-v3",
        name: "Parakeet v3 (Multilingual)",
        size_label: "670 MB",
        note: "Complete 4-file sherpa-onnx pack (25 European languages). Runs offline in-process.",
        recommended: false,
        download_url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/encoder.int8.onnx",
        filename: "encoder.int8.onnx",
        hf_cache_dir: "models--csukuangfj--sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
        whisper_cache_file: None,
    },
    LocalSttModelSpec {
        id: "canary:180m-flash",
        slug: "canary-180m-flash",
        name: "Canary 180M Flash",
        size_label: "580 MB",
        note: "Fastest; English, French, German, or Spanish.",
        recommended: false,
        download_url: "https://huggingface.co/istupakov/canary-180m-flash-onnx/resolve/main/encoder-model.int8.onnx",
        filename: "encoder-model.int8.onnx",
        hf_cache_dir: "models--istupakov--canary-180m-flash-onnx",
        whisper_cache_file: None,
    },
    LocalSttModelSpec {
        id: "whisper:small",
        slug: "whisper-small",
        name: "Whisper Small",
        size_label: "250 MB",
        note: "Smallest download, 99 languages.",
        recommended: false,
        download_url: "https://huggingface.co/Systran/faster-whisper-small/resolve/main/model.bin",
        filename: "model.bin",
        hf_cache_dir: "models--Systran--faster-whisper-small",
        whisper_cache_file: Some("small.pt"),
    },
    LocalSttModelSpec {
        id: "whisper:turbo",
        slug: "whisper-turbo",
        name: "Whisper Turbo",
        size_label: "1.1 GB",
        note: "Most accurate Whisper model, 99 languages.",
        recommended: false,
        download_url: "https://huggingface.co/Systran/faster-whisper-large-v3-turbo/resolve/main/model.bin",
        filename: "model.bin",
        hf_cache_dir: "models--Systran--faster-whisper-large-v3-turbo",
        whisper_cache_file: Some("large-v3-turbo.pt"),
    },
    LocalSttModelSpec {
        id: "tinyasr:en-es-it-pt",
        slug: "tinyasr-en-es-it-pt",
        name: "TinyASR (EN/ES/IT/PT)",
        size_label: "31 MB",
        note: "Telegram INT4 model (Apache-2.0, Hugging Face). Downloads pack; live inference needs tinyasr Rust runtime.",
        recommended: false,
        download_url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-es-it-pt.tzf.gz",
        filename: "en-es-it-pt.tzf.gz",
        hf_cache_dir: "models--TelegramMessenger--TinyASR",
        whisper_cache_file: None,
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SttInstallState {
    Missing,
    Partial(u64),
    Downloading(u8),
    Ready,
    Failed(String),
}

impl SttInstallState {
    pub fn label(&self) -> String {
        match self {
            Self::Missing => "Not downloaded".into(),
            Self::Partial(bytes) => {
                let mb = (*bytes / (1024 * 1024)).max(1);
                format!("Partial ({mb} MB) — click Resume")
            }
            Self::Downloading(pct) => format!("Downloading {pct}%"),
            Self::Ready => "Installed".into(),
            Self::Failed(msg) => format!("Failed: {msg}"),
        }
    }
}

pub fn stt_models_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Aries").join("models").join("stt")
}

pub fn find_spec(id: &str) -> Option<&'static LocalSttModelSpec> {
    LOCAL_STT_MODELS.iter().find(|m| m.id == id)
}

pub fn model_dir(spec: &LocalSttModelSpec) -> PathBuf {
    stt_models_root().join(spec.slug)
}

pub fn model_file(spec: &LocalSttModelSpec) -> PathBuf {
    model_dir(spec).join(spec.filename)
}

/// Smallest file we ever accept as a model, even when the catalog label is tiny.
const MIN_MODEL_BYTES: u64 = 1024 * 1024;
/// Bytes inspected to reject HTML/JSON/text error bodies and wrong archives.
const MODEL_HEAD_BYTES: usize = 256;

/// Parse catalog size labels such as `670 MB` or `1.1 GB` into an approximate
/// byte count used as a lower bound for truncation checks.
fn parse_size_label(label: &str) -> Option<u64> {
    let mut parts = label.split_whitespace();
    let value: f64 = parts.next()?.parse().ok()?;
    let unit = parts.next()?.to_ascii_uppercase();
    let scale = match unit.as_str() {
        "KB" => 1024.0,
        "MB" => 1024.0 * 1024.0,
        "GB" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((value * scale) as u64)
}

/// Minimum plausible size for a spec: half its catalog label (labels are
/// approximate) and never below `MIN_MODEL_BYTES`.
fn min_model_bytes(spec: &LocalSttModelSpec) -> u64 {
    parse_size_label(spec.size_label)
        .map(|bytes| bytes / 2)
        .unwrap_or(MIN_MODEL_BYTES)
        .max(MIN_MODEL_BYTES)
}

/// Return a reason when the leading bytes look like an error page or wrong
/// archive rather than model weights.
fn bad_model_content(head: &[u8], spec: &LocalSttModelSpec) -> Option<&'static str> {
    if head.is_empty() {
        return Some("file is empty");
    }
    if spec.filename.ends_with(".gz") {
        if head.len() < 2 || head[0] != 0x1f || head[1] != 0x8b {
            return Some("file is not a gzip archive");
        }
        return None;
    }
    let text = String::from_utf8_lossy(head);
    let trimmed = text
        .trim_start_matches('\u{feff}')
        .trim_start_matches(char::is_whitespace);
    if trimmed.starts_with('<') || trimmed.starts_with('{') || trimmed.starts_with('[') {
        return Some("downloaded an HTML/JSON error page instead of model weights");
    }
    // Binary weights start with non-text bytes; an all-printable prefix is a
    // text error body (for example "Entry not found").
    let sample = &head[..head.len().min(64)];
    if sample
        .iter()
        .all(|b| b.is_ascii_graphic() || matches!(b, b' ' | b'\r' | b'\n' | b'\t'))
    {
        return Some("downloaded a text response instead of model weights");
    }
    None
}

fn read_head(path: &Path) -> Result<Vec<u8>, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("Could not open model file: {e}"))?;
    let mut head = vec![0u8; MODEL_HEAD_BYTES];
    let read = file
        .read(&mut head)
        .map_err(|e| format!("Could not read model file: {e}"))?;
    head.truncate(read);
    Ok(head)
}

/// Validate a finished (or resumable) model file: regular file, plausible size,
/// and binary content that is not an error page.
fn validate_model_file(path: &Path, spec: &LocalSttModelSpec) -> Result<u64, String> {
    let meta = fs::metadata(path).map_err(|e| format!("Could not read model file: {e}"))?;
    if !meta.is_file() {
        return Err("model path is not a file".into());
    }
    let len = meta.len();
    let min = min_model_bytes(spec);
    if len < min {
        return Err(format!(
            "file is too small ({len} bytes; expected at least {min})"
        ));
    }
    let head = read_head(path)?;
    if let Some(reason) = bad_model_content(&head, spec) {
        return Err(reason.into());
    }
    Ok(len)
}

/// Check the leading bytes of an existing `.part` file before trusting it for
/// an HTTP Range resume. Partial size is allowed to be small.
fn validate_part_head(path: &Path, spec: &LocalSttModelSpec) -> Result<(), String> {
    let head = read_head(path)?;
    if let Some(reason) = bad_model_content(&head, spec) {
        return Err(reason.into());
    }
    Ok(())
}

/// Extract the total length from a `Content-Range: bytes a-b/total` header.
fn content_range_total(value: &str) -> Option<u64> {
    let (_, total) = value.trim().rsplit_once('/')?;
    let total = total.trim();
    if total == "*" {
        return None;
    }
    total.parse().ok()
}

/// Response types that never carry model weights.
fn is_error_content_type(value: &str) -> bool {
    let media = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches!(
        media.as_str(),
        "text/html"
            | "application/xhtml+xml"
            | "application/json"
            | "text/plain"
            | "application/xml"
            | "text/xml"
    )
}

/// Single pinned file inside a complete `sherpa-onnx` transducer model pack.
#[derive(Clone, Copy, Debug)]
pub struct PinnedPackFile {
    pub filename: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub url: &'static str,
}

pub const PARAKEET_V2_PACK: &[PinnedPackFile] = &[
    PinnedPackFile {
        filename: "encoder.int8.onnx",
        bytes: 652_184_296,
        sha256: "a32b12d17bbbc309d0686fbbcc2987b5e9b8333a7da83fa6b089f0a2acd651ab",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/1ab9323565ddb038682214b292f588070a538ce2/encoder.int8.onnx",
    },
    PinnedPackFile {
        filename: "decoder.int8.onnx",
        bytes: 7_257_753,
        sha256: "b6bb64963457237b900e496ee9994b59294526439fbcc1fecf705b31a15c6b4e",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/1ab9323565ddb038682214b292f588070a538ce2/decoder.int8.onnx",
    },
    PinnedPackFile {
        filename: "joiner.int8.onnx",
        bytes: 1_739_080,
        sha256: "7946164367946e7f9f29a122407c3252b680dbae9a51343eb2488d057c3c43d2",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/1ab9323565ddb038682214b292f588070a538ce2/joiner.int8.onnx",
    },
    PinnedPackFile {
        filename: "tokens.txt",
        bytes: 9_384,
        sha256: "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/1ab9323565ddb038682214b292f588070a538ce2/tokens.txt",
    },
];

pub const PARAKEET_V3_PACK: &[PinnedPackFile] = &[
    PinnedPackFile {
        filename: "encoder.int8.onnx",
        bytes: 652_184_281,
        sha256: "acfc2b4456377e15d04f0243af540b7fe7c992f8d898d751cf134c3a55fd2247",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/encoder.int8.onnx",
    },
    PinnedPackFile {
        filename: "decoder.int8.onnx",
        bytes: 11_845_275,
        sha256: "179e50c43d1a9de79c8a24149a2f9bac6eb5981823f2a2ed88d655b24248db4e",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/decoder.int8.onnx",
    },
    PinnedPackFile {
        filename: "joiner.int8.onnx",
        bytes: 6_355_277,
        sha256: "3164c13fc2821009440d20fcb5fdc78bff28b4db2f8d0f0b329101719c0948b3",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/joiner.int8.onnx",
    },
    PinnedPackFile {
        filename: "tokens.txt",
        bytes: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/tokens.txt",
    },
];

/// Return the pinned 4-file `sherpa-onnx` pack for a model ID, if supported in-process.
pub fn pinned_pack_for_model(id: &str) -> Option<&'static [PinnedPackFile]> {
    match id.trim() {
        "parakeet:v2" | "parakeet-tdt-0.6b-v2" => Some(PARAKEET_V2_PACK),
        "parakeet:v3" | "parakeet-tdt-0.6b-v3" => Some(PARAKEET_V3_PACK),
        _ => None,
    }
}

/// Compute lowercase hex SHA-256 of a file using streaming reads.
pub fn file_sha256_hex(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Read error on {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    let digest = ctx.finish();
    Ok(digest.as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// Verify every file in a `sherpa-onnx` pack exists, matches its exact byte length and
/// SHA-256 checksum, AND passes an in-process smoke-test decode before marking Installed.
pub fn verify_pack_ready(dir: &Path, pack: &[PinnedPackFile]) -> Result<(), String> {
    for entry in pack {
        let path = dir.join(entry.filename);
        let meta = fs::metadata(&path)
            .map_err(|_| format!("Missing required model file: {}", entry.filename))?;
        if !meta.is_file() || meta.len() != entry.bytes {
            return Err(format!(
                "File size mismatch for {} (got {} bytes, expected {})",
                entry.filename,
                meta.len(),
                entry.bytes
            ));
        }
        let actual_sha = file_sha256_hex(&path)?;
        if !actual_sha.eq_ignore_ascii_case(entry.sha256) {
            return Err(format!("SHA-256 checksum mismatch for {}", entry.filename));
        }
    }
    crate::models::speech::local_sherpa::smoke_test_model_pack(dir)?;
    Ok(())
}

pub fn check_installed(spec: &LocalSttModelSpec) -> SttInstallState {
    let dir = model_dir(spec);
    if let Some(pack) = pinned_pack_for_model(spec.id) {
        if verify_pack_ready(&dir, pack).is_ok() {
            return SttInstallState::Ready;
        }
        let part = dir.join(format!("{}.part", spec.filename));
        if let Ok(meta) = fs::metadata(part)
            && meta.is_file()
            && meta.len() > 0
        {
            return SttInstallState::Partial(meta.len());
        }
        return SttInstallState::Missing;
    }
    // Non-sherpa packs (e.g. single-file TinyASR .tzf.gz or Whisper .bin without runtime)
    // must NOT be falsely reported as Installed for in-process STT.
    let part = dir.join(format!("{}.part", spec.filename));
    if let Ok(meta) = fs::metadata(part)
        && meta.is_file()
        && meta.len() > 0
    {
        return SttInstallState::Partial(meta.len());
    }
    SttInstallState::Missing
}

/// Remove a downloaded model directory cleanly.
pub fn remove_model(id: &str) -> Result<(), String> {
    let spec = find_spec(id).ok_or_else(|| format!("Unknown speech model: {id}"))?;
    let dir = model_dir(spec);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("Could not remove {}: {e}", spec.name))?;
    }
    Ok(())
}

/// Probe whether Python and any supported local STT package (`faster_whisper`, `onnx_asr`, `whisper`) exist.
pub fn detect_python_stt_runtime() -> (bool, String) {
    let candidates: &[&str] = if cfg!(windows) {
        &["python.exe", "py.exe", "python"]
    } else {
        &["python3", "python"]
    };
    for exe in candidates {
        let mut cmd = Command::new(exe);
        cmd.args([
            "-I",
            "-c",
            "import sys; mods=[m for m in ('faster_whisper','onnx_asr','whisper') if __import__('importlib.util').util.find_spec(m)]; print(f'{sys.version_info.major}.{sys.version_info.minor}|' + ','.join(mods))",
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Ok(out) = cmd.output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let (ver, mods) = text.split_once('|').unwrap_or((&text, ""));
            if mods.is_empty() {
                return (
                    false,
                    format!(
                        "Python {ver} found. Install faster-whisper or onnx-asr to run local STT."
                    ),
                );
            }
            return (true, format!("Python {ver} ready ({mods})"));
        }
    }
    (
        false,
        "Python 3.12/3.13 not found. Downloads still save to disk for local STT setup.".into(),
    )
}

/// Default local STT model ID (pinned per refactor decision).
pub const DEFAULT_LOCAL_STT_MODEL_ID: &str = "parakeet:v2";

/// Stream-download a complete speech model pack into `%LOCALAPPDATA%\Aries\models\stt\<slug>\`.
/// For `sherpa-onnx` transducer packs (`parakeet:v2`, `parakeet:v3`), downloads ALL 4 pinned files
/// (`encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt`), verifies byte sizes
/// and SHA-256 checksums, and runs an in-process smoke-test decode before returning `Ok`.
pub fn download_model_blocking<F>(
    id: &str,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u8),
{
    let spec = find_spec(id).ok_or_else(|| format!("Unknown speech model: {id}"))?;
    let dir = model_dir(spec);
    if let Some(pack) = pinned_pack_for_model(spec.id) {
        fs::create_dir_all(&dir).map_err(|e| format!("Could not create model folder: {e}"))?;
        let total_bytes: u64 = pack.iter().map(|f| f.bytes).sum::<u64>().max(1);
        let mut done_bytes: u64 = 0;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("Async runtime error: {e}"))?;
        let client = reqwest::Client::builder()
            .user_agent("Aries/0.1 (local-stt-downloader)")
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;
        for entry in pack {
            if cancel.load(Ordering::Acquire) {
                return Err("Download cancelled.".into());
            }
            let final_path = dir.join(entry.filename);
            let already_valid = fs::metadata(&final_path)
                .is_ok_and(|m| m.is_file() && m.len() == entry.bytes)
                && file_sha256_hex(&final_path)
                    .is_ok_and(|sha| sha.eq_ignore_ascii_case(entry.sha256));
            if already_valid {
                done_bytes = done_bytes.saturating_add(entry.bytes);
                let pct = ((done_bytes.saturating_mul(100)) / total_bytes).min(99) as u8;
                on_progress(pct);
                continue;
            }
            let part_path = dir.join(format!("{}.part", entry.filename));
            rt.block_on(async {
                let resp = client
                    .get(entry.url)
                    .send()
                    .await
                    .map_err(|e| format!("Download failed for {}: {e}", entry.filename))?;
                if !resp.status().is_success() {
                    return Err(format!(
                        "HTTP {} while downloading {}",
                        resp.status().as_u16(),
                        entry.filename
                    ));
                }
                let mut file = fs::File::create(&part_path)
                    .map_err(|e| format!("Could not create {}: {e}", part_path.display()))?;
                let mut stream = resp.bytes_stream();
                while let Some(chunk) = stream.next().await {
                    if cancel.load(Ordering::Acquire) {
                        let _ = fs::remove_file(&part_path);
                        return Err("Download cancelled.".into());
                    }
                    let bytes =
                        chunk.map_err(|e| format!("Stream error on {}: {e}", entry.filename))?;
                    file.write_all(&bytes)
                        .map_err(|e| format!("Write error on {}: {e}", entry.filename))?;
                    done_bytes = done_bytes.saturating_add(bytes.len() as u64);
                    let pct = ((done_bytes.saturating_mul(100)) / total_bytes).min(99) as u8;
                    on_progress(pct);
                }
                file.flush()
                    .map_err(|e| format!("Flush error on {}: {e}", entry.filename))?;
                Ok::<(), String>(())
            })?;
            let actual_len = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
            if actual_len != entry.bytes {
                let _ = fs::remove_file(&part_path);
                return Err(format!(
                    "Size mismatch for {} (got {actual_len} bytes, expected {})",
                    entry.filename, entry.bytes
                ));
            }
            let actual_sha = file_sha256_hex(&part_path)?;
            if !actual_sha.eq_ignore_ascii_case(entry.sha256) {
                let _ = fs::remove_file(&part_path);
                return Err(format!("SHA-256 mismatch for {}", entry.filename));
            }
            fs::rename(&part_path, &final_path)
                .map_err(|e| format!("Could not finalize {}: {e}", entry.filename))?;
        }
        verify_pack_ready(&dir, pack)?;
        on_progress(100);
        return Ok(dir);
    }
    download_into(&dir, spec, cancel, on_progress)
}

/// Stream one catalog file into `dir` via a `.part` temp file, validating the
/// partial before resume and the full file before it is renamed into place.
fn download_into<F>(
    dir: &Path,
    spec: &LocalSttModelSpec,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u8),
{
    fs::create_dir_all(dir).map_err(|e| format!("Could not create model folder: {e}"))?;
    let final_path = dir.join(spec.filename);
    let part_path = dir.join(format!("{}.part", spec.filename));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Async runtime error: {e}"))?;

    let result = rt.block_on(async {
        let client = reqwest::Client::builder()
            .user_agent("Aries/0.1 (local-stt-downloader)")
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;
        let mut resume_from = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        if resume_from > 0 && validate_part_head(&part_path, spec).is_err() {
            // Never resume from a saved error page or wrong archive.
            let _ = fs::remove_file(&part_path);
            resume_from = 0;
        }
        let mut req = client.get(spec.download_url);
        if resume_from > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={resume_from}-"));
        }
        let mut resp = req
            .send()
            .await
            .map_err(|e| format!("Download failed: {e}"))?;
        if resume_from > 0 && resp.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            // The server rejected our stored partial; discard it and restart once.
            let _ = fs::remove_file(&part_path);
            resume_from = 0;
            resp = client
                .get(spec.download_url)
                .send()
                .await
                .map_err(|e| format!("Download failed: {e}"))?;
        }
        let status = resp.status();
        let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
        if !status.is_success() && !resumed {
            return Err(format!("Server returned HTTP {}", status.as_u16()));
        }
        if let Some(content_type) = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            && is_error_content_type(content_type)
        {
            return Err(format!(
                "Server returned {content_type} instead of a model download"
            ));
        }
        let start_offset = if resumed { resume_from } else { 0 };
        let total = if resumed {
            resp.headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(content_range_total)
                .or_else(|| {
                    resp.content_length()
                        .map(|c| c.saturating_add(start_offset))
                })
                .unwrap_or(0)
        } else {
            resp.content_length().unwrap_or(0)
        };
        let mut file = if resumed {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&part_path)
                .map_err(|e| format!("Could not open temp file to resume: {e}"))?
        } else {
            fs::File::create(&part_path).map_err(|e| format!("Could not create temp file: {e}"))?
        };
        let mut downloaded: u64 = start_offset;
        let mut last_pct: u8 = 255;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Acquire) {
                return Err("Cancelled (partial file kept for resume)".into());
            }
            let bytes = chunk.map_err(|e| format!("Download interrupted: {e}"))?;
            file.write_all(&bytes)
                .map_err(|e| format!("Disk write error: {e}"))?;
            downloaded += bytes.len() as u64;
            if let Some(ratio) = downloaded.saturating_mul(100).checked_div(total) {
                let pct = ratio.min(100) as u8;
                if pct != last_pct {
                    last_pct = pct;
                    on_progress(pct);
                }
            }
        }
        file.flush().map_err(|e| format!("Disk flush error: {e}"))?;
        drop(file);
        if total > 0 && downloaded != total {
            return Err(format!(
                "Download incomplete ({downloaded} of {total} bytes; partial file kept for resume)"
            ));
        }
        if let Err(reason) = validate_model_file(&part_path, spec) {
            let _ = fs::remove_file(&part_path);
            return Err(format!("Downloaded file failed validation: {reason}"));
        }
        fs::rename(&part_path, &final_path)
            .map_err(|e| format!("Could not finalize downloaded model: {e}"))?;
        Ok::<PathBuf, String>(final_path)
    });

    // Keep `.part` on interruption/cancel so the next click resumes instead of losing progress.
    result
}

pub fn format_model_dir(path: &Path) -> String {
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_contains_expected_speech_models() {
        let ids: Vec<&str> = LOCAL_STT_MODELS.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            vec![
                "parakeet:v2",
                "parakeet:v3",
                "canary:180m-flash",
                "whisper:small",
                "whisper:turbo",
                "tinyasr:en-es-it-pt"
            ]
        );
        assert!(find_spec("parakeet:v2").unwrap().recommended);
        let tiny = find_spec("tinyasr:en-es-it-pt").unwrap();
        assert!(tiny.download_url.contains("TelegramMessenger/TinyASR"));
    }

    #[test]
    fn partial_state_label_reports_megabytes_for_resume() {
        assert_eq!(
            SttInstallState::Partial(282_270_352).label(),
            "Partial (269 MB) — click Resume"
        );
        assert_eq!(
            SttInstallState::Partial(512).label(),
            "Partial (1 MB) — click Resume"
        );
        assert_eq!(SttInstallState::Missing.label(), "Not downloaded");
        assert_eq!(SttInstallState::Ready.label(), "Installed");
    }

    #[test]
    fn local_stt_endpoint_accepts_only_loopback_urls() {
        assert!(is_loopback_url("http://127.0.0.1:8080/v1"));
        assert!(is_loopback_url("http://localhost:8000/v1"));
        assert!(is_loopback_url("http://[::1]:8080/v1"));
        assert!(!is_loopback_url("https://api.openai.com/v1"));
        assert!(!is_loopback_url("http://192.168.1.5:8080/v1"));
        assert!(!is_loopback_url("ws://127.0.0.1:8080/v1"));
        assert_eq!(
            resolve_local_stt_endpoint(Some("http://127.0.0.1:9000/v1"))
                .unwrap()
                .as_deref(),
            Some("http://127.0.0.1:9000/v1")
        );
        assert!(resolve_local_stt_endpoint(Some("https://api.openai.com/v1")).is_err());
    }

    #[test]
    fn local_stt_model_id_maps_catalog_specs_and_defaults() {
        assert_eq!(
            local_stt_model_id_for_spec("parakeet:v2"),
            "parakeet-tdt-0.6b-v2"
        );
        assert_eq!(
            local_stt_model_id_for_spec("parakeet:v3"),
            "parakeet-tdt-0.6b-v3"
        );
        assert_eq!(
            local_stt_model_id_for_spec("whisper:small"),
            "whisper-small"
        );
        assert_eq!(
            local_stt_model_id_for_spec("whisper:turbo"),
            "whisper-large-v3-turbo"
        );
        assert_eq!(local_stt_model_id_for_spec(""), "parakeet-tdt-0.6b-v2");
        assert_eq!(
            local_stt_model_id_for_spec("unknown"),
            "parakeet-tdt-0.6b-v2"
        );
    }

    fn test_spec(filename: &'static str, url: &'static str) -> LocalSttModelSpec {
        LocalSttModelSpec {
            id: "test:model",
            slug: "test-model",
            name: "Test model",
            size_label: "2 MB",
            note: "",
            recommended: false,
            download_url: url,
            filename,
            hf_cache_dir: "models--test--model",
            whisper_cache_file: None,
        }
    }

    fn test_payload() -> Vec<u8> {
        (0..1_100_000usize).map(|i| (i % 251) as u8).collect()
    }

    fn http_response(status: &str, headers: &[(&str, String)], body: &[u8]) -> Vec<u8> {
        let mut head = format!("HTTP/1.1 {status}\r\n");
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("Connection: close\r\n\r\n");
        let mut out = head.into_bytes();
        out.extend_from_slice(body);
        out
    }

    /// Serve one loopback HTTP request, handing its Range header to `handler`.
    fn serve_once(
        handler: impl FnOnce(&str) -> Vec<u8> + Send + 'static,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut range = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                if line.to_ascii_lowercase().starts_with("range:") {
                    range = line.trim().to_ascii_lowercase();
                }
            }
            let response = handler(&range);
            let mut stream = stream;
            let _ = stream.write_all(&response);
            let _ = stream.flush();
        });
        (format!("http://{addr}/weights"), handle)
    }

    fn leak_url(url: String) -> &'static str {
        Box::leak(url.into_boxed_str())
    }

    #[test]
    fn validation_rejects_error_pages_truncation_and_wrong_archives() {
        let dir = tempfile::tempdir().unwrap();
        let spec = test_spec("weights.onnx", "http://127.0.0.1:1/x");
        let payload = test_payload();

        let good = dir.path().join("good.onnx");
        fs::write(&good, &payload).unwrap();
        assert_eq!(
            validate_model_file(&good, &spec).unwrap(),
            payload.len() as u64
        );
        assert!(validate_part_head(&good, &spec).is_ok());

        let html = dir.path().join("html.onnx");
        let mut body = b"  <html><body>404 Not Found</body></html>".to_vec();
        body.resize(payload.len(), b' ');
        fs::write(&html, &body).unwrap();
        assert!(validate_model_file(&html, &spec).is_err());
        assert!(validate_part_head(&html, &spec).is_err());

        let json = dir.path().join("json.onnx");
        let mut body = b"{\"error\":\"Entry not found\"}".to_vec();
        body.resize(payload.len(), b' ');
        fs::write(&json, &body).unwrap();
        assert!(validate_model_file(&json, &spec).is_err());

        let text = dir.path().join("text.onnx");
        let mut body = b"Entry not found for url".to_vec();
        body.resize(payload.len(), b'a');
        fs::write(&text, &body).unwrap();
        assert!(validate_model_file(&text, &spec).is_err());

        let truncated = dir.path().join("truncated.onnx");
        fs::write(&truncated, &payload[..1024]).unwrap();
        assert!(validate_model_file(&truncated, &spec).is_err());

        let gz_spec = test_spec("weights.gz", "http://127.0.0.1:1/x");
        let not_gz = dir.path().join("not.gz");
        fs::write(&not_gz, &payload).unwrap();
        assert!(validate_model_file(&not_gz, &gz_spec).is_err());
        let mut gz = vec![0x1f, 0x8b, 0x08, 0x00];
        gz.resize(payload.len(), 7);
        let good_gz = dir.path().join("good.gz");
        fs::write(&good_gz, &gz).unwrap();
        assert!(validate_model_file(&good_gz, &gz_spec).is_ok());
    }

    #[test]
    fn download_into_finalizes_valid_file() {
        let dir = tempfile::tempdir().unwrap();
        let payload = test_payload();
        let body = payload.clone();
        let (url, server) = serve_once(move |range| {
            assert!(
                range.is_empty(),
                "fresh download must not send Range: {range}"
            );
            http_response(
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream".into()),
                    ("Content-Length", body.len().to_string()),
                ],
                &body,
            )
        });
        let spec = test_spec("weights.onnx", leak_url(url));
        let final_path =
            download_into(dir.path(), &spec, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        server.join().unwrap();
        assert_eq!(final_path, dir.path().join("weights.onnx"));
        assert_eq!(fs::read(&final_path).unwrap(), payload);
        assert!(!dir.path().join("weights.onnx.part").exists());
    }

    #[test]
    fn download_into_resumes_valid_partial_with_range() {
        let dir = tempfile::tempdir().unwrap();
        let payload = test_payload();
        let split = 500_000usize;
        fs::write(dir.path().join("weights.onnx.part"), &payload[..split]).unwrap();
        let body = payload.clone();
        let (url, server) = serve_once(move |range| {
            assert_eq!(range, format!("range: bytes={split}-"));
            http_response(
                "206 Partial Content",
                &[
                    ("Content-Type", "application/octet-stream".into()),
                    (
                        "Content-Range",
                        format!("bytes {split}-{}/{}", body.len() - 1, body.len()),
                    ),
                    ("Content-Length", (body.len() - split).to_string()),
                ],
                &body[split..],
            )
        });
        let spec = test_spec("weights.onnx", leak_url(url));
        let final_path =
            download_into(dir.path(), &spec, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&final_path).unwrap(), payload);
    }

    #[test]
    fn download_into_discards_error_page_partial_and_restarts() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("weights.onnx.part"),
            b"<html><body>rate limited</body></html>",
        )
        .unwrap();
        let payload = test_payload();
        let body = payload.clone();
        let (url, server) = serve_once(move |range| {
            assert!(
                range.is_empty(),
                "bogus partial must not be resumed: {range}"
            );
            http_response(
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream".into()),
                    ("Content-Length", body.len().to_string()),
                ],
                &body,
            )
        });
        let spec = test_spec("weights.onnx", leak_url(url));
        let final_path =
            download_into(dir.path(), &spec, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&final_path).unwrap(), payload);
    }

    #[test]
    fn download_into_rejects_error_content_type_and_truncated_body() {
        let dir = tempfile::tempdir().unwrap();
        let (url, server) = serve_once(move |_| {
            http_response(
                "200 OK",
                &[
                    ("Content-Type", "text/html; charset=utf-8".into()),
                    ("Content-Length", "27".into()),
                ],
                b"<html>forbidden</html>",
            )
        });
        let spec = test_spec("weights.onnx", leak_url(url));
        let err =
            download_into(dir.path(), &spec, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_err();
        server.join().unwrap();
        assert!(err.contains("instead of a model download"), "{err}");
        assert!(!dir.path().join("weights.onnx").exists());

        let payload = test_payload();
        let total = payload.len();
        let (url, server) = serve_once(move |_| {
            http_response(
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream".into()),
                    ("Content-Length", total.to_string()),
                ],
                &payload[..1000],
            )
        });
        let spec = test_spec("weights.onnx", leak_url(url));
        let err =
            download_into(dir.path(), &spec, Arc::new(AtomicBool::new(false)), |_| {}).unwrap_err();
        server.join().unwrap();
        assert!(
            err.contains("Download interrupted") || err.contains("Download incomplete"),
            "{err}"
        );
        assert!(!dir.path().join("weights.onnx").exists());
    }

    #[test]
    fn content_range_and_content_type_helpers() {
        assert_eq!(content_range_total("bytes 10-19/100"), Some(100));
        assert_eq!(content_range_total("bytes 10-19/*"), None);
        assert!(is_error_content_type("text/html; charset=utf-8"));
        assert!(is_error_content_type("application/json"));
        assert!(!is_error_content_type("application/octet-stream"));
        assert!(!is_error_content_type("binary/octet-stream"));
    }
}
