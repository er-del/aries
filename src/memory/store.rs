//! Versioned UI memory store persisted in `%LOCALAPPDATA%\Aries\ui_memory.json`.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use image::RgbaImage;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use xxhash_rust::xxh3::xxh3_64;

use crate::desktop::{Rect, semantic::uia::UiaSelector};

pub const FORMAT_VERSION: u32 = 1;
pub const MEMORY_FILENAME: &str = "ui_memory.json";
pub const RESOLUTION_LOG_FILENAME: &str = "resolution_log.jsonl";
/// Default pixel patch half-size (patch is 32x32 centered at the target point).
pub const PATCH_SIZE: u32 = 32;
/// Maximum mean absolute luma difference (0..=255) allowed for a saved-position patch match.
pub const PATCH_MAD_THRESHOLD: f32 = 10.0;

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("refused to save password field to UI memory")]
    PasswordFieldRefused,
    #[error("unsupported UI memory format version {found} (max supported {FORMAT_VERSION})")]
    UnsupportedVersion { found: u32 },
    #[error("corrupt UI memory file: {0}")]
    Corrupt(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiTheme {
    Light,
    Dark,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl AnchorCorner {
    /// Choose the nearest window corner so resizes keep the offset small and stable.
    pub fn nearest(window: Rect, x: i32, y: i32) -> (Self, i32, i32) {
        let left = window.x;
        let top = window.y;
        let right = window.x.saturating_add(window.width as i32);
        let bottom = window.y.saturating_add(window.height as i32);
        let corners = [
            (Self::TopLeft, left, top),
            (Self::TopRight, right, top),
            (Self::BottomLeft, left, bottom),
            (Self::BottomRight, right, bottom),
        ];
        corners
            .into_iter()
            .map(|(corner, cx, cy)| {
                let dx = x - cx;
                let dy = y - cy;
                let dist = i64::from(dx) * i64::from(dx) + i64::from(dy) * i64::from(dy);
                (dist, corner, dx, dy)
            })
            .min_by_key(|(dist, _, _, _)| *dist)
            .map(|(_, corner, dx, dy)| (corner, dx, dy))
            .unwrap()
    }

    /// Resolve a relative corner offset back to screen coordinates for the current window bounds.
    pub fn resolve(self, window: Rect, dx: i32, dy: i32) -> (i32, i32) {
        let (cx, cy) = match self {
            Self::TopLeft => (window.x, window.y),
            Self::TopRight => (window.x.saturating_add(window.width as i32), window.y),
            Self::BottomLeft => (window.x, window.y.saturating_add(window.height as i32)),
            Self::BottomRight => (
                window.x.saturating_add(window.width as i32),
                window.y.saturating_add(window.height as i32),
            ),
        };
        (cx.saturating_add(dx), cy.saturating_add(dy))
    }
}

/// Compact visual fingerprint of a small patch centered at a saved target point.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchSignature {
    pub width: u32,
    pub height: u32,
    pub hash: u64,
    /// 8x8 downsampled average luma values (0..=255).
    pub luma_8x8: Vec<u8>,
}

impl PatchSignature {
    /// Extract a patch centered at `(cx, cy)` in `frame` coordinates.
    pub fn capture(frame: &RgbaImage, cx: i32, cy: i32, size: u32) -> Option<Self> {
        let fw = frame.width();
        let fh = frame.height();
        if fw == 0 || fh == 0 || size == 0 {
            return None;
        }
        let half = (size / 2) as i32;
        let x0 = (cx - half).clamp(0, fw.saturating_sub(size) as i32) as u32;
        let y0 = (cy - half).clamp(0, fh.saturating_sub(size) as i32) as u32;
        let w = size.min(fw.saturating_sub(x0));
        let h = size.min(fh.saturating_sub(y0));
        if w == 0 || h == 0 {
            return None;
        }
        let mut raw = Vec::with_capacity((w * h) as usize);
        let mut luma_8x8 = vec![0u8; 64];
        for gy in 0..8u32 {
            let py0 = y0 + gy * h / 8;
            let py1 = (y0 + (gy + 1) * h / 8).max(py0 + 1).min(y0 + h);
            for gx in 0..8u32 {
                let px0 = x0 + gx * w / 8;
                let px1 = (x0 + (gx + 1) * w / 8).max(px0 + 1).min(x0 + w);
                let mut sum = 0u64;
                let mut count = 0u64;
                for py in py0..py1 {
                    for px in px0..px1 {
                        let p = frame.get_pixel(px, py).0;
                        let luma =
                            (u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114)
                                / 1000;
                        sum += u64::from(luma);
                        count += 1;
                    }
                }
                luma_8x8[(gy * 8 + gx) as usize] = (sum / count.max(1)) as u8;
            }
        }
        for py in y0..y0 + h {
            for px in x0..x0 + w {
                let p = frame.get_pixel(px, py).0;
                raw.push(
                    ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000)
                        as u8,
                );
            }
        }
        Some(Self {
            width: w,
            height: h,
            hash: xxh3_64(&raw),
            luma_8x8,
        })
    }

    pub fn matches(&self, other: &Self, max_mad: f32) -> bool {
        if self.width != other.width || self.height != other.height {
            return false;
        }
        if self.hash == other.hash {
            return true;
        }
        if self.luma_8x8.len() != 64 || other.luma_8x8.len() != 64 {
            return false;
        }
        let total: u32 = self
            .luma_8x8
            .iter()
            .zip(&other.luma_8x8)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum();
        (total as f32 / 64.0) <= max_mad
    }
}

/// Window-relative coordinate tagged with app version, DPI, theme, and patch fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelativePosition {
    pub corner: AnchorCorner,
    pub dx: i32,
    pub dy: i32,
    pub app_version: String,
    pub dpi: u32,
    pub theme: UiTheme,
    pub patch: PatchSignature,
}

impl RelativePosition {
    pub fn environment_matches(&self, app_version: &str, dpi: u32, theme: UiTheme) -> bool {
        self.app_version == app_version && self.dpi == dpi && self.theme == theme
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedActionKind {
    Click { button: String, count: u8 },
    Type { text: String },
    Key { keys: Vec<String> },
    Minimize,
    Close,
    Open { target: String },
}

/// A verified memory entry binding a normalized request phrase (+ app) to a reusable target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: String,
    pub phrase: String,
    pub app: String,
    pub action: SavedActionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<UiaSelector>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<RelativePosition>,
    pub verified: bool,
    pub hit_count: u64,
    pub created_unix_s: u64,
    pub last_used_unix_s: u64,
}

/// Versioned root schema written to `%LOCALAPPDATA%\Aries\ui_memory.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiMemoryFile {
    pub format_version: u32,
    #[serde(default)]
    pub entries: Vec<MemoryEntry>,
}

impl Default for UiMemoryFile {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            entries: Vec::new(),
        }
    }
}

/// Which lookup tier resolved an action and how many model calls it consumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionStep {
    Direct,
    UiaSelector,
    SavedPosition,
    Model,
    Unresolved,
}

/// Structured audit record appended to `%LOCALAPPDATA%\Aries\resolution_log.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolutionRecord {
    pub timestamp_ms: u128,
    pub phrase: String,
    pub app: String,
    pub step: ResolutionStep,
    pub model_calls: u32,
    pub discarded_stale: bool,
    pub verified: bool,
    pub elapsed_us: u64,
}

pub fn normalize_phrase(phrase: &str) -> String {
    phrase
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn normalize_app(app: &str) -> String {
    let low = app.trim().to_ascii_lowercase();
    low.strip_suffix(".exe").unwrap_or(&low).to_owned()
}

pub fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn selector_looks_password(selector: &UiaSelector) -> bool {
    let ct = selector.control_type.trim().to_ascii_lowercase();
    if ct == "password" || ct.contains("password") {
        return true;
    }
    if let Some(id) = &selector.automation_id {
        let low = id.to_ascii_lowercase();
        if low.contains("password") || low == "passwd" || low == "pwd" {
            return true;
        }
    }
    false
}

fn sanitize_action(action: SavedActionKind) -> SavedActionKind {
    match action {
        SavedActionKind::Type { text } => SavedActionKind::Type {
            text: crate::privacy_shield::redact_secrets(&text),
        },
        SavedActionKind::Open { target } => SavedActionKind::Open {
            target: crate::privacy_shield::redact_secrets(&target),
        },
        other => other,
    }
}

fn sanitize_selector(selector: UiaSelector) -> UiaSelector {
    UiaSelector {
        name: selector
            .name
            .map(|n| crate::privacy_shield::redact_secrets(&n)),
        automation_id: selector
            .automation_id
            .map(|id| crate::privacy_shield::redact_secrets(&id)),
        ..selector
    }
}

fn sanitize_entry(entry: &MemoryEntry) -> MemoryEntry {
    MemoryEntry {
        id: entry.id.clone(),
        phrase: crate::privacy_shield::redact_secrets(&entry.phrase),
        app: crate::privacy_shield::redact_secrets(&entry.app),
        action: sanitize_action(entry.action.clone()),
        selector: entry.selector.clone().map(sanitize_selector),
        position: entry.position.clone(),
        verified: entry.verified,
        hit_count: entry.hit_count,
        created_unix_s: entry.created_unix_s,
        last_used_unix_s: entry.last_used_unix_s,
    }
}

fn sanitize_record(record: &ResolutionRecord) -> ResolutionRecord {
    ResolutionRecord {
        timestamp_ms: record.timestamp_ms,
        phrase: crate::privacy_shield::redact_secrets(&record.phrase),
        app: crate::privacy_shield::redact_secrets(&record.app),
        step: record.step,
        model_calls: record.model_calls,
        discarded_stale: record.discarded_stale,
        verified: record.verified,
        elapsed_us: record.elapsed_us,
    }
}

/// Persistent store managing `ui_memory.json` and `resolution_log.jsonl`.
#[derive(Clone, Debug)]
pub struct UiMemoryStore {
    memory_path: PathBuf,
    log_path: PathBuf,
}

pub fn is_cacheable_action_phrase(phrase: &str) -> bool {
    let norm = normalize_phrase(phrase);
    let mut s = norm.trim_end_matches(['.', '!', '?', '。', '！']);
    for prefix in [
        "please ",
        "can you ",
        "could you ",
        "would you ",
        "go ahead and ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
        }
    }
    let target = [
        "double click ",
        "right click ",
        "left click ",
        "click on ",
        "click ",
        "press ",
        "tap ",
        "hit ",
        "open ",
    ]
    .iter()
    .find_map(|verb| s.strip_prefix(verb))
    .map(str::trim);

    let Some(target) = target else {
        return false;
    };
    let target = target
        .strip_prefix("the ")
        .or_else(|| target.strip_prefix("a "))
        .or_else(|| target.strip_prefix("an "))
        .unwrap_or(target)
        .trim();
    if target.is_empty() || target.len() > 80 {
        return false;
    }
    !matches!(
        target,
        "it" | "that" | "this" | "there" | "here" | "button" | "thing" | "link" | "item"
    )
}

impl UiMemoryStore {
    pub fn default_dir() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os("ARIES_UI_MEMORY_DIR").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(dir));
        }
        if cfg!(test) {
            return None;
        }
        crate::config::default_config_dir()
    }

    pub fn open_default() -> io::Result<Self> {
        let dir = Self::default_dir().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "LOCALAPPDATA directory unavailable",
            )
        })?;
        Ok(Self::new(dir))
    }

    pub fn new(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref();
        Self {
            memory_path: dir.join(MEMORY_FILENAME),
            log_path: dir.join(RESOLUTION_LOG_FILENAME),
        }
    }

    pub fn memory_path(&self) -> &Path {
        &self.memory_path
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    /// Load and migrate the memory file from disk. Missing file returns an empty v1 store.
    pub fn load(&self) -> Result<UiMemoryFile, MemoryError> {
        if !self.memory_path.exists() {
            return Ok(UiMemoryFile::default());
        }
        let raw = fs::read_to_string(&self.memory_path)?;
        let value: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| MemoryError::Corrupt(e.to_string()))?;
        migrate(value)
    }

    /// Atomically persist the memory file (temp sibling + rename).
    pub fn save(&self, data: &UiMemoryFile) -> Result<(), MemoryError> {
        if data.format_version > FORMAT_VERSION {
            return Err(MemoryError::UnsupportedVersion {
                found: data.format_version,
            });
        }
        let parent = self
            .memory_path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid memory path"))?;
        fs::create_dir_all(parent)?;
        let tmp = parent.join(format!("{MEMORY_FILENAME}.{}.tmp", uuid::Uuid::new_v4()));
        let sanitized = UiMemoryFile {
            format_version: data.format_version,
            entries: data.entries.iter().map(sanitize_entry).collect(),
        };
        let payload = serde_json::to_vec_pretty(&sanitized)
            .map_err(|e| MemoryError::Corrupt(e.to_string()))?;
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        drop(file);
        if let Err(err) = fs::rename(&tmp, &self.memory_path) {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    pub fn find(&self, phrase: &str, app: &str) -> Result<Option<MemoryEntry>, MemoryError> {
        let p = normalize_phrase(phrase);
        let a = normalize_app(app);
        Ok(self
            .load()?
            .entries
            .into_iter()
            .find(|e| e.phrase == p && e.app == a))
    }

    /// Save a verified entry. Refuses password fields unconditionally.
    pub fn upsert(
        &self,
        phrase: &str,
        app: &str,
        action: SavedActionKind,
        selector: Option<UiaSelector>,
        position: Option<RelativePosition>,
        is_password: bool,
    ) -> Result<MemoryEntry, MemoryError> {
        if is_password || selector.as_ref().is_some_and(selector_looks_password) {
            return Err(MemoryError::PasswordFieldRefused);
        }
        let norm_phrase = crate::privacy_shield::redact_secrets(&normalize_phrase(phrase));
        let norm_app = crate::privacy_shield::redact_secrets(&normalize_app(app));
        let action = sanitize_action(action);
        let selector = selector.map(sanitize_selector);
        let mut data = self.load()?;
        let ts = now_unix_s();
        let entry = if let Some(existing) = data
            .entries
            .iter_mut()
            .find(|e| e.phrase == norm_phrase && e.app == norm_app)
        {
            existing.action = action;
            existing.selector = selector;
            existing.position = position;
            existing.verified = true;
            existing.last_used_unix_s = ts;
            existing.clone()
        } else {
            let created = MemoryEntry {
                id: uuid::Uuid::new_v4().to_string(),
                phrase: norm_phrase,
                app: norm_app,
                action,
                selector,
                position,
                verified: true,
                hit_count: 0,
                created_unix_s: ts,
                last_used_unix_s: ts,
            };
            data.entries.push(created.clone());
            created
        };
        self.save(&data)?;
        Ok(entry)
    }

    pub fn record_hit(&self, id: &str) -> Result<(), MemoryError> {
        let mut data = self.load()?;
        if let Some(entry) = data.entries.iter_mut().find(|e| e.id == id) {
            entry.hit_count = entry.hit_count.saturating_add(1);
            entry.last_used_unix_s = now_unix_s();
            self.save(&data)?;
        }
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<bool, MemoryError> {
        let mut data = self.load()?;
        let before = data.entries.len();
        data.entries.retain(|e| e.id != id);
        if data.entries.len() == before {
            return Ok(false);
        }
        self.save(&data)?;
        Ok(true)
    }

    pub fn delete_by_phrase(&self, phrase: &str, app: &str) -> Result<bool, MemoryError> {
        let p = normalize_phrase(phrase);
        let a = normalize_app(app);
        let mut data = self.load()?;
        let before = data.entries.len();
        data.entries.retain(|e| !(e.phrase == p && e.app == a));
        if data.entries.len() == before {
            return Ok(false);
        }
        self.save(&data)?;
        Ok(true)
    }

    pub fn export_json(&self) -> Result<String, MemoryError> {
        let mut data = self.load()?;
        data.entries = data.entries.iter().map(sanitize_entry).collect();
        serde_json::to_string_pretty(&data).map_err(|e| MemoryError::Corrupt(e.to_string()))
    }

    pub fn append_resolution(&self, record: &ResolutionRecord) -> io::Result<()> {
        if let Some(parent) = self.log_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let clean = sanitize_record(record);
        let mut line = serde_json::to_vec(&clean)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)?;
        file.write_all(&line)?;
        file.flush()
    }

    pub fn read_resolutions(&self) -> io::Result<Vec<ResolutionRecord>> {
        if !self.log_path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&self.log_path)?;
        let mut out = Vec::new();
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let rec: ResolutionRecord = serde_json::from_str(line)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            out.push(rec);
        }
        Ok(out)
    }
}

/// Migrate older UI memory JSON payloads to `FORMAT_VERSION`.
fn migrate(value: serde_json::Value) -> Result<UiMemoryFile, MemoryError> {
    let version = value
        .get("format_version")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or(0);
    match version {
        // Legacy v0 payloads had `{ "entries": [...] }` without `format_version`.
        0 => {
            let mut entries_val = value
                .get("entries")
                .cloned()
                .unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
            if let Some(arr) = entries_val.as_array_mut() {
                for item in arr {
                    if let Some(obj) = item.as_object_mut() {
                        obj.entry("verified".to_owned())
                            .or_insert(serde_json::Value::Bool(true));
                        obj.entry("hit_count".to_owned())
                            .or_insert(serde_json::Value::from(0u64));
                        obj.entry("created_unix_s".to_owned())
                            .or_insert(serde_json::Value::from(0u64));
                        obj.entry("last_used_unix_s".to_owned())
                            .or_insert(serde_json::Value::from(0u64));
                    }
                }
            }
            let entries: Vec<MemoryEntry> = serde_json::from_value(entries_val)
                .map_err(|e| MemoryError::Corrupt(e.to_string()))?;
            Ok(UiMemoryFile {
                format_version: FORMAT_VERSION,
                entries,
            })
        }
        FORMAT_VERSION => {
            serde_json::from_value(value).map_err(|e| MemoryError::Corrupt(e.to_string()))
        }
        other => Err(MemoryError::UnsupportedVersion { found: other }),
    }
}
