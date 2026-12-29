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
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SttInstallState {
    Missing,
    Downloading(u8),
    Ready,
    Failed(String),
}

impl SttInstallState {
    pub fn label(&self) -> String {
        match self {
            Self::Missing => "Not downloaded".into(),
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
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() > 1024 => SttInstallState::Ready,
        _ => SttInstallState::Missing,
    }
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
        let resp = client
            .get(spec.download_url)
            .send()
            .await
            .map_err(|e| format!("Download failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Server returned HTTP {}", resp.status().as_u16()));
        }
        let total = resp.content_length().unwrap_or(0);
        let mut file =
            fs::File::create(&part_path).map_err(|e| format!("Could not create temp file: {e}"))?;
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 255;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Acquire) {
                return Err("Cancelled".into());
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

    if result.is_err() {
        let _ = fs::remove_file(&part_path);
    }
    result
}

pub fn format_model_dir(path: &Path) -> String {
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_contains_all_four_freefall_speech_models() {
        let ids: Vec<&str> = LOCAL_STT_MODELS.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            vec![
                "parakeet:v3",
                "canary:180m-flash",
                "whisper:small",
                "whisper:turbo"
            ]
        );
        assert!(find_spec("parakeet:v3").unwrap().recommended);
    }
}
