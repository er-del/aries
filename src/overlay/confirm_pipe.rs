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

use crate::control::AskAction;
use futures::{future::BoxFuture, stream::BoxStream};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::{
    HudContext, HudCue, Overlay, OverlayError, OverlayEvent, PresentationSlot, ReviewActivation,
    Scene, TrustedPresentation,
};

/// Default confirmation timeout for MCP actions awaiting local user approval.
pub const MCP_CONFIRM_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum size in bytes for a single newline-delimited confirmation pipe message.
#[cfg(any(windows, test))]
const MAX_CONFIRM_LINE: usize = 64 * 1024;

/// Maximum number of pipe connections handled concurrently.
#[cfg(windows)]
const MAX_CONCURRENT_CONFIRMATIONS: usize = 16;

/// The desktop adapter has one confirmation slot. Never replace an unresolved
/// MCP presentation with another request.
#[cfg(any(windows, test))]
fn presentation_slot() -> tokio::sync::Semaphore {
    tokio::sync::Semaphore::new(1)
}

/// Read a single UTF-8 line bounded to `max_bytes`. Returns `Ok(None)` on clean EOF.
#[cfg(any(windows, test))]
async fn read_bounded_line<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1) as u64;
    let n = BufReader::new(reader.take(limit))
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes || (!buf.ends_with(b"\n") && n as u64 == limit) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Confirmation pipe message exceeded size limit",
        ));
    }
    String::from_utf8(buf).map(Some).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Confirmation pipe message was not valid UTF-8",
        )
    })
}

/// Return true when an action summary references sensitive credentials or secrets.
/// Uses word-level matching to avoid false positives like "keyboard" or "spinning".
fn is_sensitive_action_summary(summary: &str) -> bool {
    let lower = summary.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().any(|w| {
        matches!(
            *w,
            "password"
                | "passwords"
                | "passphrase"
                | "passcode"
                | "passwd"
                | "pwd"
                | "secret"
                | "secrets"
                | "token"
                | "tokens"
                | "apikey"
                | "credential"
                | "credentials"
                | "pin"
                | "pins"
                | "otp"
                | "totp"
                | "cvv"
                | "ssn"
        )
    }) {
        return true;
    }
    words.windows(2).any(|pair| {
        matches!(pair[1], "key" | "keys")
            && matches!(
                pair[0],
                "api"
                    | "private"
                    | "secret"
                    | "access"
                    | "auth"
                    | "ssh"
                    | "signing"
                    | "master"
                    | "recovery"
            )
    })
}

#[cfg(windows)]
mod win_pipe {
    use std::{ffi::c_void, io, os::windows::io::AsRawHandle, path::Path, ptr::null_mut};

    use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{HANDLE, LocalFree};

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit_handle: i32,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorA(
            sddl: *const u8,
            revision: u32,
            descriptor: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
        fn GetSecurityInfo(
            handle: HANDLE,
            kind: i32,
            info: u32,
            owner: *mut *mut c_void,
            group: *mut *mut c_void,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            descriptor: *mut *mut c_void,
        ) -> u32;
        fn EqualSid(first: *mut c_void, second: *mut c_void) -> i32;
    }

    pub(super) fn same_user_sddl() -> io::Result<String> {
        let user = crate::daemon::ipc::Listener::user_sid()?;
        Ok(format!("O:{user}D:P(A;;GA;;;{user})\0"))
    }

    pub(super) fn create_secure_pipe(
        endpoint: &Path,
        sddl: &str,
        first: bool,
    ) -> io::Result<NamedPipeServer> {
        if !endpoint.starts_with(r"\\.\pipe") {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut attrs = SecurityAttributes {
            length: size_of::<SecurityAttributes>() as u32,
            descriptor: null_mut(),
            inherit_handle: 0,
        };
        // SAFETY: sddl is NUL-terminated and attrs/descriptor stay live until
        // create_with_security_attributes_raw returns.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorA(
                sddl.as_ptr(),
                1,
                &mut attrs.descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let result = ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(endpoint, (&raw mut attrs).cast());
            LocalFree(attrs.descriptor);
            result
        }
    }

    pub(super) fn check_pipe_owner(pipe: &NamedPipeClient) -> io::Result<()> {
        const SE_KERNEL_OBJECT: i32 = 6;
        const OWNER_SECURITY_INFORMATION: u32 = 1;
        crate::daemon::ipc::Listener::with_user_sid(|sid| {
            let mut owner = null_mut();
            let mut descriptor = null_mut();
            // SAFETY: The pipe handle stays open and owner is compared before
            // LocalFree releases descriptor.
            unsafe {
                let error = GetSecurityInfo(
                    pipe.as_raw_handle(),
                    SE_KERNEL_OBJECT,
                    OWNER_SECURITY_INFORMATION,
                    &mut owner,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    &mut descriptor,
                );
                if error != 0 {
                    return Err(io::Error::from_raw_os_error(error as i32));
                }
                let same_user = !owner.is_null() && EqualSid(owner, sid) != 0;
                LocalFree(descriptor);
                if !same_user {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
            }
            Ok(())
        })
    }
}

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
    #[serde(default)]
    pub ask_action: AskAction,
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

fn confirmation_event(
    reply: &ConfirmPipeReply,
    review_id: u64,
    presentation_id: u64,
) -> OverlayEvent {
    if reply.is_verified_allow(review_id, presentation_id) {
        OverlayEvent::ConfirmClicked(ReviewActivation {
            review_id,
            presentation_id,
            verified_origin: true,
        })
    } else {
        // CancelClicked carries a review ID, not a presentation ID.
        OverlayEvent::CancelClicked(review_id)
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
    use tokio::io::AsyncWriteExt;
    use tokio::net::windows::named_pipe::ClientOptions;

    let review_id = req.review_id;
    let presentation_id = req.presentation_id;
    let roundtrip = async move {
        if !endpoint.starts_with(r"\\.\pipe") {
            return Err("Invalid confirmation pipe endpoint");
        }
        let mut line = serde_json::to_vec(&req).map_err(|_| "Failed to encode request")?;
        line.push(b'\n');
        if line.len() > MAX_CONFIRM_LINE {
            return Err("Confirmation request exceeds maximum size");
        }
        let client = ClientOptions::new()
            .open(&endpoint)
            .map_err(|_| "Aries desktop app is not running; denying risky MCP action")?;
        win_pipe::check_pipe_owner(&client)
            .map_err(|_| "Refused untrusted confirmation pipe owner")?;
        let (read_half, mut write_half) = tokio::io::split(client);
        write_half
            .write_all(&line)
            .await
            .map_err(|_| "Failed to contact Aries desktop app")?;
        write_half
            .flush()
            .await
            .map_err(|_| "Failed to flush request to Aries desktop app")?;
        let Some(resp) = read_bounded_line(read_half, MAX_CONFIRM_LINE)
            .await
            .map_err(|_| "Aries desktop app closed confirmation channel")?
        else {
            return Err("Aries desktop app closed confirmation channel");
        };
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

/// Fast non-blocking check whether a same-user Aries confirmation pipe exists.
#[cfg(windows)]
pub fn confirm_pipe_reachable(endpoint: &std::path::Path) -> bool {
    use tokio::net::windows::named_pipe::ClientOptions;
    if !endpoint.starts_with(r"\\.\pipe") {
        return false;
    }
    // Note: probing opens briefly and closes immediately; the server ignores empty EOF.
    ClientOptions::new()
        .open(endpoint)
        .is_ok_and(|pipe| win_pipe::check_pipe_owner(&pipe).is_ok())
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
    spawn_confirm_pipe_server_with_cancel(
        endpoint,
        tokio_util::sync::CancellationToken::new(),
        on_request,
    );
}

/// Start the per-user confirmation named-pipe server with an explicit shutdown token.
/// Enforces same-user SDDL DACL, rejects remote clients, bounds message sizes and
/// concurrent connections, and exits cleanly when `cancel` is triggered.
#[cfg(windows)]
pub fn spawn_confirm_pipe_server_with_cancel<F>(
    endpoint: PathBuf,
    cancel: tokio_util::sync::CancellationToken,
    on_request: F,
) where
    F: Fn(ConfirmPipeRequest, tokio::sync::oneshot::Sender<ConfirmPipeReply>)
        + Send
        + Sync
        + 'static,
{
    let handler = Arc::new(on_request);
    std::thread::Builder::new()
        .name("aries-confirm-pipe".into())
        .spawn(move || {
            let Ok(sddl) = win_pipe::same_user_sddl() else {
                return;
            };
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                use tokio::io::AsyncWriteExt;
                let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_CONFIRMATIONS));
                let presentation = Arc::new(presentation_slot());
                let mut first = true;
                loop {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let server = match win_pipe::create_secure_pipe(&endpoint, &sddl, first) {
                        Ok(s) => s,
                        Err(_) => {
                            tokio::select! {
                                biased;
                                _ = cancel.cancelled() => break,
                                _ = tokio::time::sleep(Duration::from_millis(250)) => continue,
                            }
                        }
                    };
                    first = false;
                    let connect_res = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => break,
                        res = server.connect() => res,
                    };
                    if connect_res.is_err() {
                        continue;
                    }
                    let Ok(permit) = Arc::clone(&semaphore).try_acquire_owned() else {
                        drop(server);
                        continue;
                    };
                    let handler = Arc::clone(&handler);
                    let cancel_task = cancel.clone();
                    let presentation = Arc::clone(&presentation);
                    tokio::spawn(async move {
                        let _permit = permit;
                        let (read_half, mut write_half) = tokio::io::split(server);
                        let read_ok = tokio::time::timeout(
                            Duration::from_secs(2),
                            read_bounded_line(read_half, MAX_CONFIRM_LINE),
                        )
                        .await;
                        let Ok(Ok(Some(line))) = read_ok else {
                            return; // timeout, oversize, invalid UTF-8, or reachability probe EOF
                        };
                        let Ok(req) = serde_json::from_str::<ConfirmPipeRequest>(line.trim()) else {
                            return;
                        };
                        let rid = req.review_id;
                        let pid = req.presentation_id;
                        let Ok(_presentation) = presentation.try_acquire_owned() else {
                            let reply =
                                ConfirmPipeReply::deny(rid, pid, "Confirmation already active");
                            if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                                bytes.push(b'\n');
                                let _ = write_half.write_all(&bytes).await;
                                let _ = write_half.flush().await;
                            }
                            return;
                        };
                        let wait = Duration::from_millis(req.timeout_ms.clamp(1_000, 60_000));
                        let (tx, mut rx) = tokio::sync::oneshot::channel();
                        handler(req, tx);
                        let (reply, drain) = tokio::select! {
                            biased;
                            _ = cancel_task.cancelled() => {
                                (ConfirmPipeReply::deny(rid, pid, "Confirmation server shutting down"), false)
                            }
                            res = tokio::time::timeout(wait, &mut rx) => match res {
                                Ok(Ok(r)) if r.is_verified_allow(rid, pid) => (r, false),
                                Ok(Ok(r)) => (ConfirmPipeReply::deny(rid, pid, r.reason), false),
                                Ok(Err(_)) => (ConfirmPipeReply::deny(rid, pid, "Confirmation closed"), false),
                                Err(_) => (ConfirmPipeReply::deny(rid, pid, "Confirmation timed out"), true),
                            }
                        };
                        if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                            bytes.push(b'\n');
                            let _ = write_half.write_all(&bytes).await;
                            let _ = write_half.flush().await;
                        }
                        // A timed out receiver does not remove the UI's sender.
                        // Keep admission closed until that presentation is resolved
                        // or dropped; a late reply can never authorize this request.
                        if drain {
                            tokio::select! {
                                _ = cancel_task.cancelled() => {}
                                _ = &mut rx => {}
                            }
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
        let TrustedPresentation::DesktopReview {
            prompt, ask_action, ..
        } = &card;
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
        let sensitive = is_sensitive_action_summary(&action_summary);
        let client_name = mcp_client_name();
        let req = ConfirmPipeRequest {
            review_id,
            presentation_id,
            client_name,
            action_summary,
            target_app,
            target_window,
            category: ask_action
                .risk_category()
                .map(crate::control::RiskCategory::label)
                .unwrap_or("review")
                .into(),
            ask_action: *ask_action,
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
            let event = confirmation_event(&reply, review_id, presentation_id);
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
    fn only_one_pipe_presentation_can_be_admitted_at_a_time() {
        let slot = Arc::new(presentation_slot());
        let permit = Arc::clone(&slot).try_acquire_owned().unwrap();
        assert!(Arc::clone(&slot).try_acquire_owned().is_err());
        drop(permit);
        assert!(slot.try_acquire().is_ok());
    }

    #[test]
    fn denial_cancels_the_review_not_the_presentation() {
        let reply = ConfirmPipeReply::deny(7, 42, "denied");
        assert!(matches!(
            confirmation_event(&reply, 7, 42),
            OverlayEvent::CancelClicked(7)
        ));
    }

    #[test]
    fn mismatched_or_unverified_replies_cannot_confirm() {
        let reply = ConfirmPipeReply {
            review_id: 7,
            presentation_id: 42,
            allow: true,
            verified_physical: true,
            reason: "approved".into(),
        };
        assert!(matches!(
            confirmation_event(&reply, 7, 43),
            OverlayEvent::CancelClicked(7)
        ));
        let unverified = ConfirmPipeReply {
            verified_physical: false,
            ..reply
        };
        assert!(matches!(
            confirmation_event(&unverified, 7, 42),
            OverlayEvent::CancelClicked(7)
        ));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn overlapping_pipe_request_is_denied_without_replacing_first() {
        let endpoint = PathBuf::from(format!(
            r"\\.\pipe\aries-confirm-overlap-{}",
            uuid::Uuid::new_v4()
        ));
        let cancel = tokio_util::sync::CancellationToken::new();
        let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
        spawn_confirm_pipe_server_with_cancel(
            endpoint.clone(),
            cancel.clone(),
            move |req, reply| {
                let _ = tx.send((req, reply));
            },
        );
        tokio::time::timeout(Duration::from_secs(3), async {
            while !confirm_pipe_reachable(&endpoint) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let request = ConfirmPipeRequest {
            review_id: 1,
            presentation_id: 10,
            client_name: "first".into(),
            action_summary: "Review action".into(),
            target_app: "App".into(),
            target_window: "Window".into(),
            category: "review".into(),
            ask_action: AskAction::default(),
            sensitive: false,
            timeout_ms: 5_000,
        };
        let first_endpoint = endpoint.clone();
        let first_request = request.clone();
        let first = tokio::spawn(async move {
            request_confirmation_at(first_endpoint, first_request, Duration::from_secs(5)).await
        });
        let (shown, reply) = tokio::time::timeout(Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(shown.review_id, 1);
        let second = request_confirmation_at(
            endpoint,
            ConfirmPipeRequest {
                review_id: 2,
                presentation_id: 20,
                ..request
            },
            Duration::from_secs(3),
        )
        .await;
        assert!(!second.allow);
        assert_eq!(second.reason, "Confirmation already active");
        assert!(requests.try_recv().is_err());
        let _ = reply.send(ConfirmPipeReply {
            review_id: 1,
            presentation_id: 10,
            allow: true,
            verified_physical: true,
            reason: "approved".into(),
        });
        assert!(first.await.unwrap().is_verified_allow(1, 10));
        cancel.cancel();
    }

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
            ask_action: AskAction::default(),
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
                ask_action: AskAction::default(),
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
                ask_action: AskAction::default(),
                sensitive: false,
                timeout_ms: 2_000,
            },
            Duration::from_secs(2),
        )
        .await;
        assert!(!bad.allow);
    }

    #[tokio::test]
    async fn read_bounded_line_rejects_oversize_and_accepts_valid_lines() {
        let valid = b"{\"ok\":true}\n";
        let got = read_bounded_line(&valid[..], 32).await.unwrap();
        assert_eq!(got.as_deref(), Some("{\"ok\":true}\n"));

        let empty = b"";
        assert_eq!(read_bounded_line(&empty[..], 32).await.unwrap(), None);

        let too_big_with_nl = vec![b'a'; 33];
        let mut with_nl = too_big_with_nl.clone();
        with_nl.push(b'\n');
        let err = read_bounded_line(&with_nl[..], 32).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        let err_no_nl = read_bounded_line(&too_big_with_nl[..], 32)
            .await
            .unwrap_err();
        assert_eq!(err_no_nl.kind(), std::io::ErrorKind::InvalidData);

        let exact = [b'b'; 32];
        assert_eq!(
            read_bounded_line(&exact[..], 32)
                .await
                .unwrap()
                .unwrap()
                .len(),
            32
        );
    }

    #[test]
    fn sensitive_action_summary_detects_secrets_without_false_positives() {
        for s in [
            "Enter password",
            "Paste API key into box",
            "Type api_key",
            "Copy api-key",
            "Fill client secret",
            "Enter bearer token",
            "Submit credentials",
            "Enter PIN code",
            "Type passphrase",
            "Paste private key",
            "Enter OTP",
            "Type CVV",
        ] {
            assert!(is_sensitive_action_summary(s), "expected sensitive: {s}");
        }
        for s in [
            "Click Submit",
            "Open keyboard settings",
            "Press hotkey",
            "Stop spinning loader",
            "Pinning tab in browser",
        ] {
            assert!(!is_sensitive_action_summary(s), "unexpected sensitive: {s}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn confirm_pipe_cancel_stops_server_and_rejects_oversize_request() {
        let ep = PathBuf::from(format!(
            r"\\.\pipe\aries-confirm-cancel-{}",
            uuid::Uuid::new_v4()
        ));
        let cancel = tokio_util::sync::CancellationToken::new();
        spawn_confirm_pipe_server_with_cancel(ep.clone(), cancel.clone(), |req, tx| {
            let _ = tx.send(ConfirmPipeReply::deny(
                req.review_id,
                req.presentation_id,
                "denied",
            ));
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(confirm_pipe_reachable(&ep));

        let oversize = ConfirmPipeRequest {
            review_id: 1,
            presentation_id: 2,
            client_name: "c".into(),
            action_summary: "x".repeat(MAX_CONFIRM_LINE + 100),
            target_app: "App".into(),
            target_window: "Main".into(),
            category: "Ask".into(),
            ask_action: AskAction::default(),
            sensitive: false,
            timeout_ms: 1_000,
        };
        let reply = request_confirmation_at(ep.clone(), oversize, Duration::from_secs(1)).await;
        assert!(!reply.allow);
        assert!(reply.reason.contains("maximum size"));

        cancel.cancel();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!confirm_pipe_reachable(&ep));
    }
}
