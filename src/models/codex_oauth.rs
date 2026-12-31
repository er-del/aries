//! Personal "Sign in with OpenAI Codex" OAuth 2.0 + PKCE (S256) module.
//!
//! Reference: `reference/9router` (open-sse/providers/registry/codex.js,
//! src/lib/oauth/providers/codex.js, src/lib/oauth/providerHelpers.js,
//! src/lib/oauth/utils/server.js, open-sse/services/tokenRefresh/providers.js,
//! open-sse/services/oauthCredentialManager.js).
//!
//! WARNING: Uses internal ChatGPT/Codex OAuth endpoints that OpenAI may change
//! without notice. Keep for personal use only, behind `[codex_oauth] enabled = true`.
//! Single account only — no account rotation or sharing.
//! Never logs tokens, authorization codes, state, or code verifiers.

use std::{
    fmt,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::config::{CredManStore, CredentialsStore, SecretValue};

/// Public OAuth client ID used by the Codex CLI flow (no client secret).
pub const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub const AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
pub const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
pub const CALLBACK_HOST: &str = "127.0.0.1";
pub const CALLBACK_PORT: u16 = 1455;
pub const CALLBACK_PATH: &str = "/auth/callback";
pub const REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
pub const SCOPE: &str = "openid profile email offline_access";
pub const ORIGINATOR: &str = "codex_cli_rs";
pub const CODEX_CLI_VERSION: &str = "0.177.1";
pub const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300); // 5 minutes
/// Refresh proactively 10 minutes before access token expiry (matches 9router refreshLeadMs).
pub const REFRESH_LEAD_SECS: u64 = 600;
/// Proactively rotate refresh token after 8 days (matches 9router maxRefreshAgeMs).
pub const MAX_REFRESH_AGE_SECS: u64 = 691_200;

/// Single-account Credential Manager base key name.
const CREDMAN_BASE_KEY: &str = "aries_codex_oauth_v1";
/// Keep chunks well below Windows Credential Manager's 2,560-byte hard limit.
const CREDMAN_CHUNK_ASCII_LEN: usize = 1800;
const MAX_CREDMAN_CHUNKS: usize = 64;

const PERMANENT_REFRESH_MARKERS: &[&str] = &[
    "refresh_token_expired",
    "refresh_token_reused",
    "refresh_token_invalidated",
    "invalid_grant",
];

#[derive(Clone, Debug)]
pub struct CodexOAuthEndpoints {
    pub client_id: String,
    pub authorize_url: String,
    pub token_url: String,
    pub redirect_uri: String,
    pub scope: String,
}

impl Default for CodexOAuthEndpoints {
    fn default() -> Self {
        Self {
            client_id: CLIENT_ID.to_string(),
            authorize_url: AUTHORIZE_URL.to_string(),
            token_url: TOKEN_URL.to_string(),
            redirect_uri: REDIRECT_URI.to_string(),
            scope: SCOPE.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CodexOAuthError {
    #[error(
        "Codex OAuth is disabled. Enable it with `[codex_oauth]` and `enabled = true` in your config file."
    )]
    Disabled,
    #[error("Not signed in to OpenAI Codex. Run `aries codex-oauth login` first.")]
    NotSignedIn,
    #[error("Sign-in cancelled or denied: {0}")]
    AccessDenied(String),
    #[error("OAuth state mismatch (stale, tampered, or cross-session callback).")]
    StateMismatch,
    #[error("Callback URL is invalid or missing authorization code: {0}")]
    InvalidCallback(String),
    #[error("Local callback server error: {0}")]
    CallbackServer(String),
    #[error("Sign-in timed out after 5 minutes. Retry or use `--manual` to paste the callback URL.")]
    TimedOut,
    #[error("Token exchange failed: {0}")]
    TokenExchange(String),
    #[error("Session expired or refresh token rejected ({0}). Please run `aries codex-oauth login` again.")]
    ReauthRequired(String),
    #[error("Temporary auth error (existing tokens preserved): {0}")]
    Transient(String),
    #[error("Credential storage error: {0}")]
    Storage(String),
}

/// Non-secret account info extracted from JWT claims.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexAccountInfo {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub chatgpt_account_id: Option<String>,
    #[serde(default)]
    pub chatgpt_plan_type: Option<String>,
}

/// Single-account token set. Debug is redacted and secret strings are zeroized on drop.
#[derive(Clone, Serialize, Deserialize)]
pub struct CodexTokenSet {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default)]
    pub id_token: Option<String>,
    /// Unix epoch seconds when `access_token` expires.
    pub expires_at: u64,
    /// Unix epoch seconds when tokens were last obtained or refreshed (for 8-day proactive refresh).
    pub last_refresh_at: u64,
    #[serde(default)]
    pub account: CodexAccountInfo,
}

impl fmt::Debug for CodexTokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodexTokenSet")
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("id_token", &self.id_token.as_ref().map(|_| "[REDACTED]"))
            .field("expires_at", &self.expires_at)
            .field("last_refresh_at", &self.last_refresh_at)
            .field("account", &self.account)
            .finish()
    }
}

impl Drop for CodexTokenSet {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
        if let Some(id) = self.id_token.as_mut() {
            id.zeroize();
        }
    }
}

impl CodexTokenSet {
    /// Returns true if the access token is near expiry (within 10 minutes)
    /// or the refresh token has not been rotated for 8 days.
    pub fn should_refresh(&self, now_unix: u64) -> bool {
        if now_unix.saturating_add(REFRESH_LEAD_SECS) >= self.expires_at {
            return true;
        }
        if !self.refresh_token.is_empty()
            && now_unix.saturating_sub(self.last_refresh_at) >= MAX_REFRESH_AGE_SECS
        {
            return true;
        }
        false
    }
}

/// Non-secret account summary safe for CLI/UI display.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexStatusSummary {
    pub signed_in: bool,
    pub email: Option<String>,
    pub chatgpt_account_id: Option<String>,
    pub chatgpt_plan_type: Option<String>,
    pub expires_at: Option<u64>,
    pub last_refresh_at: Option<u64>,
    pub needs_refresh: bool,
}

/// Storage abstraction so unit tests never touch Windows Credential Manager.
pub trait CodexSecretStore: Send + Sync {
    fn load(&self) -> Result<Option<CodexTokenSet>, CodexOAuthError>;
    fn save(&self, tokens: &CodexTokenSet) -> Result<(), CodexOAuthError>;
    fn delete(&self) -> Result<(), CodexOAuthError>;
}

#[derive(Serialize, Deserialize)]
struct ChunkManifest {
    v: u8,
    chunks: usize,
}

/// Windows Credential Manager store with chunked ASCII encoding so large JWT sets
/// never hit the 2,560-byte `CRED_MAX_CREDENTIAL_BLOB_SIZE` limit.
/// Chunks are written before the manifest is updated for atomic replacement.
#[derive(Default)]
pub struct CredManCodexStore {
    store: CredManStore,
}

impl CodexSecretStore for CredManCodexStore {
    fn load(&self) -> Result<Option<CodexTokenSet>, CodexOAuthError> {
        let Some(secret) = self
            .store
            .lookup(CREDMAN_BASE_KEY)
            .map_err(|e| CodexOAuthError::Storage(e.to_string()))?
        else {
            return Ok(None);
        };
        let manifest: ChunkManifest = serde_json::from_str(secret.expose())
            .map_err(|e| CodexOAuthError::Storage(format!("Corrupt Codex token manifest: {e}")))?;
        if manifest.v != 1 || manifest.chunks == 0 || manifest.chunks > MAX_CREDMAN_CHUNKS {
            return Err(CodexOAuthError::Storage("Invalid Codex token manifest".into()));
        }
        let mut combined = Zeroizing::new(String::new());
        for idx in 0..manifest.chunks {
            let cname = format!("{CREDMAN_BASE_KEY}_c{idx}");
            let part = self
                .store
                .lookup(&cname)
                .map_err(|e| CodexOAuthError::Storage(e.to_string()))?
                .ok_or_else(|| {
                    CodexOAuthError::Storage(format!(
                        "Missing Codex token chunk {idx}/{}",
                        manifest.chunks
                    ))
                })?;
            combined.push_str(part.expose());
        }
        let raw = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(combined.as_bytes())
                .map_err(|e| CodexOAuthError::Storage(format!("Corrupt Codex token data: {e}")))?,
        );
        let tokens = serde_json::from_slice::<CodexTokenSet>(&raw)
            .map_err(|e| CodexOAuthError::Storage(format!("Corrupt Codex token JSON: {e}")))?;
        Ok(Some(tokens))
    }

    fn save(&self, tokens: &CodexTokenSet) -> Result<(), CodexOAuthError> {
        let old_count = self
            .store
            .lookup(CREDMAN_BASE_KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<ChunkManifest>(s.expose()).ok())
            .filter(|m| m.v == 1)
            .map(|m| m.chunks)
            .unwrap_or(0);

        let json = Zeroizing::new(
            serde_json::to_string(tokens).map_err(|e| CodexOAuthError::Storage(e.to_string()))?,
        );
        let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(json.as_bytes()));
        let chunks: Vec<&str> = encoded
            .as_bytes()
            .chunks(CREDMAN_CHUNK_ASCII_LEN)
            .map(|b| std::str::from_utf8(b).unwrap_or(""))
            .collect();
        if chunks.is_empty() || chunks.len() > MAX_CREDMAN_CHUNKS {
            return Err(CodexOAuthError::Storage(format!(
                "Codex token payload out of bounds ({} chunks)",
                chunks.len()
            )));
        }
        // Write all chunks BEFORE committing the manifest so a crash never leaves a half-written record.
        for (idx, part) in chunks.iter().enumerate() {
            let cname = format!("{CREDMAN_BASE_KEY}_c{idx}");
            self.store
                .store(&cname, &SecretValue::new(*part))
                .map_err(|e| CodexOAuthError::Storage(e.to_string()))?;
        }
        let manifest = serde_json::to_string(&ChunkManifest {
            v: 1,
            chunks: chunks.len(),
        })
        .map_err(|e| CodexOAuthError::Storage(e.to_string()))?;
        self.store
            .store(CREDMAN_BASE_KEY, &SecretValue::new(manifest))
            .map_err(|e| CodexOAuthError::Storage(e.to_string()))?;
        // Remove stale trailing chunks if the new record is smaller.
        for idx in chunks.len()..old_count {
            let _ = self.store.remove(&format!("{CREDMAN_BASE_KEY}_c{idx}"));
        }
        Ok(())
    }

    fn delete(&self) -> Result<(), CodexOAuthError> {
        let count = self
            .store
            .lookup(CREDMAN_BASE_KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<ChunkManifest>(s.expose()).ok())
            .filter(|m| m.v == 1)
            .map(|m| m.chunks)
            .unwrap_or(16);
        let _ = self.store.remove(CREDMAN_BASE_KEY);
        for idx in 0..count {
            let _ = self.store.remove(&format!("{CREDMAN_BASE_KEY}_c{idx}"));
        }
        Ok(())
    }
}

/// PKCE verifier/challenge pair and CSRF state generated for one login attempt.
#[derive(Clone)]
pub struct PkceSession {
    pub code_verifier: String,
    pub code_challenge: String,
    pub state: String,
}

impl Drop for PkceSession {
    fn drop(&mut self) {
        self.code_verifier.zeroize();
        self.state.zeroize();
    }
}

/// Generate a cryptographically random PKCE S256 verifier/challenge pair and OAuth state.
pub fn generate_pkce_session() -> Result<PkceSession, CodexOAuthError> {
    let rng = SystemRandom::new();
    let mut verifier_bytes = [0u8; 32];
    rng.fill(&mut verifier_bytes)
        .map_err(|_| CodexOAuthError::Transient("RNG failed for PKCE verifier".into()))?;
    let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);

    let challenge_hash = digest::digest(&digest::SHA256, code_verifier.as_bytes());
    let code_challenge = URL_SAFE_NO_PAD.encode(challenge_hash.as_ref());

    let mut state_bytes = [0u8; 32];
    rng.fill(&mut state_bytes)
        .map_err(|_| CodexOAuthError::Transient("RNG failed for OAuth state".into()))?;
    let state = URL_SAFE_NO_PAD.encode(state_bytes);

    Ok(PkceSession {
        code_verifier,
        code_challenge,
        state,
    })
}

/// Build the OpenAI Codex OAuth authorization URL matching `reference/9router`.
pub fn build_authorize_url(
    endpoints: &CodexOAuthEndpoints,
    session: &PkceSession,
) -> Result<String, CodexOAuthError> {
    let mut url = Url::parse(&endpoints.authorize_url)
        .map_err(|e| CodexOAuthError::InvalidCallback(format!("Invalid authorize URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &endpoints.client_id)
        .append_pair("redirect_uri", &endpoints.redirect_uri)
        .append_pair("scope", &endpoints.scope)
        .append_pair("code_challenge", &session.code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("id_token_add_organizations", "true")
        .append_pair("codex_cli_simplified_flow", "true")
        .append_pair("originator", ORIGINATOR)
        .append_pair("state", &session.state);
    Ok(url.into())
}

/// Extract authorization code from either a full callback URL (`http://localhost:1455/auth/callback?code=...&state=...`)
/// or a relative path (`/auth/callback?code=...&state=...`), validating `state` in constant-time.
pub fn parse_and_verify_callback(
    raw_url: &str,
    expected_state: &str,
) -> Result<String, CodexOAuthError> {
    let trimmed = raw_url.trim();
    let parsed = if trimmed.starts_with('/') {
        Url::parse(&format!("http://localhost:{CALLBACK_PORT}{trimmed}"))
    } else {
        Url::parse(trimmed)
    }
    .map_err(|e| CodexOAuthError::InvalidCallback(format!("Could not parse callback URL: {e}")))?;

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error: Option<String> = None;
    let mut error_description: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => error_description = Some(v.into_owned()),
            _ => {}
        }
    }

    if let Some(err) = error {
        let msg = error_description.unwrap_or(err);
        return Err(CodexOAuthError::AccessDenied(msg));
    }

    let got_state = state.ok_or(CodexOAuthError::StateMismatch)?;
    if !constant_time_eq(got_state.as_bytes(), expected_state.as_bytes()) {
        return Err(CodexOAuthError::StateMismatch);
    }

    code.filter(|c| !c.trim().is_empty())
        .ok_or_else(|| CodexOAuthError::InvalidCallback("Missing `code` parameter".into()))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Reject non-loopback `Origin` headers to prevent cross-site login-CSRF against 127.0.0.1:1455.
fn is_loopback_origin(origin: &str) -> bool {
    if origin.is_empty() {
        return true;
    }
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
}

/// Bind `127.0.0.1:1455` (or a specified port for tests) and wait up to `timeout`
/// for a single `/auth/callback` navigation matching `expected_state`.
pub async fn wait_for_local_callback(
    bind_addr: SocketAddr,
    expected_state: &str,
    timeout: Duration,
) -> Result<String, CodexOAuthError> {
    let listener = TcpListener::bind(bind_addr).await.map_err(|e| {
        CodexOAuthError::CallbackServer(format!(
            "Could not bind {bind_addr} ({e}). Close anything using port {} or use `--manual`.",
            bind_addr.port()
        ))
    })?;

    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(CodexOAuthError::TimedOut);
        }
        let (mut stream, _) = tokio::time::timeout(remaining, listener.accept())
            .await
            .map_err(|_| CodexOAuthError::TimedOut)?
            .map_err(|e| CodexOAuthError::CallbackServer(e.to_string()))?;

        let mut buf = [0u8; 8192];
        let n = match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => continue,
        };
        let req = String::from_utf8_lossy(&buf[..n]);
        let mut lines = req.lines();
        let Some(request_line) = lines.next() else {
            continue;
        };
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("");

        let origin = lines
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case("origin").then(|| v.trim())
            })
            .unwrap_or("");
        if !is_loopback_origin(origin) {
            let _ = write_http_response(&mut stream, 403, "Forbidden", "Non-loopback origin rejected.").await;
            continue;
        }

        if method != "GET" || !(target.starts_with(CALLBACK_PATH) || target.starts_with("/callback")) {
            let _ = write_http_response(&mut stream, 404, "Not Found", "Not found.").await;
            continue;
        }

        match parse_and_verify_callback(target, expected_state) {
            Ok(code) => {
                let _ = write_html_result(
                    &mut stream,
                    200,
                    true,
                    "Sign-in complete. You can close this browser tab and return to Aries.",
                )
                .await;
                return Ok(code);
            }
            Err(CodexOAuthError::StateMismatch) => {
                let _ = write_html_result(
                    &mut stream,
                    400,
                    false,
                    "State verification failed. Please restart sign-in from Aries.",
                )
                .await;
                return Err(CodexOAuthError::StateMismatch);
            }
            Err(e) => {
                let _ = write_html_result(&mut stream, 400, false, &e.to_string()).await;
                return Err(e);
            }
        }
    }
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

async fn write_html_result(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    ok: bool,
    message: &str,
) -> std::io::Result<()> {
    let title = if ok {
        "Authentication Successful"
    } else {
        "Authentication Failed"
    };
    let color = if ok { "#22c55e" } else { "#ef4444" };
    let safe_msg = escape_html(message);
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{font-family:system-ui;display:flex;justify-content:center;align-items:center;\
         height:100vh;margin:0;background:#f5f5f5}}.c{{text-align:center;padding:2rem;background:#fff;\
         border-radius:8px;box-shadow:0 2px 10px rgba(0,0,0,.1)}}h1{{color:{color};margin:0 0 .5rem}}\
         p{{color:#555}}</style></head><body><div class=\"c\"><h1>{title}</h1><p>{safe_msg}</p></div></body></html>"
    );
    let reason = if ok { "OK" } else { "Bad Request" };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

/// Decode the payload segment of a JWT (without verifying signature; used solely
/// to read non-secret display/header claims such as `chatgpt_account_id` and `email`).
fn decode_jwt_payload(jwt: &str) -> Option<Value> {
    let mut parts = jwt.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&decoded).ok()
}

/// Extract `email`, `chatgpt_account_id`, and `chatgpt_plan_type` matching 9router's `extractCodexAccountInfo`.
pub fn extract_account_info(id_token: Option<&str>, access_token: &str) -> CodexAccountInfo {
    let mut info = CodexAccountInfo::default();
    if let Some(payload) = id_token.and_then(decode_jwt_payload) {
        info.email = payload
            .get("email")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let auth = payload.get("https://api.openai.com/auth");
        info.chatgpt_account_id = auth
            .and_then(|a| a.get("chatgpt_account_id"))
            .or_else(|| payload.get("account_id"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        info.chatgpt_plan_type = auth
            .and_then(|a| a.get("chatgpt_plan_type"))
            .or_else(|| payload.get("plan_type"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
    }
    if info.email.is_none()
        && let Some(payload) = decode_jwt_payload(access_token)
    {
        info.email = payload
            .get("email")
            .or_else(|| payload.get("preferred_username"))
            .or_else(|| payload.get("sub"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
    }
    info
}

fn is_permanent_refresh_error(body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let parsed_code = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/code")
                .or_else(|| v.get("error"))
                .or_else(|| v.get("error_code"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
        });
    for marker in PERMANENT_REFRESH_MARKERS {
        if lower.contains(marker) {
            return Some(parsed_code.unwrap_or_else(|| (*marker).to_string()));
        }
    }
    None
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Deserialize)]
struct TokenResponseBody {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// Manages single-account Codex OAuth login, single-flight token refresh, and logout.
pub struct CodexOAuthManager {
    endpoints: CodexOAuthEndpoints,
    store: Arc<dyn CodexSecretStore>,
    http: reqwest::Client,
    /// Serializes token refreshes so a rotating refresh token is never sent twice concurrently.
    refresh_lock: Mutex<()>,
}

impl CodexOAuthManager {
    pub fn new(endpoints: CodexOAuthEndpoints, store: Arc<dyn CodexSecretStore>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();
        Self {
            endpoints,
            store,
            http,
            refresh_lock: Mutex::new(()),
        }
    }

    pub fn production() -> Self {
        Self::new(
            CodexOAuthEndpoints::default(),
            Arc::new(CredManCodexStore::default()),
        )
    }

    pub fn endpoints(&self) -> &CodexOAuthEndpoints {
        &self.endpoints
    }

    /// Exchange an authorization code + PKCE verifier for tokens (form-urlencoded, no secret)
    /// and persist atomically into the secret store.
    pub async fn exchange_code(
        &self,
        code: &str,
        code_verifier: &str,
    ) -> Result<CodexTokenSet, CodexOAuthError> {
        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", self.endpoints.client_id.as_str()),
            ("code", code),
            ("redirect_uri", self.endpoints.redirect_uri.as_str()),
            ("code_verifier", code_verifier),
        ];
        let resp = self
            .http
            .post(&self.endpoints.token_url)
            .header("Accept", "application/json")
            .form(&form)
            .send()
            .await
            .map_err(|e| CodexOAuthError::TokenExchange(e.to_string()))?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(CodexOAuthError::TokenExchange(format!(
                "HTTP {status}: {}",
                body.chars().take(300).collect::<String>()
            )));
        }
        let parsed: TokenResponseBody = serde_json::from_str(&body)
            .map_err(|e| CodexOAuthError::TokenExchange(format!("Invalid JSON: {e}")))?;

        let now = now_unix();
        let expires_at = now.saturating_add(parsed.expires_in.unwrap_or(3600));
        let account = extract_account_info(parsed.id_token.as_deref(), &parsed.access_token);
        let tokens = CodexTokenSet {
            access_token: parsed.access_token,
            refresh_token: parsed.refresh_token.unwrap_or_default(),
            id_token: parsed.id_token,
            expires_at,
            last_refresh_at: now,
            account,
        };
        self.store.save(&tokens)?;
        Ok(tokens)
    }

    /// Return a valid access token and account ID, proactively refreshing (single-flight)
    /// when within 10 minutes of expiry or after 8 days since last refresh.
    pub async fn valid_credentials(&self) -> Result<(SecretValue, Option<String>), CodexOAuthError> {
        let tokens = self.store.load()?.ok_or(CodexOAuthError::NotSignedIn)?;
        if !tokens.should_refresh(now_unix()) {
            return Ok((
                SecretValue::new(tokens.access_token.clone()),
                tokens.account.chatgpt_account_id.clone(),
            ));
        }
        self.refresh_locked(Some(&tokens.access_token)).await
    }

    /// Force a single-flight token refresh (e.g., after receiving HTTP 401 from the API).
    pub async fn force_refresh(&self) -> Result<(SecretValue, Option<String>), CodexOAuthError> {
        self.refresh_locked(None).await
    }

    async fn refresh_locked(
        &self,
        rejected_access_token: Option<&str>,
    ) -> Result<(SecretValue, Option<String>), CodexOAuthError> {
        let _guard = self.refresh_lock.lock().await;
        let current = self.store.load()?.ok_or(CodexOAuthError::NotSignedIn)?;
        let now = now_unix();

        // Another concurrent caller may have already completed rotation while we waited for the lock.
        if let Some(old_tok) = rejected_access_token
            && current.access_token != old_tok
            && !current.should_refresh(now)
        {
            return Ok((
                SecretValue::new(current.access_token.clone()),
                current.account.chatgpt_account_id.clone(),
            ));
        }

        if current.refresh_token.is_empty() {
            return Err(CodexOAuthError::ReauthRequired(
                "missing refresh_token".into(),
            ));
        }

        // Matches `refreshCodexToken` in reference/9router/open-sse/services/tokenRefresh/providers.js:
        // JSON body with client_id, grant_type=refresh_token, refresh_token.
        let payload = serde_json::json!({
            "client_id": self.endpoints.client_id,
            "grant_type": "refresh_token",
            "refresh_token": current.refresh_token,
        });
        let resp = self
            .http
            .post(&self.endpoints.token_url)
            .header("Accept", "application/json")
            .json(&payload)
            .send()
            .await
            .map_err(|e| CodexOAuthError::Transient(e.to_string()))?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            if let Some(code) = is_permanent_refresh_error(&body) {
                return Err(CodexOAuthError::ReauthRequired(code));
            }
            return Err(CodexOAuthError::Transient(format!(
                "HTTP {status}: {}",
                body.chars().take(300).collect::<String>()
            )));
        }

        let parsed: TokenResponseBody = serde_json::from_str(&body)
            .map_err(|e| CodexOAuthError::Transient(format!("Invalid refresh JSON: {e}")))?;

        let id_token = parsed.id_token.or_else(|| current.id_token.clone());
        let extracted = extract_account_info(id_token.as_deref(), &parsed.access_token);
        let account = CodexAccountInfo {
            email: extracted.email.or_else(|| current.account.email.clone()),
            chatgpt_account_id: extracted
                .chatgpt_account_id
                .or_else(|| current.account.chatgpt_account_id.clone()),
            chatgpt_plan_type: extracted
                .chatgpt_plan_type
                .or_else(|| current.account.chatgpt_plan_type.clone()),
        };

        let rotated = CodexTokenSet {
            access_token: parsed.access_token,
            refresh_token: parsed
                .refresh_token
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| current.refresh_token.clone()),
            id_token,
            expires_at: now.saturating_add(parsed.expires_in.unwrap_or(3600)),
            last_refresh_at: now,
            account,
        };
        // Persist rotated refresh token atomically before returning it to callers.
        self.store.save(&rotated)?;
        Ok((
            SecretValue::new(rotated.access_token.clone()),
            rotated.account.chatgpt_account_id.clone(),
        ))
    }

    pub fn status(&self) -> Result<CodexStatusSummary, CodexOAuthError> {
        let Some(tokens) = self.store.load()? else {
            return Ok(CodexStatusSummary::default());
        };
        let now = now_unix();
        Ok(CodexStatusSummary {
            signed_in: true,
            email: tokens.account.email.clone(),
            chatgpt_account_id: tokens.account.chatgpt_account_id.clone(),
            chatgpt_plan_type: tokens.account.chatgpt_plan_type.clone(),
            expires_at: Some(tokens.expires_at),
            last_refresh_at: Some(tokens.last_refresh_at),
            needs_refresh: tokens.should_refresh(now),
        })
    }

    /// Delete stored tokens (local logout).
    pub fn logout(&self) -> Result<(), CodexOAuthError> {
        self.store.delete()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct MemStore(Mutex<Option<CodexTokenSet>>);

    impl CodexSecretStore for MemStore {
        fn load(&self) -> Result<Option<CodexTokenSet>, CodexOAuthError> {
            Ok(self.0.try_lock().ok().and_then(|g| g.clone()))
        }
        fn save(&self, tokens: &CodexTokenSet) -> Result<(), CodexOAuthError> {
            *self.0.try_lock().unwrap() = Some(tokens.clone());
            Ok(())
        }
        fn delete(&self) -> Result<(), CodexOAuthError> {
            *self.0.try_lock().unwrap() = None;
            Ok(())
        }
    }

    fn make_jwt(payload: Value) -> String {
        let h = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
        let p = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
        format!("{h}.{p}.sig")
    }

    async fn spawn_mock_token_server(
        responses: Vec<(u16, String)>,
    ) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let handle = tokio::spawn(async move {
            for (status, body) in responses {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                hits_c.fetch_add(1, Ordering::SeqCst);
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
                let _ = s.flush().await;
            }
        });
        (format!("http://{addr}/oauth/token"), hits, handle)
    }

    #[test]
    fn pkce_session_uses_s256_and_valid_auth_url() {
        let session = generate_pkce_session().unwrap();
        assert!(session.code_verifier.len() >= 43);
        let expected_challenge = URL_SAFE_NO_PAD
            .encode(digest::digest(&digest::SHA256, session.code_verifier.as_bytes()).as_ref());
        assert_eq!(session.code_challenge, expected_challenge);

        let url_str = build_authorize_url(&CodexOAuthEndpoints::default(), &session).unwrap();
        let url = Url::parse(&url_str).unwrap();
        assert_eq!(url.origin().ascii_serialization(), "https://auth.openai.com");
        assert_eq!(url.path(), "/oauth/authorize");
        let pairs: std::collections::BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(pairs.get("client_id").map(|s| s.as_ref()), Some(CLIENT_ID));
        assert_eq!(pairs.get("code_challenge_method").map(|s| s.as_ref()), Some("S256"));
        assert_eq!(pairs.get("redirect_uri").map(|s| s.as_ref()), Some(REDIRECT_URI));
        assert_eq!(pairs.get("originator").map(|s| s.as_ref()), Some(ORIGINATOR));
        assert_eq!(pairs.get("state").map(|s| s.as_ref()), Some(session.state.as_str()));
    }

    #[test]
    fn callback_rejects_state_mismatch_and_parses_full_url() {
        assert_eq!(
            parse_and_verify_callback(
                "http://localhost:1455/auth/callback?code=abc123&state=good",
                "bad"
            ),
            Err(CodexOAuthError::StateMismatch)
        );
        assert_eq!(
            parse_and_verify_callback(
                "http://localhost:1455/auth/callback?code=abc123&state=good",
                "good"
            ),
            Ok("abc123".into())
        );
    }

    #[test]
    fn extracts_account_id_and_plan_from_id_token() {
        let id_tok = make_jwt(serde_json::json!({
            "email": "user@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acct_123",
                "chatgpt_plan_type": "free"
            }
        }));
        let info = extract_account_info(Some(&id_tok), "opaque");
        assert_eq!(info.email.as_deref(), Some("user@example.com"));
        assert_eq!(info.chatgpt_account_id.as_deref(), Some("acct_123"));
        assert_eq!(info.chatgpt_plan_type.as_deref(), Some("free"));
    }

    #[test]
    fn should_refresh_near_expiry_or_after_8_days() {
        let now = 1_700_000_000u64;
        let fresh = CodexTokenSet {
            access_token: "a".into(),
            refresh_token: "r".into(),
            id_token: None,
            expires_at: now + 3600,
            last_refresh_at: now,
            account: CodexAccountInfo::default(),
        };
        assert!(!fresh.should_refresh(now));
        assert!(fresh.should_refresh(now + 3600 - REFRESH_LEAD_SECS));

        let mut stale = fresh.clone();
        stale.expires_at = now + 999_999;
        stale.last_refresh_at = now - MAX_REFRESH_AGE_SECS;
        assert!(stale.should_refresh(now));
    }

    #[tokio::test]
    async fn exchange_code_and_rotate_refresh_token() {
        let id_tok = make_jwt(serde_json::json!({
            "email": "me@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acct_42",
                "chatgpt_plan_type": "plus"
            }
        }));
        let exchange_body = serde_json::json!({
            "access_token": "at_1",
            "refresh_token": "rt_1",
            "id_token": id_tok,
            "expires_in": 3600
        })
        .to_string();
        let refresh_body = serde_json::json!({
            "access_token": "at_2",
            "refresh_token": "rt_2",
            "expires_in": 3600
        })
        .to_string();
        let (token_url, hits, handle) = spawn_mock_token_server(vec![
            (200, exchange_body),
            (200, refresh_body),
        ])
        .await;

        let store = Arc::new(MemStore::default());
        let endpoints = CodexOAuthEndpoints {
            token_url,
            ..CodexOAuthEndpoints::default()
        };
        let mgr = CodexOAuthManager::new(endpoints, store.clone());

        let tok = mgr.exchange_code("code_1", "verifier_1").await.unwrap();
        assert_eq!(tok.access_token, "at_1");
        assert_eq!(tok.refresh_token, "rt_1");
        assert_eq!(tok.account.chatgpt_account_id.as_deref(), Some("acct_42"));

        let (new_at, acct) = mgr.force_refresh().await.unwrap();
        assert_eq!(new_at.expose(), "at_2");
        assert_eq!(acct.as_deref(), Some("acct_42"));
        assert_eq!(store.load().unwrap().unwrap().refresh_token, "rt_2");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        handle.abort();
    }

    #[tokio::test]
    async fn permanent_refresh_rejection_asks_to_reauth() {
        let (token_url, _hits, handle) = spawn_mock_token_server(vec![(
            401,
            r#"{"error":{"code":"refresh_token_reused","message":"Token already used"}}"#.into(),
        )])
        .await;
        let store = Arc::new(MemStore::default());
        store
            .save(&CodexTokenSet {
                access_token: "old".into(),
                refresh_token: "rt_old".into(),
                id_token: None,
                expires_at: 1,
                last_refresh_at: 1,
                account: CodexAccountInfo::default(),
            })
            .unwrap();
        let endpoints = CodexOAuthEndpoints {
            token_url,
            ..CodexOAuthEndpoints::default()
        };
        let mgr = CodexOAuthManager::new(endpoints, store);
        let err = mgr.force_refresh().await.unwrap_err();
        assert!(matches!(err, CodexOAuthError::ReauthRequired(code) if code == "refresh_token_reused"));
        handle.abort();
    }
}
