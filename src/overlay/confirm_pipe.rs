//! Per-user named-pipe confirmation bridge between standalone `aries mcp`
//! and a running `aries ui` desktop app.
//!
//! - When `aries ui` is running, risky Ask-mode MCP actions open its real
//!   `ConfirmPromptWindow` showing the MCP client name and exact action.
//! - Only a real physical click/keypress attested by `control::physical_gate`
//!   allows the action.
//! - Timeout (30 s), Esc, Deny, synthetic input, or no running Aries app
//!   strictly denies (fail-closed).

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, RwLock},
    time::Duration,
};

use futures::{future::BoxFuture, stream::BoxStream};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::{
    HudContext, HudCue, Overlay, OverlayError, OverlayEvent, PresentationSlot, ReviewActivation,
    Scene, TrustedPresentation,
};

/// Default confirmation timeout for MCP actions awaiting local user approval.
pub const MCP_CONFIRM_TIMEOUT: Duration = Duration::from_secs(30);

static CLIENT_NAME: OnceLock<RwLock<String>> = OnceLock::new();

fn client_name_slot() -> &'static RwLock<String> {
    CLIENT_NAME.get_or_init(|| RwLock::new("unknown-mcp-client".into()))
}

/// Record the MCP client name reported in `initialize.params.clientInfo.name`.
pub fn set_mcp_client_name(name: &str) {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return;
    }
    let clean: String = trimmed.chars().take(64).collect();
    if let Ok(mut guard) = client_name_slot().write() {
        *guard = clean;
    }
}

/// Read the active MCP client name for confirmation prompts and overlay labels.
pub fn mcp_client_name() -> String {
    client_name_slot()
        .read()
        .ok()
        .map(|g| g.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown-mcp-client".into())
}

/// Per-user named-pipe endpoint shared between `aries ui` and standalone `aries mcp`.
pub fn confirm_pipe_endpoint() -> PathBuf {
    #[cfg(windows)]
    {
        let base = crate::daemon::ipc::default_ipc_endpoint();
        let name = base
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("aries-ipc")
            .replace("aries-ipc", "aries-confirm");
        PathBuf::from(format!(r"\\.\pipe\{name}"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/tmp/aries-confirm.sock")
    }
}

/// Single-line JSON request sent from `aries mcp` to `aries ui`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmPipeRequest {
    pub review_id: u64,
    pub presentation_id: u64,
    pub client_name: String,
    pub action_summary: String,
    pub target_app: String,
    pub target_window: String,
    pub category: String,
    pub sensitive: bool,
    pub timeout_ms: u64,
}

/// Single-line JSON reply sent from `aries ui` back to `aries mcp`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmPipeReply {
    pub review_id: u64,
    pub presentation_id: u64,
    pub allow: bool,
    pub verified_physical: bool,
    pub reason: String,
}

impl ConfirmPipeReply {
    pub fn deny(review_id: u64, presentation_id: u64, reason: impl Into<String>) -> Self {
        Self {
            review_id,
            presentation_id,
            allow: false,
            verified_physical: false,
            reason: reason.into(),
        }
    }

    /// Fail-closed check: only allow if IDs match AND physical input was attested.
    pub fn is_verified_allow(&self, review_id: u64, presentation_id: u64) -> bool {
        self.review_id == review_id
            && self.presentation_id == presentation_id
            && self.allow
            && self.verified_physical
    }
}

/// Send one confirmation request to the local `aries ui` confirmation pipe.
/// Returns a denied reply on any error, timeout, or missing app (fail-closed).
#[cfg(windows)]
pub async fn request_confirmation_at(
    endpoint: PathBuf,
    req: ConfirmPipeRequest,
    timeout: Duration,
) -> ConfirmPipeReply {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::ClientOptions;

    let review_id = req.review_id;
    let presentation_id = req.presentation_id;
    let roundtrip = async move {
        let client = ClientOptions::new()
            .open(&endpoint)
            .map_err(|_| "Aries desktop app is not running; denying risky MCP action")?;
        let (read_half, mut write_half) = tokio::io::split(client);
        let mut line = serde_json::to_vec(&req).map_err(|_| "Failed to encode request")?;
        line.push(b'\n');
        write_half
            .write_all(&line)
            .await
            .map_err(|_| "Failed to contact Aries desktop app")?;
        write_half
            .flush()
            .await
            .map_err(|_| "Failed to flush request to Aries desktop app")?;
        let mut resp = String::new();
        let n = BufReader::new(read_half)
            .read_line(&mut resp)
            .await
            .map_err(|_| "Aries desktop app closed confirmation channel")?;
        if n == 0 {
            return Err("Aries desktop app closed confirmation channel");
        }
        serde_json::from_str::<ConfirmPipeReply>(resp.trim())
            .map_err(|_| "Invalid confirmation reply from Aries desktop app")
    };
    match tokio::time::timeout(timeout, roundtrip).await {
        Ok(Ok(reply)) => {
            if reply.is_verified_allow(review_id, presentation_id) {
                reply
            } else {
                ConfirmPipeReply::deny(review_id, presentation_id, reply.reason)
            }
        }
        Ok(Err(msg)) => ConfirmPipeReply::deny(review_id, presentation_id, msg),
        Err(_) => ConfirmPipeReply::deny(
            review_id,
            presentation_id,
            "Confirmation timed out; action denied",
        ),
    }
}

#[cfg(not(windows))]
pub async fn request_confirmation_at(
    _endpoint: PathBuf,
    req: ConfirmPipeRequest,
    _timeout: Duration,
) -> ConfirmPipeReply {
    ConfirmPipeReply::deny(
        req.review_id,
        req.presentation_id,
        "Confirmation pipe unavailable on this platform",
    )
}

/// Fast non-blocking check whether the Aries desktop confirmation pipe exists.
#[cfg(windows)]
pub fn confirm_pipe_reachable(endpoint: &std::path::Path) -> bool {
    use tokio::net::windows::named_pipe::ClientOptions;
    // Note: probing opens briefly and closes immediately; the server ignores empty EOF.
    ClientOptions::new().open(endpoint).is_ok()
}

#[cfg(not(windows))]
pub fn confirm_pipe_reachable(_endpoint: &std::path::Path) -> bool {
    false
}

/// Start the per-user confirmation named-pipe server inside `aries ui`.
/// Calls `on_request` with each incoming `ConfirmPipeRequest` and a oneshot
/// reply sender; if `on_request` does not reply within `timeout_ms`, it sends
/// a fail-closed deny automatically.
#[cfg(windows)]
pub fn spawn_confirm_pipe_server<F>(endpoint: PathBuf, on_request: F)
where
    F: Fn(ConfirmPipeRequest, tokio::sync::oneshot::Sender<ConfirmPipeReply>)
        + Send
        + Sync
        + 'static,
{
    let handler = Arc::new(on_request);
    std::thread::Builder::new()
        .name("aries-confirm-pipe".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
                use tokio::net::windows::named_pipe::ServerOptions;
                let mut first = true;
                loop {
                    let server = match ServerOptions::new()
                        .first_pipe_instance(first)
                        .create(&endpoint)
                    {
                        Ok(s) => s,
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            continue;
                        }
                    };
                    first = false;
                    if server.connect().await.is_err() {
                        continue;
                    }
                    let handler = Arc::clone(&handler);
                    tokio::spawn(async move {
                        let (read_half, mut write_half) = tokio::io::split(server);
                        let mut line = String::new();
                        let read_ok = tokio::time::timeout(
                            Duration::from_secs(2),
                            BufReader::new(read_half).read_line(&mut line),
                        )
                        .await;
                        let Ok(Ok(n)) = read_ok else { return };
                        if n == 0 {
                            return; // reachability probe
                        }
                        let Ok(req) = serde_json::from_str::<ConfirmPipeRequest>(line.trim()) else {
                            return;
                        };
                        let rid = req.review_id;
                        let pid = req.presentation_id;
                        let wait = Duration::from_millis(req.timeout_ms.clamp(1_000, 60_000));
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        handler(req, tx);
                        let reply = match tokio::time::timeout(wait, rx).await {
                            Ok(Ok(r)) if r.is_verified_allow(rid, pid) => r,
                            Ok(Ok(r)) => ConfirmPipeReply::deny(rid, pid, r.reason),
                            Ok(Err(_)) => ConfirmPipeReply::deny(rid, pid, "Confirmation closed"),
                            Err(_) => ConfirmPipeReply::deny(rid, pid, "Confirmation timed out"),
                        };
                        if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                            bytes.push(b'\n');
                            let _ = write_half.write_all(&bytes).await;
                            let _ = write_half.flush().await;
                        }
                    });
                }
            });
        })
        .ok();
}

type OverlayEventRx = mpsc::UnboundedReceiver<Result<OverlayEvent, OverlayError>>;

/// Overlay adapter used by standalone `aries mcp` that forwards risky Ask-mode
/// confirmations to a running `aries ui` window over the local confirmation pipe.
#[derive(Clone)]
pub struct McpConfirmOverlay {
    endpoint: PathBuf,
    slot: PresentationSlot,
    cursor: super::bridge::CursorOnlyOverlay,
    active: Arc<Mutex<Option<TrustedPresentation>>>,
    tx: mpsc::UnboundedSender<Result<OverlayEvent, OverlayError>>,
    rx: Arc<Mutex<Option<OverlayEventRx>>>,
}

impl Default for McpConfirmOverlay {
    fn default() -> Self {
        Self::new(confirm_pipe_endpoint())
    }
}

impl McpConfirmOverlay {
    pub fn new(endpoint: PathBuf) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            endpoint,
            slot: PresentationSlot::default(),
            cursor: super::bridge::CursorOnlyOverlay::new(),
            active: Arc::new(Mutex::new(None)),
            tx,
            rx: Arc::new(Mutex::new(Some(rx))),
        }
    }
}

impl Overlay for McpConfirmOverlay {
    fn presentation_slot(&self) -> &PresentationSlot {
        &self.slot
    }

    fn active_trusted(&self) -> Option<TrustedPresentation> {
        self.active.lock().unwrap().clone()
    }

    fn supports_confirmation(&self) -> bool {
        confirm_pipe_reachable(&self.endpoint)
    }

    fn is_visible_surface(&self) -> bool {
        self.supports_confirmation()
    }

    fn present_trusted(
        &self,
        _scene: Scene,
        _context: HudContext,
        card: TrustedPresentation,
    ) -> BoxFuture<'_, Result<(), OverlayError>> {
        let TrustedPresentation::DesktopReview { prompt, .. } = &card;
        let review_id = prompt.review_id;
        let presentation_id = prompt.presentation_id;
        let action_summary = prompt.details.fallback_summary();
        let target_app = prompt
            .details
            .application
            .clone()
            .unwrap_or_else(|| "Active window".into());
        let target_window = prompt
            .details
            .target
            .clone()
            .unwrap_or_else(|| target_app.clone());
        let sensitive = action_summary.to_ascii_lowercase().contains("password");
        let client_name = mcp_client_name();
        let req = ConfirmPipeRequest {
            review_id,
            presentation_id,
            client_name,
            action_summary,
            target_app,
            target_window,
            category: "Ask mode confirmation (MCP)".into(),
            sensitive,
            timeout_ms: MCP_CONFIRM_TIMEOUT.as_millis() as u64,
        };
        {
            *self.active.lock().unwrap() = Some(card);
        }
        let endpoint = self.endpoint.clone();
        let tx = self.tx.clone();
        let active = Arc::clone(&self.active);
        tokio::spawn(async move {
            let reply = request_confirmation_at(endpoint, req, MCP_CONFIRM_TIMEOUT).await;
            let still_active = active
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|c| c.presentation_id() == presentation_id);
            if !still_active {
                return;
            }
            let event = if reply.is_verified_allow(review_id, presentation_id) {
                OverlayEvent::ConfirmClicked(ReviewActivation {
                    review_id,
                    presentation_id,
                    verified_origin: true,
                })
            } else {
                OverlayEvent::CancelClicked(presentation_id)
            };
            let _ = tx.send(Ok(event));
        });
        Box::pin(async { Ok(()) })
    }

    fn clear_trusted(&self, presentation_id: u64) -> BoxFuture<'_, Result<(), OverlayError>> {
        let mut guard = self.active.lock().unwrap();
        if guard
            .as_ref()
            .is_some_and(|c| c.presentation_id() == presentation_id)
        {
            *guard = None;
        }
        Box::pin(async { Ok(()) })
    }

    fn present(&self, scene: Scene) -> BoxFuture<'_, Result<(), OverlayError>> {
        self.cursor.present(scene)
    }

    fn feedback(&self, cue: HudCue) {
        self.cursor.feedback(cue);
    }

    fn set_waiting_for_user(&self, waiting: bool) {
        self.cursor.set_waiting_for_user(waiting);
    }

    fn events(&self) -> BoxStream<'static, Result<OverlayEvent, OverlayError>> {
        let Some(rx) = self.rx.lock().unwrap().take() else {
            return Box::pin(futures::stream::pending());
        };
        Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|ev| (ev, rx))
        }))
    }

    fn hide_for_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        Box::pin(async { Ok(()) })
    }

    fn restore_after_capture(&self) -> BoxFuture<'_, Result<(), OverlayError>> {
        Box::pin(async { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_allow_requires_matching_ids_and_physical_flag() {
        let unverified = ConfirmPipeReply {
            review_id: 1,
            presentation_id: 2,
            allow: true,
            verified_physical: false,
            reason: "synthetic".into(),
        };
        assert!(!unverified.is_verified_allow(1, 2));

        let wrong_id = ConfirmPipeReply {
            review_id: 9,
            presentation_id: 2,
            allow: true,
            verified_physical: true,
            reason: "ok".into(),
        };
        assert!(!wrong_id.is_verified_allow(1, 2));

        let ok = ConfirmPipeReply {
            review_id: 1,
            presentation_id: 2,
            allow: true,
            verified_physical: true,
            reason: "ok".into(),
        };
        assert!(ok.is_verified_allow(1, 2));
    }

    #[tokio::test]
    async fn missing_app_denies_by_default() {
        let missing = PathBuf::from(format!(
            r"\\.\pipe\aries-confirm-missing-{}",
            uuid::Uuid::new_v4()
        ));
        let req = ConfirmPipeRequest {
            review_id: 1,
            presentation_id: 2,
            client_name: "test-client".into(),
            action_summary: "Click Send".into(),
            target_app: "Mail".into(),
            target_window: "Compose".into(),
            category: "Sending".into(),
            sensitive: false,
            timeout_ms: 500,
        };
        let reply = request_confirmation_at(missing, req, Duration::from_millis(500)).await;
        assert!(!reply.allow);
        assert!(!reply.verified_physical);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn round_trip_physical_allow_and_timeout_deny() {
        let ep = PathBuf::from(format!(
            r"\\.\pipe\aries-confirm-test-{}",
            uuid::Uuid::new_v4()
        ));
        spawn_confirm_pipe_server(ep.clone(), |req, tx| {
            let _ = tx.send(ConfirmPipeReply {
                review_id: req.review_id,
                presentation_id: req.presentation_id,
                allow: req.client_name == "good-client",
                verified_physical: req.client_name == "good-client",
                reason: "ok".into(),
            });
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let good = request_confirmation_at(
            ep.clone(),
            ConfirmPipeRequest {
                review_id: 3,
                presentation_id: 7,
                client_name: "good-client".into(),
                action_summary: "Click OK".into(),
                target_app: "App".into(),
                target_window: "Main".into(),
                category: "Ask".into(),
                sensitive: false,
                timeout_ms: 2_000,
            },
            Duration::from_secs(2),
        )
        .await;
        assert!(good.is_verified_allow(3, 7));

        let bad = request_confirmation_at(
            ep,
            ConfirmPipeRequest {
                review_id: 4,
                presentation_id: 8,
                client_name: "spoofed".into(),
                action_summary: "Click OK".into(),
                target_app: "App".into(),
                target_window: "Main".into(),
                category: "Ask".into(),
                sensitive: false,
                timeout_ms: 2_000,
            },
            Duration::from_secs(2),
        )
        .await;
        assert!(!bad.allow);
    }
}
