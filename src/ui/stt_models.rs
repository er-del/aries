//! Local on-device speech-to-text model catalog and real streaming downloader.
//! Stores weights under `%LOCALAPPDATA%\Aries\models\stt\<slug>\`.
//! Supports checking disk state, real HTTP download with progress/cancel, removal,
//! and honest detection of whether a local Python STT runtime is available.
//!
//! Model lineup adapted from Freefall (MIT License, Copyright (c) 2026 Freefall contributors).

use std::{
    fs,
    io::Write,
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

/// Map a local STT catalog ID (or empty string) to the model name sent to `/audio/transcriptions`.
pub fn local_stt_model_id_for_spec(id: &str) -> &'static str {
    match id.trim() {
        "parakeet:v3" => "parakeet-tdt-0.6b-v3",
        "canary:180m-flash" => "canary-180m-flash",
        "whisper:small" => "whisper-small",
        "whisper:turbo" => "whisper-large-v3-turbo",
        "tinyasr:en-es-it-pt" => "tinyasr-en-es-it-pt",
        _ => "whisper-1",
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
        id: "parakeet:v3",
        slug: "parakeet-v3",
        name: "Parakeet v3",
        size_label: "670 MB",
        note: "Recommended. Accurate and quick, 25 European languages.",
        recommended: true,
        download_url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/encoder-model.int8.onnx",
        filename: "encoder-model.int8.onnx",
        hf_cache_dir: "models--istupakov--parakeet-tdt-0.6b-v3-onnx",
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

pub fn check_installed(spec: &LocalSttModelSpec) -> SttInstallState {
    let path = model_file(spec);
    if let Ok(meta) = fs::metadata(&path)
        && meta.is_file()
        && meta.len() > 1024
    {
        return SttInstallState::Ready;
    }
    // Check standard Hugging Face Hub cache (`~/.cache/huggingface/hub/models--...`).
    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        let hf_snaps = home
            .join(".cache")
            .join("huggingface")
            .join("hub")
            .join(spec.hf_cache_dir)
            .join("snapshots");
        if let Ok(entries) = fs::read_dir(hf_snaps) {
            for ent in entries.flatten() {
                for candidate in [
                    ent.path().join(spec.filename),
                    ent.path().join("models").join(spec.filename),
                ] {
                    if let Ok(meta) = fs::metadata(candidate)
                        && meta.is_file()
                        && meta.len() > 1024
                    {
                        return SttInstallState::Ready;
                    }
                }
            }
        }
        // Check legacy OpenAI Whisper cache (`~/.cache/whisper/*.pt`).
        if let Some(wf) = spec.whisper_cache_file {
            let legacy = home.join(".cache").join("whisper").join(wf);
            if let Ok(meta) = fs::metadata(legacy)
                && meta.is_file()
                && meta.len() > 1024
            {
                return SttInstallState::Ready;
            }
        }
    }
    // Surface partial downloads honestly so the user knows it can resume.
    let part = model_dir(spec).join(format!("{}.part", spec.filename));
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

/// Stream-download a speech model file into `%LOCALAPPDATA%\Aries\models\stt\<slug>\<file>`
/// via a `.part` temp file so cancelled/failed downloads never look installed.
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
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create model folder: {e}"))?;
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
        let existing_len = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let mut req = client.get(spec.download_url);
        if existing_len > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={existing_len}-"));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("Download failed: {e}"))?;
        let status = resp.status();
        let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
        if !status.is_success() && !resumed {
            return Err(format!("Server returned HTTP {}", status.as_u16()));
        }
        let start_offset = if resumed { existing_len } else { 0 };
        let total = resp
            .content_length()
            .map(|c| c.saturating_add(start_offset))
            .unwrap_or(0);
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
                "parakeet:v3",
                "canary:180m-flash",
                "whisper:small",
                "whisper:turbo",
                "tinyasr:en-es-it-pt"
            ]
        );
        assert!(find_spec("parakeet:v3").unwrap().recommended);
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
        assert_eq!(local_stt_model_id_for_spec("parakeet:v3"), "parakeet-tdt-0.6b-v3");
        assert_eq!(local_stt_model_id_for_spec("whisper:small"), "whisper-small");
        assert_eq!(local_stt_model_id_for_spec("whisper:turbo"), "whisper-large-v3-turbo");
        assert_eq!(local_stt_model_id_for_spec(""), "whisper-1");
        assert_eq!(local_stt_model_id_for_spec("unknown"), "whisper-1");
    }
}
