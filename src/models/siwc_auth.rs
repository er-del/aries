//! "Sign in with CodexOAuth" (OpenAI SIWC — token sharing for open-source apps).
//! Implements dynamic OAuth 2.0 Authorization Code + PKCE (S256), OpenID discovery + JWKS
//! ID-token signature/claim validation (`ring`), strict `chatgpt.tokens.use.direct` scope gating,
//! single-flight rotating refresh tokens stored only in Windows Credential Manager (or owner-only
//! fallback on non-Windows), and remote refresh-token revocation on sign-out.
//!
//! Strictly follows https://developers.openai.com/siwc/token-sharing-open-source:
//! - Never calls `chatgpt.com/backend-api`.
//! - Never reuses another app's `client_id` or tokens (`agent_name_hint = "Aries"` on initial reg only).
//! - Never logs tokens, `id_token_hint` URLs, or exposes tokens to the frontend UI.

use std::{
    fmt, fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature::{self, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::config::{CredManStore, SecretValue};

pub const DEFAULT_AUTHORIZE_URL: &str = "https://auth.openai.com/api/accounts/authorize";
pub const DEFAULT_TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
pub const DEFAULT_DISCOVERY_URL: &str = "https://auth.openai.com/.well-known/openid-configuration";
pub const DEFAULT_ISSUER: &str = "https://auth.openai.com";
pub const DEFAULT_RESOURCE: &str = "https://api.openai.com/v1";
pub const DYNAMIC_AGENT_CLIENT_ID: &str = "dynamic_agent_client";
pub const AGENT_NAME_HINT: &str = "Aries";
pub const OAUTH_SCOPE: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub const REQUIRED_DIRECT_SCOPE: &str = "chatgpt.tokens.use.direct";
pub const CALLBACK_PATH: &str = "/auth/callback";
pub const USAGE_SETTINGS_URL: &str = "https://chatgpt.com/settings/usage";
/// Refresh proactively 2 minutes before expiry.
const REFRESH_SKEW_SECS: u64 = 120;

const TERMINAL_REFRESH_CODES: &[&str] = &[
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];

#[derive(Clone, Debug)]
pub struct SiwcEndpoints {
    pub authorize_url: String,
    pub token_url: String,
    pub discovery_url: String,
    pub issuer: String,
    pub resource: String,
    pub agent_name_hint: String,
}

impl Default for SiwcEndpoints {
    fn default() -> Self {
        Self {
            authorize_url: DEFAULT_AUTHORIZE_URL.into(),
            token_url: DEFAULT_TOKEN_URL.into(),
            discovery_url: DEFAULT_DISCOVERY_URL.into(),
            issuer: DEFAULT_ISSUER.into(),
            resource: DEFAULT_RESOURCE.into(),
            agent_name_hint: AGENT_NAME_HINT.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SiwcError {
    #[error("Sign-in cancelled or denied: {0}")]
    AccessDenied(String),
    #[error(
        "Permission '{REQUIRED_DIRECT_SCOPE}' was not granted. ChatGPT plan usage cannot run without it."
    )]
    MissingDirectScope,
    #[error("OAuth state verification failed (possible stale or tampered callback).")]
    InvalidState,
    #[error("Registration callback missing issued client_id.")]
    MissingIssuedClientId,
    #[error("Callback returned a different client_id than the selected account.")]
    MismatchedClientId,
    #[error("ID token verification failed: {0}")]
    InvalidIdToken(String),
    #[error("Sign in again required: {0}")]
    ReauthRequired(String),
    #[error("Invalid client configuration: {0}")]
    InvalidClient(String),
    #[error("Temporary OpenAI auth error (tokens preserved): {0}")]
    Transient(String),
    #[error("Credential storage error: {0}")]
    Storage(String),
    #[error("Callback listener error: {0}")]
    Callback(String),
}

/// Non-secret account registration metadata persisted in `siwc_registry.json`.
/// Tokens are NEVER stored here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiwcAccountRecord {
    pub account_id: String,
    pub client_id: String,
    pub subject: String,
    pub email: String,
    pub label: String,
    #[serde(default)]
    pub selected_model_slug: Option<String>,
}

/// Non-secret registry file tracking `ext_agent_host_id` and saved account->client_id mappings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiwcRegistry {
    pub ext_agent_host_id: String,
    #[serde(default)]
    pub active_account_id: Option<String>,
    /// Issued `oaiapp_...` client_id saved on callback arrival so retries after `invalid_grant`
    /// or a closed browser tab reuse the same registration instead of creating duplicate agents.
    /// Cleared on success, `invalid_client`, or explicit user reset (`clear_pending_registration`).
    #[serde(default)]
    pub pending_client_id: Option<String>,
    #[serde(default)]
    pub accounts: Vec<SiwcAccountRecord>,
}

impl SiwcRegistry {
    pub fn new_with_uuid_host() -> Self {
        Self {
            ext_agent_host_id: format!("urn:uuid:{}", Uuid::new_v4()),
            active_account_id: None,
            pending_client_id: None,
            accounts: Vec::new(),
        }
    }

    pub fn load_or_create(path: &Path) -> Result<Self, SiwcError> {
        if let Ok(raw) = fs::read_to_string(path)
            && let Ok(reg) = serde_json::from_str::<Self>(&raw)
            && !reg.ext_agent_host_id.trim().is_empty()
        {
            return Ok(reg);
        }
        let reg = Self::new_with_uuid_host();
        reg.save(path)?;
        Ok(reg)
    }

    pub fn save(&self, path: &Path) -> Result<(), SiwcError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| SiwcError::Storage(e.to_string()))?;
        }
        let tmp = path.with_extension(format!("json.{}.tmp", Uuid::new_v4()));
        let bytes =
            serde_json::to_vec_pretty(self).map_err(|e| SiwcError::Storage(e.to_string()))?;
        {
            use std::io::Write;
            let mut file = fs::File::create(&tmp).map_err(|e| SiwcError::Storage(e.to_string()))?;
            file.write_all(&bytes)
                .map_err(|e| SiwcError::Storage(e.to_string()))?;
            file.sync_all()
                .map_err(|e| SiwcError::Storage(e.to_string()))?;
        }
        fs::rename(&tmp, path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            SiwcError::Storage(e.to_string())
        })
    }

    pub fn active_account(&self) -> Option<&SiwcAccountRecord> {
        let id = self.active_account_id.as_deref()?;
        self.accounts.iter().find(|a| a.account_id == id)
    }
}

/// Safe non-secret summary passed to UI layers (contains ZERO tokens).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiwcAccountSummary {
    pub connected: bool,
    pub account_id: String,
    pub label: String,
    pub email: String,
    pub has_direct_scope: bool,
    pub selected_model_slug: String,
    pub expires_at_unix: u64,
}

/// Secret token set stored strictly in OS keychain / owner-only store.
/// Implements redacted `Debug` and zeroizes token strings on drop.
#[derive(Clone, Serialize, Deserialize)]
pub struct SiwcTokenSet {
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: String,
    pub token_type: String,
    pub expires_at: u64,
    #[serde(default)]
    pub earliest_refresh_at: Option<u64>,
    pub scopes: Vec<String>,
    pub saved_at: u64,
}

impl fmt::Debug for SiwcTokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SiwcTokenSet")
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("id_token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .field("scopes", &self.scopes)
            .finish()
    }
}

impl Drop for SiwcTokenSet {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
        self.id_token.zeroize();
    }
}

impl SiwcTokenSet {
    pub fn has_direct_scope(&self) -> bool {
        self.scopes.iter().any(|s| s == REQUIRED_DIRECT_SCOPE)
    }

    pub fn needs_refresh(&self, now_unix: u64) -> bool {
        now_unix.saturating_add(REFRESH_SKEW_SECS) >= self.expires_at
    }
}

/// Storage abstraction so tests never touch real Windows Credential Manager.
pub trait SiwcSecretStore: Send + Sync {
    fn load_tokens(&self, account_id: &str) -> Result<Option<SiwcTokenSet>, SiwcError>;
    fn save_tokens(&self, account_id: &str, tokens: &SiwcTokenSet) -> Result<(), SiwcError>;
    fn delete_tokens(&self, account_id: &str) -> Result<(), SiwcError>;
}

/// Safe non-secret diagnostic trace written to `%LOCALAPPDATA%\Aries\telemetry\siwc_trace.log`.
/// NEVER pass tokens, auth codes, state, nonce, emails, or `auth_url` here.
pub fn trace_siwc(stage: &str) {
    if cfg!(test) {
        return;
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let Some(base) = base else { return };
    let dir = base.join("Aries").join("telemetry");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("siwc_trace.log");
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {stage}", now_unix());
    }
}

/// Chunk size for Windows Credential Manager entries (strictly below the 2,560-byte hard limit).
const CREDMAN_CHUNK_ASCII_LEN: usize = 1800;
const MAX_CREDMAN_CHUNKS: usize = 64;

#[derive(Serialize, Deserialize)]
struct ChunkManifest {
    v: u8,
    chunks: usize,
}

trait KeychainKv: Send + Sync {
    fn read_entry(&self, name: &str) -> Result<Option<SecretValue>, SiwcError>;
    fn write_entry(&self, name: &str, value: &SecretValue) -> Result<(), SiwcError>;
    fn remove_entry(&self, name: &str) -> Result<(), SiwcError>;
}

impl KeychainKv for CredManStore {
    fn read_entry(&self, name: &str) -> Result<Option<SecretValue>, SiwcError> {
        self.lookup(name)
            .map_err(|e| SiwcError::Storage(e.to_string()))
    }

    fn write_entry(&self, name: &str, value: &SecretValue) -> Result<(), SiwcError> {
        use crate::config::CredentialsStore;
        self.store(name, value)
            .map_err(|e| SiwcError::Storage(e.to_string()))
    }

    fn remove_entry(&self, name: &str) -> Result<(), SiwcError> {
        use crate::config::CredentialsStore;
        let _ = self.remove(name);
        Ok(())
    }
}

fn save_tokens_chunked(
    kv: &dyn KeychainKv,
    base_name: &str,
    tokens: &SiwcTokenSet,
) -> Result<(), SiwcError> {
    let old_count = kv
        .read_entry(base_name)?
        .and_then(|s| serde_json::from_str::<ChunkManifest>(s.expose()).ok())
        .filter(|m| m.v == 2)
        .map(|m| m.chunks)
        .unwrap_or(0);

    let json = zeroize::Zeroizing::new(
        serde_json::to_string(tokens).map_err(|e| SiwcError::Storage(e.to_string()))?,
    );
    let encoded = zeroize::Zeroizing::new(URL_SAFE_NO_PAD.encode(json.as_bytes()));
    let chunks: Vec<&str> = encoded
        .as_bytes()
        .chunks(CREDMAN_CHUNK_ASCII_LEN)
        .map(|b| std::str::from_utf8(b).unwrap_or(""))
        .collect();
    if chunks.is_empty() || chunks.len() > MAX_CREDMAN_CHUNKS {
        return Err(SiwcError::Storage(format!(
            "SIWC token payload out of bounds ({} chunks)",
            chunks.len()
        )));
    }
    // Write all data chunks BEFORE committing the manifest so partial writes never look valid.
    for (idx, part) in chunks.iter().enumerate() {
        let cname = format!("{base_name}_c{idx}");
        kv.write_entry(&cname, &SecretValue::new(*part))?;
    }
    let manifest = serde_json::to_string(&ChunkManifest {
        v: 2,
        chunks: chunks.len(),
    })
    .map_err(|e| SiwcError::Storage(e.to_string()))?;
    kv.write_entry(base_name, &SecretValue::new(manifest))?;
    // Clean up any stale trailing chunks from a previous larger token set.
    for idx in chunks.len()..old_count {
        let _ = kv.remove_entry(&format!("{base_name}_c{idx}"));
    }
    Ok(())
}

fn load_tokens_chunked(
    kv: &dyn KeychainKv,
    base_name: &str,
) -> Result<Option<SiwcTokenSet>, SiwcError> {
    let Some(secret) = kv.read_entry(base_name)? else {
        return Ok(None);
    };
    if let Ok(manifest) = serde_json::from_str::<ChunkManifest>(secret.expose())
        && manifest.v == 2
        && manifest.chunks > 0
        && manifest.chunks <= MAX_CREDMAN_CHUNKS
    {
        let mut combined = zeroize::Zeroizing::new(String::new());
        for idx in 0..manifest.chunks {
            let cname = format!("{base_name}_c{idx}");
            let part = kv.read_entry(&cname)?.ok_or_else(|| {
                SiwcError::Storage(format!(
                    "Missing SIWC token chunk {idx}/{}",
                    manifest.chunks
                ))
            })?;
            combined.push_str(part.expose());
        }
        let raw_bytes = zeroize::Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(combined.as_bytes())
                .map_err(|e| SiwcError::Storage(format!("Corrupt SIWC token encoding: {e}")))?,
        );
        let tokens = serde_json::from_slice::<SiwcTokenSet>(&raw_bytes)
            .map_err(|e| SiwcError::Storage(format!("Corrupt SIWC token record: {e}")))?;
        return Ok(Some(tokens));
    }
    // Backward compatibility with legacy single-entry JSON records.
    let tokens = serde_json::from_str::<SiwcTokenSet>(secret.expose())
        .map_err(|e| SiwcError::Storage(format!("Corrupt SIWC token record: {e}")))?;
    Ok(Some(tokens))
}

fn delete_tokens_chunked(kv: &dyn KeychainKv, base_name: &str) -> Result<(), SiwcError> {
    let count = kv
        .read_entry(base_name)?
        .and_then(|s| serde_json::from_str::<ChunkManifest>(s.expose()).ok())
        .filter(|m| m.v == 2)
        .map(|m| m.chunks)
        .unwrap_or(16);
    let _ = kv.remove_entry(base_name);
    for idx in 0..count {
        let _ = kv.remove_entry(&format!("{base_name}_c{idx}"));
    }
    Ok(())
}

/// Windows Credential Manager-backed token store using chunked ASCII entries (`<= 1800` B each)
/// so real OpenAI JWT sets (`access_token` + `refresh_token` + `id_token`, often 3–5 KB)
/// never hit Windows' 2,560-byte `CRED_MAX_CREDENTIAL_BLOB_SIZE` limit.
#[derive(Default)]
pub struct CredManSiwcStore {
    store: CredManStore,
}

impl CredManSiwcStore {
    fn key_name(account_id: &str) -> String {
        let safe: String = account_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("siwc_tok_{safe}")
    }
}

impl SiwcSecretStore for CredManSiwcStore {
    fn load_tokens(&self, account_id: &str) -> Result<Option<SiwcTokenSet>, SiwcError> {
        let name = Self::key_name(account_id);
        load_tokens_chunked(&self.store, &name)
    }

    fn save_tokens(&self, account_id: &str, tokens: &SiwcTokenSet) -> Result<(), SiwcError> {
        let name = Self::key_name(account_id);
        save_tokens_chunked(&self.store, &name, tokens)
    }

    fn delete_tokens(&self, account_id: &str) -> Result<(), SiwcError> {
        let name = Self::key_name(account_id);
        delete_tokens_chunked(&self.store, &name)
    }
}

/// Pending PKCE authorization request state kept in memory only until callback completes.
#[derive(Clone)]
pub struct PendingAuth {
    pub state: String,
    pub nonce: String,
    pub code_verifier: String,
    pub code_challenge: String,
    pub redirect_uri: String,
    pub existing_account_id: Option<String>,
    pub existing_client_id: Option<String>,
    pub exchange_count: Arc<AtomicUsize>,
}

impl PendingAuth {
    pub fn new(
        state: String,
        nonce: String,
        code_verifier: String,
        redirect_uri: String,
        existing_account_id: Option<String>,
        existing_client_id: Option<String>,
    ) -> Self {
        let code_challenge = pkce_challenge_s256(&code_verifier);
        Self {
            state,
            nonce,
            code_verifier,
            code_challenge,
            redirect_uri,
            existing_account_id,
            existing_client_id,
            exchange_count: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Drop for PendingAuth {
    fn drop(&mut self) {
        self.code_verifier.zeroize();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub sub: String,
    pub email: String,
}

#[derive(Clone, Debug, Deserialize)]
struct DiscoveryDoc {
    jwks_uri: String,
    #[serde(default)]
    revocation_endpoint: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JwksDoc {
    pub keys: Vec<Jwk>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Jwk {
    pub kty: String,
    #[serde(default)]
    pub kid: Option<String>,
    #[serde(default)]
    pub alg: Option<String>,
    #[serde(default)]
    pub crv: Option<String>,
    #[serde(default)]
    pub n: Option<String>,
    #[serde(default)]
    pub e: Option<String>,
    #[serde(default)]
    pub x: Option<String>,
    #[serde(default)]
    pub y: Option<String>,
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
}

#[derive(Deserialize)]
struct JwtClaims {
    iss: String,
    aud: AudienceClaim,
    exp: u64,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    azp: Option<String>,
    sub: String,
    #[serde(default)]
    email: Option<String>,
}

const ID_TOKEN_CLOCK_SKEW_SECS: u64 = 60;
const DEFAULT_REVOKE_URL: &str = "https://auth.openai.com/api/accounts/oauth/revoke";

/// Strict RFC-3986 percent-encoding (encodes space as `%20`, never `+`).
fn percent_encode_rfc3986(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decode an RFC-3986 query component without turning literal `+` into space.
fn percent_decode_strict(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AudienceClaim {
    One(String),
    Many(Vec<String>),
}

impl AudienceClaim {
    fn contains(&self, expected: &str) -> bool {
        match self {
            Self::One(s) => s == expected,
            Self::Many(list) => list.iter().any(|s| s == expected),
        }
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

fn random_b64url(num_bytes: usize) -> Result<String, SiwcError> {
    let rng = SystemRandom::new();
    let mut buf = vec![0u8; num_bytes];
    rng.fill(&mut buf)
        .map_err(|_| SiwcError::Callback("CSPRNG failure".into()))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

pub fn pkce_challenge_s256(verifier: &str) -> String {
    let hash = digest::digest(&digest::SHA256, verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.as_ref())
}

/// Build the authorization URL following OpenAI SIWC rules:
/// - Sends `agent_name_hint` ONLY for initial dynamic registration (`existing_client_id.is_none()`).
/// - Sends `id_token_hint` / `login_hint` only for returning sign-in when provided.
/// - Caller MUST redact URLs containing `id_token_hint` from logs.
pub fn build_authorize_url(
    endpoints: &SiwcEndpoints,
    ext_agent_host_id: &str,
    redirect_uri: &str,
    pending: &PendingAuth,
    id_token_hint: Option<&str>,
    login_hint: Option<&str>,
) -> Result<String, SiwcError> {
    let base = Url::parse(&endpoints.authorize_url)
        .map_err(|e| SiwcError::InvalidClient(e.to_string()))?;
    let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(12);
    if let Some(issued) = &pending.existing_client_id {
        pairs.push(("client_id", issued));
        if let Some(hint) = id_token_hint.filter(|s| !s.is_empty()) {
            pairs.push(("id_token_hint", hint));
        }
        if let Some(email) = login_hint.filter(|s| !s.is_empty()) {
            pairs.push(("login_hint", email));
        }
    } else {
        pairs.push(("client_id", DYNAMIC_AGENT_CLIENT_ID));
        pairs.push(("agent_name_hint", &endpoints.agent_name_hint));
    }
    pairs.push(("ext_agent_host_id", ext_agent_host_id));
    pairs.push(("response_type", "code"));
    pairs.push(("redirect_uri", redirect_uri));
    pairs.push(("scope", OAUTH_SCOPE));
    pairs.push(("resource", &endpoints.resource));
    pairs.push(("state", &pending.state));
    pairs.push(("nonce", &pending.nonce));
    pairs.push(("code_challenge_method", "S256"));
    pairs.push(("code_challenge", &pending.code_challenge));

    let query = pairs
        .into_iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                percent_encode_rfc3986(k),
                percent_encode_rfc3986(v)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    let mut out: String = base.into();
    let sep = if out.contains('?') { '&' } else { '?' };
    if let Some(pos) = out.find('#') {
        let frag = out.split_off(pos);
        out.push(sep);
        out.push_str(&query);
        out.push_str(&frag);
    } else {
        out.push(sep);
        out.push_str(&query);
    }
    Ok(out)
}

/// Pure token-exchange form builder matching the OpenAI SIWC spec exactly:
/// `grant_type`, `client_id` (issued ID only, never `dynamic_agent_client`),
/// `code`, `code_verifier`, `redirect_uri`, `resource`. Zero extra fields.
pub fn build_token_form<'a>(
    issued_client_id: &'a str,
    code: &'a str,
    code_verifier: &'a str,
    redirect_uri: &'a str,
    resource: &'a str,
) -> Result<[(&'static str, &'a str); 6], SiwcError> {
    let cid = issued_client_id.trim();
    if cid.is_empty() || cid == DYNAMIC_AGENT_CLIENT_ID {
        return Err(SiwcError::InvalidClient(
            "Token exchange requires an issued client_id, never dynamic_agent_client.".into(),
        ));
    }
    if code.trim().is_empty() {
        return Err(SiwcError::Callback("Authorization code is empty.".into()));
    }
    if !(43..=128).contains(&code_verifier.len()) {
        return Err(SiwcError::Callback(
            "PKCE code_verifier length outside RFC 7636 range (43..=128).".into(),
        ));
    }
    Ok([
        ("grant_type", "authorization_code"),
        ("client_id", cid),
        ("code", code),
        ("code_verifier", code_verifier),
        ("redirect_uri", redirect_uri),
        ("resource", resource),
    ])
}

/// Encode an unsigned integer big-endian byte slice into DER INTEGER format (minimal positive).
fn der_int(bytes: &[u8]) -> Vec<u8> {
    let mut stripped = bytes;
    while stripped.len() > 1 && stripped[0] == 0 {
        stripped = &stripped[1..];
    }
    let mut out = Vec::with_capacity(stripped.len() + 3);
    out.push(0x02);
    let pad = stripped.first().is_some_and(|b| b & 0x80 != 0);
    let len = stripped.len() + usize::from(pad);
    der_push_len(&mut out, len);
    if pad {
        out.push(0x00);
    }
    out.extend_from_slice(stripped);
    out
}

fn der_push_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    }
}

/// Encode RSA `(n, e)` JWK components as ASN.1 DER `RSAPublicKey` sequence (accepted by `ring`).
fn rsa_jwk_to_der(n: &[u8], e: &[u8]) -> Vec<u8> {
    let n_der = der_int(n);
    let e_der = der_int(e);
    let mut body = Vec::with_capacity(n_der.len() + e_der.len());
    body.extend_from_slice(&n_der);
    body.extend_from_slice(&e_der);
    let mut seq = Vec::with_capacity(body.len() + 4);
    seq.push(0x30);
    der_push_len(&mut seq, body.len());
    seq.extend_from_slice(&body);
    seq
}

/// Verify an ID token's signature (RS256 or ES256) against JWKS and validate `iss`, `aud`, `exp`, `nonce`, and `sub`.
pub fn verify_id_token(
    id_token: &str,
    jwks: &JwksDoc,
    expected_issuer: &str,
    expected_client_id: &str,
    expected_nonce: &str,
    now_unix: u64,
) -> Result<VerifiedIdentity, SiwcError> {
    let mut parts = id_token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(SiwcError::InvalidIdToken("Malformed JWT structure".into()));
    };
    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64.trim_end_matches('='))
        .map_err(|_| SiwcError::InvalidIdToken("Invalid header encoding".into()))?;
    let header: JwtHeader = serde_json::from_slice(&header_bytes)
        .map_err(|_| SiwcError::InvalidIdToken("Invalid header JSON".into()))?;
    let sig = URL_SAFE_NO_PAD
        .decode(sig_b64.trim_end_matches('='))
        .map_err(|_| SiwcError::InvalidIdToken("Invalid signature encoding".into()))?;
    let signed_input = format!("{header_b64}.{payload_b64}");

    let jwk = if let Some(kid) = header.kid.as_deref() {
        jwks.keys
            .iter()
            .find(|k| k.kid.as_deref() == Some(kid))
            .ok_or_else(|| SiwcError::InvalidIdToken("No matching JWKS key id".into()))?
    } else if jwks.keys.len() == 1 {
        &jwks.keys[0]
    } else {
        return Err(SiwcError::InvalidIdToken(
            "Missing kid for multi-key JWKS".into(),
        ));
    };

    match header.alg.as_str() {
        "RS256" => {
            if jwk.kty != "RSA" {
                return Err(SiwcError::InvalidIdToken("JWKS key type mismatch".into()));
            }
            if let Some(jwk_alg) = jwk.alg.as_deref()
                && jwk_alg != "RS256"
            {
                return Err(SiwcError::InvalidIdToken("JWKS algorithm mismatch".into()));
            }
            let n = URL_SAFE_NO_PAD
                .decode(
                    jwk.n
                        .as_deref()
                        .ok_or_else(|| SiwcError::InvalidIdToken("Missing RSA n".into()))?
                        .trim_end_matches('='),
                )
                .map_err(|_| SiwcError::InvalidIdToken("Invalid RSA n".into()))?;
            let e = URL_SAFE_NO_PAD
                .decode(
                    jwk.e
                        .as_deref()
                        .ok_or_else(|| SiwcError::InvalidIdToken("Missing RSA e".into()))?
                        .trim_end_matches('='),
                )
                .map_err(|_| SiwcError::InvalidIdToken("Invalid RSA e".into()))?;
            let der = rsa_jwk_to_der(&n, &e);
            UnparsedPublicKey::new(&signature::RSA_PKCS1_2048_8192_SHA256, der)
                .verify(signed_input.as_bytes(), &sig)
                .map_err(|_| {
                    SiwcError::InvalidIdToken("RS256 signature verification failed".into())
                })?;
        }
        "ES256" => {
            if jwk.kty != "EC" || jwk.crv.as_deref() != Some("P-256") {
                return Err(SiwcError::InvalidIdToken("JWKS EC key mismatch".into()));
            }
            if let Some(jwk_alg) = jwk.alg.as_deref()
                && jwk_alg != "ES256"
            {
                return Err(SiwcError::InvalidIdToken("JWKS algorithm mismatch".into()));
            }
            let x = URL_SAFE_NO_PAD
                .decode(
                    jwk.x
                        .as_deref()
                        .ok_or_else(|| SiwcError::InvalidIdToken("Missing EC x".into()))?
                        .trim_end_matches('='),
                )
                .map_err(|_| SiwcError::InvalidIdToken("Invalid EC x".into()))?;
            let y = URL_SAFE_NO_PAD
                .decode(
                    jwk.y
                        .as_deref()
                        .ok_or_else(|| SiwcError::InvalidIdToken("Missing EC y".into()))?
                        .trim_end_matches('='),
                )
                .map_err(|_| SiwcError::InvalidIdToken("Invalid EC y".into()))?;
            if x.len() != 32 || y.len() != 32 {
                return Err(SiwcError::InvalidIdToken(
                    "Invalid P-256 coordinate length".into(),
                ));
            }
            let mut uncompressed = Vec::with_capacity(65);
            uncompressed.push(0x04);
            uncompressed.extend_from_slice(&x);
            uncompressed.extend_from_slice(&y);
            UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, uncompressed)
                .verify(signed_input.as_bytes(), &sig)
                .map_err(|_| {
                    SiwcError::InvalidIdToken("ES256 signature verification failed".into())
                })?;
        }
        other => {
            return Err(SiwcError::InvalidIdToken(format!(
                "Unsupported ID token algorithm: {other}"
            )));
        }
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64.trim_end_matches('='))
        .map_err(|_| SiwcError::InvalidIdToken("Invalid payload encoding".into()))?;
    let claims: JwtClaims = serde_json::from_slice(&payload_bytes)
        .map_err(|_| SiwcError::InvalidIdToken("Invalid payload JSON".into()))?;

    if claims.iss.trim_end_matches('/') != expected_issuer.trim_end_matches('/') {
        return Err(SiwcError::InvalidIdToken("Issuer mismatch".into()));
    }
    if !claims.aud.contains(expected_client_id) {
        return Err(SiwcError::InvalidIdToken("Audience mismatch".into()));
    }
    if let Some(azp) = claims.azp.as_deref()
        && azp != expected_client_id
    {
        return Err(SiwcError::InvalidIdToken(
            "Authorized party mismatch".into(),
        ));
    }
    if matches!(&claims.aud, AudienceClaim::Many(list) if list.len() > 1)
        && claims.azp.as_deref() != Some(expected_client_id)
    {
        return Err(SiwcError::InvalidIdToken(
            "Multi-audience ID token missing matching azp".into(),
        ));
    }
    if claims.exp.saturating_add(ID_TOKEN_CLOCK_SKEW_SECS) <= now_unix {
        return Err(SiwcError::InvalidIdToken("ID token expired".into()));
    }
    if claims.nonce.as_deref() != Some(expected_nonce) {
        return Err(SiwcError::InvalidIdToken("Nonce mismatch".into()));
    }
    if claims.sub.trim().is_empty() {
        return Err(SiwcError::InvalidIdToken("Missing subject".into()));
    }

    Ok(VerifiedIdentity {
        sub: claims.sub,
        email: claims.email.unwrap_or_default(),
    })
}

#[derive(Debug)]
pub struct CallbackParams {
    pub code: Option<String>,
    pub state: Option<String>,
    pub client_id: Option<String>,
    pub iss: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

pub fn parse_callback_query(request_line: &str) -> Result<CallbackParams, SiwcError> {
    let mut parts = request_line.split_whitespace();
    let _method = parts.next();
    let target = parts
        .next()
        .ok_or_else(|| SiwcError::Callback("Malformed HTTP callback request".into()))?;
    let url = Url::parse(&format!("http://127.0.0.1{target}"))
        .map_err(|_| SiwcError::Callback("Invalid callback URI".into()))?;
    if url.path() != CALLBACK_PATH {
        return Err(SiwcError::Callback("Unexpected callback path".into()));
    }
    let mut out = CallbackParams {
        code: None,
        state: None,
        client_id: None,
        iss: None,
        error: None,
        error_description: None,
    };
    if let Some(raw_query) = url.query() {
        for pair in raw_query.split('&').filter(|p| !p.is_empty()) {
            let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
            let k = percent_decode_strict(raw_k).ok_or_else(|| {
                SiwcError::Callback("Invalid percent encoding in callback.".into())
            })?;
            let v = percent_decode_strict(raw_v).ok_or_else(|| {
                SiwcError::Callback("Invalid percent encoding in callback.".into())
            })?;
            match k.as_str() {
                "code" => {
                    if out.code.is_some() {
                        return Err(SiwcError::Callback(
                            "Duplicate code parameter in callback.".into(),
                        ));
                    }
                    out.code = Some(v);
                }
                "state" => {
                    if out.state.is_some() {
                        return Err(SiwcError::Callback(
                            "Duplicate state parameter in callback.".into(),
                        ));
                    }
                    out.state = Some(v);
                }
                "client_id" => {
                    if out.client_id.is_some() {
                        return Err(SiwcError::Callback(
                            "Duplicate client_id parameter in callback.".into(),
                        ));
                    }
                    out.client_id = Some(v);
                }
                "iss" => out.iss = Some(v),
                "error" => out.error = Some(v),
                "error_description" => out.error_description = Some(v),
                _ => {}
            }
        }
    }
    Ok(out)
}

fn de_opt_unix_ts<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match opt {
        Some(serde_json::Value::Number(n)) => n.as_u64(),
        Some(serde_json::Value::String(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    })
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default, deserialize_with = "de_opt_unix_ts")]
    earliest_refresh_at: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
}

fn extract_request_id(headers: &reqwest::header::HeaderMap) -> Option<String> {
    for name in ["x-request-id", "openai-request-id", "cf-ray"] {
        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.chars().take(64).collect());
            }
        }
    }
    None
}

fn sanitize_diag(text: &str, max_len: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_len)
        .collect()
}

/// Extract `(error_code, readable_message)` from flat OAuth JSON, nested OpenAI error JSON,
/// or `detail` / `message` envelopes without exposing tokens or secrets.
fn parse_oauth_error(
    status: u16,
    request_id: Option<&str>,
    body: &str,
    fallback: &str,
) -> (String, String) {
    let val = serde_json::from_str::<serde_json::Value>(body).ok();
    let code = val
        .as_ref()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.as_str())
                .or_else(|| v.pointer("/error/code").and_then(|c| c.as_str()))
                .or_else(|| v.get("error_code").and_then(|c| c.as_str()))
                .or_else(|| v.get("code").and_then(|c| c.as_str()))
        })
        .map(|s| sanitize_diag(s, 64))
        .unwrap_or_default();
    let detail = val
        .as_ref()
        .and_then(|v| {
            v.get("error_description")
                .and_then(|d| d.as_str())
                .or_else(|| v.pointer("/error/message").and_then(|m| m.as_str()))
                .or_else(|| v.get("message").and_then(|m| m.as_str()))
                .or_else(|| v.get("detail").and_then(|d| d.as_str()))
        })
        .map(|s| sanitize_diag(s, 200))
        .filter(|s| !s.is_empty());
    let keys_hint = if detail.is_none() {
        val.as_ref()
            .and_then(|v| v.as_object())
            .map(|o| {
                let mut keys: Vec<&str> = o.keys().map(String::as_str).collect();
                keys.sort_unstable();
                format!("fields=[{}]", keys.join(","))
            })
            .unwrap_or_default()
    } else {
        String::new()
    };

    let mut meta = vec![format!("HTTP {status}")];
    if !code.is_empty() {
        meta.push(code.clone());
    }
    if let Some(rid) = request_id.filter(|s| !s.is_empty()) {
        meta.push(format!("req_id={rid}"));
    }
    let desc = detail.unwrap_or_else(|| {
        if keys_hint.is_empty() {
            fallback.to_string()
        } else {
            format!("{fallback}; {keys_hint}")
        }
    });
    (code, format!("{} ({})", desc, meta.join(", ")))
}

fn split_scopes(scope: Option<&str>) -> Vec<String> {
    scope
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

pub fn default_registry_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Aries").join("siwc_registry.json")
}

/// Complete SIWC auth & token manager shared across UI and model calls.
pub struct SiwcAuthManager {
    pub endpoints: SiwcEndpoints,
    pub registry_path: PathBuf,
    pub secrets: Arc<dyn SiwcSecretStore>,
    http: reqwest::Client,
    refresh_gate: Arc<Mutex<()>>,
}

impl SiwcAuthManager {
    pub fn new(
        endpoints: SiwcEndpoints,
        registry_path: PathBuf,
        secrets: Arc<dyn SiwcSecretStore>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            endpoints,
            registry_path,
            secrets,
            http,
            refresh_gate: Arc::new(Mutex::new(())),
        }
    }

    pub fn production() -> Self {
        Self::new(
            SiwcEndpoints::default(),
            default_registry_path(),
            Arc::new(CredManSiwcStore::default()),
        )
    }

    pub fn account_summary(&self) -> SiwcAccountSummary {
        let Ok(reg) = SiwcRegistry::load_or_create(&self.registry_path) else {
            return SiwcAccountSummary::default();
        };
        let Some(acct) = reg.active_account() else {
            return SiwcAccountSummary::default();
        };
        let tokens = self.secrets.load_tokens(&acct.account_id).ok().flatten();
        match tokens {
            Some(tok) => SiwcAccountSummary {
                connected: tok.has_direct_scope(),
                account_id: acct.account_id.clone(),
                label: acct.label.clone(),
                email: acct.email.clone(),
                has_direct_scope: tok.has_direct_scope(),
                selected_model_slug: acct.selected_model_slug.clone().unwrap_or_default(),
                expires_at_unix: tok.expires_at,
            },
            None => SiwcAccountSummary {
                connected: false,
                account_id: acct.account_id.clone(),
                label: acct.label.clone(),
                email: acct.email.clone(),
                has_direct_scope: false,
                selected_model_slug: acct.selected_model_slug.clone().unwrap_or_default(),
                expires_at_unix: 0,
            },
        }
    }

    pub fn save_selected_model(&self, slug: &str) -> Result<(), SiwcError> {
        let mut reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        let Some(active_id) = reg.active_account_id.clone() else {
            return Ok(());
        };
        if let Some(acct) = reg.accounts.iter_mut().find(|a| a.account_id == active_id) {
            acct.selected_model_slug = Some(slug.trim().to_string());
            reg.save(&self.registry_path)?;
        }
        Ok(())
    }

    /// Explicitly clear an unfinished `pending_client_id` (e.g. when switching to a different
    /// account or workspace after `3p_login_workspace_scope_denied`). Keeps `ext_agent_host_id`
    /// and all completed account registrations intact.
    pub fn clear_pending_registration(&self) -> Result<bool, SiwcError> {
        let mut reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        let had_pending = reg.pending_client_id.take().is_some();
        if had_pending {
            reg.save(&self.registry_path)?;
        }
        Ok(had_pending)
    }

    /// Bind a temporary loopback listener strictly on `127.0.0.1:<port>/auth/callback`
    /// and construct the authorize URL + pending PKCE state.
    pub async fn start_sign_in(
        &self,
        existing_account_id: Option<&str>,
    ) -> Result<(TcpListener, PendingAuth, String), SiwcError> {
        let reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        // Keep `pending_client_id` across retries so a closed/rejected authorize screen never
        // causes the next click to register another duplicate "Aries" agent. It is cleared on
        // success, `invalid_client`, or explicit `clear_pending_registration()`.
        let retry_client_id = if existing_account_id.is_none() {
            reg.pending_client_id.clone()
        } else {
            None
        };
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| SiwcError::Callback(format!("Could not bind 127.0.0.1 listener: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| SiwcError::Callback(e.to_string()))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");

        let existing =
            existing_account_id.and_then(|id| reg.accounts.iter().find(|a| a.account_id == id));
        // Keep saved JWTs out of browser URLs (OS openers expose command-line args);
        // the verified `sub` claim binds returning profiles instead.
        let login_hint = existing
            .filter(|a| !a.email.is_empty())
            .map(|a| a.email.clone());

        let reuse_client_id = existing.map(|a| a.client_id.clone()).or_else(|| {
            retry_client_id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != DYNAMIC_AGENT_CLIENT_ID)
        });

        let pending = PendingAuth::new(
            random_b64url(24)?,
            random_b64url(24)?,
            random_b64url(32)?,
            redirect_uri.clone(),
            existing.map(|a| a.account_id.clone()),
            reuse_client_id,
        );

        let auth_url = build_authorize_url(
            &self.endpoints,
            &reg.ext_agent_host_id,
            &pending.redirect_uri,
            &pending,
            None,
            login_hint.as_deref(),
        )?;
        Ok((listener, pending, auth_url))
    }

    /// Wait for the loopback callback (ignoring preconnects, stray paths, and stale states),
    /// exchange the code, and follow OpenAI's SIWC recovery rule on initial `invalid_grant`:
    /// perform at most 1 bounded `302 Found` retry on the same tab using the newly issued
    /// `oaiapp_...` client ID (omitting `agent_name_hint`, fresh `state`/`nonce`/PKCE).
    pub async fn complete_sign_in(
        &self,
        listener: TcpListener,
        pending: &PendingAuth,
        timeout: Duration,
    ) -> Result<SiwcAccountSummary, SiwcError> {
        let port = listener
            .local_addr()
            .map_err(|e| SiwcError::Callback(e.to_string()))?
            .port();
        let deadline = tokio::time::Instant::now() + timeout;
        let mut current = pending.clone();
        for attempt in 0..=1u8 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(SiwcError::Callback(
                    "Timed out waiting for OpenAI sign-in callback.".into(),
                ));
            }
            let (mut sock, cb) = tokio::time::timeout(
                remaining,
                Self::accept_callback_socket(&listener, &current.state, port),
            )
            .await
            .map_err(|_| {
                SiwcError::Callback("Timed out waiting for OpenAI sign-in callback.".into())
            })??;

            let (result, issued_cid, is_invalid_grant) =
                self.finish_with_callback_inner(&current, cb).await;
            // Match Benson ChatGPTOAuth.swift:384-456:
            // - Only an initial dynamic registration (no verified account, no reused pending ID)
            //   triggers one bounded 302 retry with the newly issued oaiapp_... client_id.
            // - If a retry or previously saved unverified pending_client_id fails with
            //   invalid_grant, clear pending_client_id so the user is never trapped on a dead ID.
            if attempt == 0
                && current.existing_account_id.is_none()
                && current.existing_client_id.is_none()
                && is_invalid_grant
                && let Some(cid) = issued_cid
            {
                let reg = SiwcRegistry::load_or_create(&self.registry_path)?;
                let retry_pending = PendingAuth::new(
                    random_b64url(24)?,
                    random_b64url(24)?,
                    random_b64url(32)?,
                    current.redirect_uri.clone(),
                    None,
                    Some(cid),
                );
                let retry_url = build_authorize_url(
                    &self.endpoints,
                    &reg.ext_agent_host_id,
                    &retry_pending.redirect_uri,
                    &retry_pending,
                    None,
                    None,
                )?;
                let redirect_resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {retry_url}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(redirect_resp.as_bytes()).await;
                drop(sock);
                trace_siwc("invalid_grant_auto_retry_302");
                current = retry_pending;
                continue;
            }
            if is_invalid_grant && current.existing_account_id.is_none() {
                let _ = self.clear_pending_registration();
                trace_siwc("pending_client_id_cleared_on_invalid_grant");
            }

            let html = match &result {
                Ok(_) => {
                    "<html><body style='font-family:sans-serif;background:#000;color:#fff;padding:40px'><h2>Signed in to Aries</h2><p>You can close this browser tab and return to Aries.</p></body></html>"
                }
                Err(_) => {
                    "<html><body style='font-family:sans-serif;background:#000;color:#fff;padding:40px'><h2>Sign-in did not complete</h2><p>Return to Aries for details.</p></body></html>"
                }
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            return result;
        }
        Err(SiwcError::ReauthRequired(
            "Sign-in could not be completed after retrying.".into(),
        ))
    }

    async fn accept_callback_socket(
        listener: &TcpListener,
        expected_state: &str,
        expected_port: u16,
    ) -> Result<(tokio::net::TcpStream, CallbackParams), SiwcError> {
        let expected_host = format!("127.0.0.1:{expected_port}");
        loop {
            let (mut sock, _) = listener
                .accept()
                .await
                .map_err(|e| SiwcError::Callback(e.to_string()))?;
            let mut buf = Vec::with_capacity(4096);
            let mut chunk = [0u8; 2048];
            let read_res = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let n = sock.read(&mut chunk).await?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 16_384 {
                        break;
                    }
                }
                Ok::<(), std::io::Error>(())
            })
            .await;
            if read_res.is_err() || buf.is_empty() {
                // Ignore browser speculative TCP preconnects / empty probes.
                trace_siwc("callback_ignored_empty");
                continue;
            }
            let req = String::from_utf8_lossy(&buf);
            let first_line = req.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");
            let path_only = target.split('?').next().unwrap_or("");
            if path_only != CALLBACK_PATH {
                trace_siwc("callback_ignored_other_path");
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                continue;
            }
            if method != "GET" {
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                continue;
            }
            let host_ok = req
                .lines()
                .skip(1)
                .take_while(|l| !l.is_empty())
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("host").then(|| v.trim())
                })
                .is_some_and(|h| h.eq_ignore_ascii_case(&expected_host));
            if !host_ok {
                trace_siwc("callback_ignored_bad_host");
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 400 Bad Request\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                continue;
            }
            let parsed = match parse_callback_query(first_line) {
                Ok(p) => p,
                Err(_) => {
                    trace_siwc("callback_ignored_malformed");
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 400 Bad Request\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    continue;
                }
            };
            let state_ok = parsed
                .state
                .as_deref()
                .is_some_and(|st| constant_time_eq(st.as_bytes(), expected_state.as_bytes()));
            if !state_ok {
                // Stale attempt-1 or unrelated loopback requests must not kill the listener.
                trace_siwc("callback_ignored_stale_state");
                let body = "Invalid sign-in state. Return to the browser tab that started sign-in.";
                let resp = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                continue;
            }
            trace_siwc("callback_received");
            return Ok((sock, parsed));
        }
    }

    pub async fn finish_with_callback(
        &self,
        pending: &PendingAuth,
        cb: CallbackParams,
    ) -> Result<SiwcAccountSummary, SiwcError> {
        self.finish_with_callback_inner(pending, cb).await.0
    }

    async fn finish_with_callback_inner(
        &self,
        pending: &PendingAuth,
        cb: CallbackParams,
    ) -> (Result<SiwcAccountSummary, SiwcError>, Option<String>, bool) {
        let state_ok = cb
            .state
            .as_deref()
            .is_some_and(|st| constant_time_eq(st.as_bytes(), pending.state.as_bytes()));
        if !state_ok {
            return (Err(SiwcError::InvalidState), None, false);
        }
        if let Some(iss) = cb.iss.as_deref()
            && iss.trim_end_matches('/') != self.endpoints.issuer.trim_end_matches('/')
        {
            return (
                Err(SiwcError::Callback(
                    "Callback issuer mismatch (rejected for safety).".into(),
                )),
                None,
                false,
            );
        }
        if let Some(err) = cb.error {
            let desc = cb.error_description.unwrap_or(err);
            return (Err(SiwcError::AccessDenied(desc)), None, false);
        }
        let code = match cb.code.filter(|c| !c.trim().is_empty()) {
            Some(c) => c,
            None => {
                return (
                    Err(SiwcError::Callback(
                        "Callback missing authorization code.".into(),
                    )),
                    None,
                    false,
                );
            }
        };

        // Check client_id rules per OpenAI SIWC docs.
        let cb_client_id = cb.client_id.clone();
        let issued_client_id = match (&pending.existing_client_id, cb_client_id.as_deref()) {
            (None, Some(cid)) if !cid.trim().is_empty() && cid != DYNAMIC_AGENT_CLIENT_ID => {
                cid.to_string()
            }
            (None, _) => return (Err(SiwcError::MissingIssuedClientId), None, false),
            (Some(saved), None) => saved.clone(),
            (Some(saved), Some(returned)) if returned == saved => saved.clone(),
            (Some(_), Some(_)) => return (Err(SiwcError::MismatchedClientId), None, false),
        };
        // Persist issued client_id immediately on callback arrival so retries reuse the same
        // registration instead of registering another "Aries" agent with `dynamic_agent_client`.
        if let Ok(mut reg) = SiwcRegistry::load_or_create(&self.registry_path)
            && reg.pending_client_id.as_deref() != Some(issued_client_id.as_str())
        {
            reg.pending_client_id = Some(issued_client_id.clone());
            let _ = reg.save(&self.registry_path);
        }

        let cid_kind = if issued_client_id.starts_with("oaiapp_") {
            "oaiapp"
        } else {
            "other"
        };
        trace_siwc(&format!(
            "cb_ok client_kind={cid_kind} code_len={}",
            code.len()
        ));

        let exchange_num = pending.exchange_count.fetch_add(1, Ordering::AcqRel) + 1;
        if exchange_num != 1 {
            trace_siwc(&format!(
                "token_exchange_blocked_duplicate count={exchange_num}"
            ));
            return (
                Err(SiwcError::ReauthRequired(
                    "Authorization code was already redeemed once; start a fresh sign-in.".into(),
                )),
                Some(issued_client_id),
                false,
            );
        }

        let form = match build_token_form(
            &issued_client_id,
            &code,
            &pending.code_verifier,
            &pending.redirect_uri,
            &self.endpoints.resource,
        ) {
            Ok(f) => f,
            Err(e) => return (Err(e), Some(issued_client_id), false),
        };
        let field_names = form.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(",");
        let challenge_matches_verifier =
            pkce_challenge_s256(&pending.code_verifier) == pending.code_challenge;
        let redirect_uri_matches_authorize = form[4].1 == pending.redirect_uri;
        let client_id_matches_callback = match cb_client_id.as_deref() {
            Some(cb_cid) => cb_cid == issued_client_id,
            None => pending.existing_client_id.as_deref() == Some(issued_client_id.as_str()),
        };
        trace_siwc(&format!(
            "token_exchange_req fields=[{field_names}] code_len={} verifier_len={} redirect_uri={} challenge_matches_verifier={challenge_matches_verifier} redirect_uri_matches_authorize={redirect_uri_matches_authorize} client_id_matches_callback={client_id_matches_callback} exchange_count={exchange_num}",
            code.len(),
            pending.code_verifier.len(),
            pending.redirect_uri,
        ));
        let resp = match self
            .http
            .post(&self.endpoints.token_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .form(&form)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return (
                    Err(SiwcError::Transient(format!(
                        "Token exchange network error: {e}"
                    ))),
                    Some(issued_client_id),
                    false,
                );
            }
        };

        let status = resp.status();
        let req_id = extract_request_id(resp.headers());
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let (err_code, msg) = parse_oauth_error(
                status.as_u16(),
                req_id.as_deref(),
                &body,
                "Token exchange rejected",
            );
            trace_siwc(&format!("token_exchange_err msg={msg}"));
            if err_code == "invalid_client" {
                let _ = self.clear_pending_registration();
                return (Err(SiwcError::InvalidClient(msg)), None, false);
            }
            if err_code == "invalid_grant" {
                let is_unverified_pending =
                    pending.existing_account_id.is_none() && pending.existing_client_id.is_some();
                if is_unverified_pending {
                    let _ = self.clear_pending_registration();
                }
                let reg_note = if is_unverified_pending {
                    " Aries cleared the unfinished app registration so your next click starts fresh."
                } else {
                    " Aries will retry once with the issued app registration."
                };
                let friendly = format!(
                    "OpenAI rejected this authorization code ({msg}). Most common causes: (1) ChatGPT Free plans are not eligible (a ChatGPT Plus or Pro personal workspace is required), or (2) a workspace admin policy blocked third-party sign-in.{reg_note}"
                );
                return (
                    Err(SiwcError::ReauthRequired(friendly)),
                    Some(issued_client_id),
                    true,
                );
            }
            return (
                Err(SiwcError::Transient(msg)),
                Some(issued_client_id),
                false,
            );
        }

        let res = self
            .finalize_token_response(pending, issued_client_id.clone(), &body)
            .await;
        (res, Some(issued_client_id), false)
    }

    async fn finalize_token_response(
        &self,
        pending: &PendingAuth,
        issued_client_id: String,
        body: &str,
    ) -> Result<SiwcAccountSummary, SiwcError> {
        let tok_resp: TokenEndpointResponse = serde_json::from_str(body)
            .map_err(|_| SiwcError::Transient("Malformed token endpoint JSON".into()))?;
        trace_siwc("token_exchange_ok");
        let scopes = split_scopes(tok_resp.scope.as_deref());
        let id_token = tok_resp
            .id_token
            .ok_or_else(|| SiwcError::InvalidIdToken("Token response missing id_token".into()))?;

        // Discover JWKS and verify signature + claims before saving anything.
        let disc = self.fetch_discovery().await?;
        let jwks = self.fetch_jwks(&disc.jwks_uri).await?;
        let identity = verify_id_token(
            &id_token,
            &jwks,
            &self.endpoints.issuer,
            &issued_client_id,
            &pending.nonce,
            now_unix(),
        )?;
        trace_siwc("id_token_verified");

        if !scopes.iter().any(|s| s == REQUIRED_DIRECT_SCOPE) {
            trace_siwc("scope_missing_direct");
            return Err(SiwcError::MissingDirectScope);
        }
        trace_siwc("scope_ok");

        let mut reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        if let Some(existing_id) = &pending.existing_account_id
            && let Some(existing) = reg.accounts.iter().find(|a| &a.account_id == existing_id)
            && existing.subject != identity.sub
        {
            return Err(SiwcError::InvalidIdToken(
                "Returned account does not match the selected registration.".into(),
            ));
        }

        let account_id = pending
            .existing_account_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let label = if !identity.email.is_empty() {
            identity.email.clone()
        } else {
            format!(
                "ChatGPT ({})",
                &issued_client_id[..issued_client_id.len().min(10)]
            )
        };
        let now = now_unix();
        let token_set = SiwcTokenSet {
            access_token: tok_resp.access_token,
            refresh_token: tok_resp.refresh_token.unwrap_or_default(),
            id_token,
            token_type: tok_resp.token_type.unwrap_or_else(|| "Bearer".into()),
            expires_at: now.saturating_add(tok_resp.expires_in.unwrap_or(3600)),
            earliest_refresh_at: tok_resp.earliest_refresh_at,
            scopes,
            saved_at: now,
        };
        self.secrets.save_tokens(&account_id, &token_set)?;
        trace_siwc("storage_ok");

        if let Some(existing) = reg.accounts.iter_mut().find(|a| a.account_id == account_id) {
            existing.client_id = issued_client_id;
            existing.subject = identity.sub;
            existing.email = identity.email.clone();
            existing.label = label.clone();
        } else {
            reg.accounts.push(SiwcAccountRecord {
                account_id: account_id.clone(),
                client_id: issued_client_id,
                subject: identity.sub,
                email: identity.email.clone(),
                label: label.clone(),
                selected_model_slug: None,
            });
        }
        reg.active_account_id = Some(account_id.clone());
        reg.pending_client_id = None;
        reg.save(&self.registry_path)?;
        trace_siwc("registry_saved");

        Ok(SiwcAccountSummary {
            connected: true,
            account_id,
            label,
            email: identity.email,
            has_direct_scope: true,
            selected_model_slug: String::new(),
            expires_at_unix: token_set.expires_at,
        })
    }

    async fn fetch_discovery(&self) -> Result<DiscoveryDoc, SiwcError> {
        self.http
            .get(&self.endpoints.discovery_url)
            .send()
            .await
            .map_err(|e| SiwcError::Transient(format!("OpenID discovery failed: {e}")))?
            .error_for_status()
            .map_err(|e| SiwcError::Transient(format!("OpenID discovery error: {e}")))?
            .json::<DiscoveryDoc>()
            .await
            .map_err(|_| SiwcError::Transient("Malformed OpenID discovery document".into()))
    }

    async fn fetch_jwks(&self, jwks_uri: &str) -> Result<JwksDoc, SiwcError> {
        self.http
            .get(jwks_uri)
            .send()
            .await
            .map_err(|e| SiwcError::Transient(format!("JWKS fetch failed: {e}")))?
            .error_for_status()
            .map_err(|e| SiwcError::Transient(format!("JWKS fetch error: {e}")))?
            .json::<JwksDoc>()
            .await
            .map_err(|_| SiwcError::Transient("Malformed JWKS document".into()))
    }

    /// Return a valid access token, refreshing at most one time concurrently if near expiry.
    /// Per OpenAI docs: omits `scope` during refresh and atomically saves the rotated token set.
    pub async fn valid_access_token(&self) -> Result<SecretValue, SiwcError> {
        self.access_token_inner(false).await
    }

    /// Force a single refresh cycle (used after HTTP `401` before failing).
    pub async fn force_refresh_access_token(&self) -> Result<SecretValue, SiwcError> {
        self.access_token_inner(true).await
    }

    async fn access_token_inner(&self, force_refresh: bool) -> Result<SecretValue, SiwcError> {
        let _guard = self.refresh_gate.lock().await;
        let reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        let acct = reg
            .active_account()
            .ok_or_else(|| SiwcError::ReauthRequired("No ChatGPT account connected.".into()))?;
        let tokens = self.secrets.load_tokens(&acct.account_id)?.ok_or_else(|| {
            SiwcError::ReauthRequired("Saved session cleared; please sign in.".into())
        })?;

        if !tokens.has_direct_scope() {
            return Err(SiwcError::MissingDirectScope);
        }

        let now = now_unix();
        let still_usable = now.saturating_add(5) < tokens.expires_at;
        if !force_refresh {
            if !tokens.needs_refresh(now) {
                return Ok(SecretValue::new(tokens.access_token.clone()));
            }
            if still_usable
                && tokens
                    .earliest_refresh_at
                    .is_some_and(|earliest| now < earliest)
            {
                return Ok(SecretValue::new(tokens.access_token.clone()));
            }
        }
        if tokens.refresh_token.is_empty() {
            let _ = self.secrets.delete_tokens(&acct.account_id);
            return Err(SiwcError::ReauthRequired(
                "Session expired and no refresh token is available.".into(),
            ));
        }

        let form = [
            ("grant_type", "refresh_token"),
            ("client_id", acct.client_id.as_str()),
            ("refresh_token", tokens.refresh_token.as_str()),
            ("resource", self.endpoints.resource.as_str()),
        ];
        let resp = match self
            .http
            .post(&self.endpoints.token_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .form(&form)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                if !force_refresh && still_usable {
                    trace_siwc("refresh_transient_kept_valid_token");
                    return Ok(SecretValue::new(tokens.access_token.clone()));
                }
                return Err(SiwcError::Transient(format!(
                    "Token refresh network error: {e}"
                )));
            }
        };

        let status = resp.status();
        let req_id = extract_request_id(resp.headers());
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let (code, msg) =
                parse_oauth_error(status.as_u16(), req_id.as_deref(), &body, "Refresh failed");
            trace_siwc(&format!("refresh_err msg={msg}"));
            if TERMINAL_REFRESH_CODES.contains(&code.as_str()) {
                let _ = self.secrets.delete_tokens(&acct.account_id);
                return Err(SiwcError::ReauthRequired(format!(
                    "ChatGPT session expired: {msg}"
                )));
            }
            if code == "invalid_client" {
                return Err(SiwcError::InvalidClient(msg));
            }
            if !force_refresh && still_usable {
                trace_siwc("refresh_http_transient_kept_valid_token");
                return Ok(SecretValue::new(tokens.access_token.clone()));
            }
            return Err(SiwcError::Transient(msg));
        }

        let next: TokenEndpointResponse = serde_json::from_str(&body)
            .map_err(|_| SiwcError::Transient("Malformed refresh response JSON".into()))?;
        let next_scopes = next
            .scope
            .as_deref()
            .map(|s| split_scopes(Some(s)))
            .unwrap_or_else(|| tokens.scopes.clone());
        let saved_at = now_unix();
        let rotated = SiwcTokenSet {
            access_token: next.access_token,
            refresh_token: next
                .refresh_token
                .unwrap_or_else(|| tokens.refresh_token.clone()),
            id_token: next.id_token.unwrap_or_else(|| tokens.id_token.clone()),
            token_type: next.token_type.unwrap_or_else(|| "Bearer".into()),
            expires_at: saved_at.saturating_add(next.expires_in.unwrap_or(3600)),
            earliest_refresh_at: next.earliest_refresh_at,
            scopes: next_scopes,
            saved_at,
        };
        if !rotated.has_direct_scope() {
            let _ = self.secrets.delete_tokens(&acct.account_id);
            return Err(SiwcError::MissingDirectScope);
        }
        self.secrets.save_tokens(&acct.account_id, &rotated)?;
        Ok(SecretValue::new(rotated.access_token.clone()))
    }

    /// Sign out: revoke the refresh token via `revocation_endpoint` (best-effort),
    /// clear local tokens, and retain the account -> `client_id` mapping + `ext_agent_host_id`.
    /// Returns `Ok(true)` if remote revocation succeeded, `Ok(false)` if cleared locally without confirmation.
    pub async fn sign_out(&self) -> Result<bool, SiwcError> {
        let _guard = self.refresh_gate.lock().await;
        let reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        let Some(acct) = reg.active_account() else {
            return Ok(true);
        };
        let maybe_tokens = self.secrets.load_tokens(&acct.account_id).ok().flatten();
        let mut revoked = false;
        if let Some(tok) = maybe_tokens {
            let rev_url = self
                .fetch_discovery()
                .await
                .ok()
                .and_then(|d| d.revocation_endpoint)
                .or_else(|| {
                    (self.endpoints.issuer.trim_end_matches('/') == DEFAULT_ISSUER)
                        .then(|| DEFAULT_REVOKE_URL.to_string())
                });
            if let Some(rev_url) = rev_url {
                let (token_str, hint) = if !tok.refresh_token.is_empty() {
                    (tok.refresh_token.as_str(), "refresh_token")
                } else {
                    (tok.access_token.as_str(), "access_token")
                };
                if !token_str.is_empty() {
                    let form = [
                        ("token", token_str),
                        ("token_type_hint", hint),
                        ("client_id", acct.client_id.as_str()),
                    ];
                    revoked = self
                        .http
                        .post(rev_url)
                        .form(&form)
                        .send()
                        .await
                        .is_ok_and(|r| r.status().is_success());
                }
            }
        }
        self.secrets.delete_tokens(&acct.account_id)?;
        Ok(revoked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;
    use std::sync::Mutex as StdMutex;
    use tempfile::tempdir;

    #[derive(Default)]
    struct MemStore(StdMutex<std::collections::HashMap<String, SiwcTokenSet>>);
    impl SiwcSecretStore for MemStore {
        fn load_tokens(&self, id: &str) -> Result<Option<SiwcTokenSet>, SiwcError> {
            Ok(self.0.lock().unwrap().get(id).cloned())
        }
        fn save_tokens(&self, id: &str, t: &SiwcTokenSet) -> Result<(), SiwcError> {
            self.0.lock().unwrap().insert(id.to_string(), t.clone());
            Ok(())
        }
        fn delete_tokens(&self, id: &str) -> Result<(), SiwcError> {
            self.0.lock().unwrap().remove(id);
            Ok(())
        }
    }

    fn sign_es256_jwt(
        kp: &ring::signature::EcdsaKeyPair,
        kid: &str,
        claims: &serde_json::Value,
    ) -> (String, JwksDoc) {
        let header = URL_SAFE_NO_PAD.encode(format!(r#"{{"alg":"ES256","kid":"{kid}"}}"#));
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
        let signing_input = format!("{header}.{payload}");
        let rng = SystemRandom::new();
        let sig = kp.sign(&rng, signing_input.as_bytes()).unwrap();
        let jwt = format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));

        let pk = kp.public_key().as_ref();
        assert_eq!(pk.len(), 65);
        let jwk = Jwk {
            kty: "EC".into(),
            kid: Some(kid.into()),
            alg: Some("ES256".into()),
            crv: Some("P-256".into()),
            n: None,
            e: None,
            x: Some(URL_SAFE_NO_PAD.encode(&pk[1..33])),
            y: Some(URL_SAFE_NO_PAD.encode(&pk[33..65])),
        };
        (jwt, JwksDoc { keys: vec![jwk] })
    }

    #[test]
    fn authorize_url_omits_agent_name_hint_on_reauth() {
        let ep = SiwcEndpoints::default();
        let p_new = PendingAuth::new(
            "st1".into(),
            "n1".into(),
            "v1".into(),
            "http://127.0.0.1:41234/auth/callback".into(),
            None,
            None,
        );
        let u_new =
            build_authorize_url(&ep, "urn:uuid:abc", &p_new.redirect_uri, &p_new, None, None)
                .unwrap();
        assert!(u_new.contains("client_id=dynamic_agent_client"));
        assert!(u_new.contains("agent_name_hint=Aries"));
        assert!(u_new.contains("chatgpt.tokens.use.direct"));

        let p_ret = PendingAuth::new(
            p_new.state.clone(),
            p_new.nonce.clone(),
            p_new.code_verifier.clone(),
            p_new.redirect_uri.clone(),
            Some("acct1".into()),
            Some("oaiapp_123".into()),
        );
        let u_ret = build_authorize_url(
            &ep,
            "urn:uuid:abc",
            &p_ret.redirect_uri,
            &p_ret,
            Some("idt"),
            Some("a@b.com"),
        )
        .unwrap();
        assert!(u_ret.contains("client_id=oaiapp_123"));
        assert!(!u_ret.contains("agent_name_hint="));
        assert!(u_ret.contains("id_token_hint=idt"));
        assert!(u_ret.contains("login_hint=a%40b.com"));
    }

    #[test]
    fn verifies_valid_es256_id_token_and_rejects_bad_claims() {
        let rng = SystemRandom::new();
        let pkcs8 = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        let kp = ring::signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8.as_ref(),
            &rng,
        )
        .unwrap();
        let now = now_unix();
        let claims = serde_json::json!({
            "iss": "https://auth.openai.com",
            "aud": "oaiapp_test",
            "exp": now + 600,
            "nonce": "nonce_ok",
            "sub": "user_42",
            "email": "user@example.com"
        });
        let (jwt, jwks) = sign_es256_jwt(&kp, "k1", &claims);
        let id = verify_id_token(
            &jwt,
            &jwks,
            "https://auth.openai.com",
            "oaiapp_test",
            "nonce_ok",
            now,
        )
        .unwrap();
        assert_eq!(id.sub, "user_42");
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://auth.openai.com",
                "wrong",
                "nonce_ok",
                now
            )
            .is_err()
        );
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://auth.openai.com",
                "oaiapp_test",
                "bad_nonce",
                now
            )
            .is_err()
        );
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://auth.openai.com",
                "oaiapp_test",
                "nonce_ok",
                now + 659
            )
            .is_ok()
        ); // 59s skew within 60s tolerance
        assert!(
            verify_id_token(
                &jwt,
                &jwks,
                "https://auth.openai.com",
                "oaiapp_test",
                "nonce_ok",
                now + 661
            )
            .is_err()
        );
        let multi_aud = serde_json::json!({
            "iss": "https://auth.openai.com",
            "aud": ["oaiapp_test", "other_aud"],
            "exp": now + 600,
            "nonce": "nonce_ok",
            "sub": "user_42"
        });
        let (jwt_no_azp, jwks_m) = sign_es256_jwt(&kp, "k1", &multi_aud);
        assert!(
            verify_id_token(
                &jwt_no_azp,
                &jwks_m,
                "https://auth.openai.com",
                "oaiapp_test",
                "nonce_ok",
                now
            )
            .is_err()
        );
        let bad_azp = serde_json::json!({
            "iss": "https://auth.openai.com",
            "aud": ["oaiapp_test", "other_aud"],
            "azp": "wrong_azp",
            "exp": now + 600,
            "nonce": "nonce_ok",
            "sub": "user_42"
        });
        let (jwt_bad_azp, jwks_b) = sign_es256_jwt(&kp, "k1", &bad_azp);
        assert!(
            verify_id_token(
                &jwt_bad_azp,
                &jwks_b,
                "https://auth.openai.com",
                "oaiapp_test",
                "nonce_ok",
                now
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn fake_openai_oauth_refresh_rotation_and_denied_scope() {
        use tokio::net::TcpListener;
        let rng = SystemRandom::new();
        let pkcs8 = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        let kp = Arc::new(
            ring::signature::EcdsaKeyPair::from_pkcs8(
                &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
                pkcs8.as_ref(),
                &rng,
            )
            .unwrap(),
        );
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let nonce_slot = Arc::new(StdMutex::new(String::new()));
        let nonce_srv = nonce_slot.clone();
        let kp_srv = kp.clone();
        let base_srv = base.clone();
        let refresh_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rc_srv = refresh_count.clone();
        let grant_direct = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let gd_srv = grant_direct.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = server.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = s.read(&mut buf).await else { break };
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("");
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let reply = if path == "/.well-known/openid-configuration" {
                    serde_json::json!({
                        "jwks_uri": format!("{base_srv}/jwks"),
                        "revocation_endpoint": format!("{base_srv}/revoke"),
                    })
                    .to_string()
                } else if path == "/jwks" {
                    let pk = kp_srv.public_key().as_ref();
                    serde_json::json!({
                        "keys": [{
                            "kty": "EC", "kid": "k1", "alg": "ES256", "crv": "P-256",
                            "x": URL_SAFE_NO_PAD.encode(&pk[1..33]),
                            "y": URL_SAFE_NO_PAD.encode(&pk[33..65]),
                        }]
                    })
                    .to_string()
                } else if path == "/token" && body.contains("grant_type=authorization_code") {
                    let nonce = nonce_srv.lock().unwrap().clone();
                    let (jwt, _) = sign_es256_jwt(
                        &kp_srv,
                        "k1",
                        &serde_json::json!({
                            "iss": base_srv,
                            "aud": "oaiapp_issued_1",
                            "exp": now_unix() + 600,
                            "nonce": nonce,
                            "sub": "sub_1",
                            "email": "me@example.com",
                        }),
                    );
                    let scope = if gd_srv.load(std::sync::atomic::Ordering::SeqCst) {
                        OAUTH_SCOPE
                    } else {
                        "openid profile email"
                    };
                    serde_json::json!({
                        "access_token": "tok_v1",
                        "refresh_token": "ref_v1",
                        "id_token": jwt,
                        "token_type": "Bearer",
                        "expires_in": 60,
                        "scope": scope,
                    })
                    .to_string()
                } else if path == "/token" && body.contains("grant_type=refresh_token") {
                    assert!(
                        !body.contains("scope="),
                        "refresh must omit scope per SIWC docs"
                    );
                    let count = rc_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    serde_json::json!({
                        "access_token": format!("tok_v{}", count + 1),
                        "refresh_token": format!("ref_v{}", count + 1),
                        "token_type": "Bearer",
                        "expires_in": 3600,
                    })
                    .to_string()
                } else if path == "/revoke" {
                    "".to_string()
                } else {
                    "{}".to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let dir = tempdir().unwrap();
        let store = Arc::new(MemStore::default());
        let mgr = SiwcAuthManager::new(
            SiwcEndpoints {
                authorize_url: format!("{base}/authorize"),
                token_url: format!("{base}/token"),
                discovery_url: format!("{base}/.well-known/openid-configuration"),
                issuer: base.clone(),
                resource: "https://api.openai.com/v1".into(),
                agent_name_hint: "Aries".into(),
            },
            dir.path().join("siwc_registry.json"),
            store.clone(),
        );

        let (_listener, pending, _url) = mgr.start_sign_in(None).await.unwrap();
        *nonce_slot.lock().unwrap() = pending.nonce.clone();
        let summary = mgr
            .finish_with_callback(
                &pending,
                CallbackParams {
                    code: Some("code_1".into()),
                    state: Some(pending.state.clone()),
                    client_id: Some("oaiapp_issued_1".into()),
                    iss: None,
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap();
        assert!(summary.connected);
        assert_eq!(summary.email, "me@example.com");
        let saved = SiwcRegistry::load_or_create(&mgr.registry_path).unwrap();
        assert!(saved.pending_client_id.is_none());

        // expires_in=60 is inside the 120s skew window -> triggers refresh rotation once!
        let fresh = mgr.valid_access_token().await.unwrap();
        assert_eq!(fresh.expose(), "tok_v2");
        assert_eq!(refresh_count.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Next call reuses rotated tok_v2 without refreshing again!
        let reused = mgr.valid_access_token().await.unwrap();
        assert_eq!(reused.expose(), "tok_v2");
        assert_eq!(refresh_count.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Denied direct scope must fail.
        grant_direct.store(false, std::sync::atomic::Ordering::SeqCst);
        let (_l2, pending2, _) = mgr.start_sign_in(None).await.unwrap();
        *nonce_slot.lock().unwrap() = pending2.nonce.clone();
        let err = mgr
            .finish_with_callback(
                &pending2,
                CallbackParams {
                    code: Some("code_2".into()),
                    state: Some(pending2.state.clone()),
                    client_id: Some("oaiapp_issued_1".into()),
                    iss: None,
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err, SiwcError::MissingDirectScope);

        // Sign out revokes remotely and clears local tokens while keeping account/client_id.
        let revoked = mgr.sign_out().await.unwrap();
        assert!(revoked);
        assert!(!mgr.account_summary().connected);
        let reg = SiwcRegistry::load_or_create(&mgr.registry_path).unwrap();
        assert_eq!(reg.accounts.len(), 1);
    }

    #[test]
    fn chunked_keychain_handles_large_real_sized_jwt_sets() {
        #[derive(Default)]
        struct MemKv(StdMutex<std::collections::HashMap<String, String>>);
        impl KeychainKv for MemKv {
            fn read_entry(&self, name: &str) -> Result<Option<SecretValue>, SiwcError> {
                Ok(self
                    .0
                    .lock()
                    .unwrap()
                    .get(name)
                    .cloned()
                    .map(SecretValue::new))
            }
            fn write_entry(&self, name: &str, value: &SecretValue) -> Result<(), SiwcError> {
                let len = value.expose().len();
                assert!(len <= 2048, "chunk exceeded CredMan limit: {len}");
                self.0
                    .lock()
                    .unwrap()
                    .insert(name.into(), value.expose().into());
                Ok(())
            }
            fn remove_entry(&self, name: &str) -> Result<(), SiwcError> {
                self.0.lock().unwrap().remove(name);
                Ok(())
            }
        }

        let kv = MemKv::default();
        let big = SiwcTokenSet {
            access_token: "a".repeat(2200),
            refresh_token: "r".repeat(900),
            id_token: "i".repeat(2200),
            token_type: "Bearer".into(),
            expires_at: 9999,
            earliest_refresh_at: None,
            scopes: vec!["openid".into(), REQUIRED_DIRECT_SCOPE.into()],
            saved_at: 100,
        };
        save_tokens_chunked(&kv, "siwc_tok_acct1", &big).unwrap();
        assert!(kv.0.lock().unwrap().len() >= 4);
        let loaded = load_tokens_chunked(&kv, "siwc_tok_acct1")
            .unwrap()
            .expect("round-tripped");
        assert_eq!(loaded.access_token.len(), 2200);
        assert_eq!(loaded.refresh_token.len(), 900);
        assert_eq!(loaded.id_token.len(), 2200);

        // Shrinking overwrite removes stale trailing chunks.
        let small = SiwcTokenSet {
            access_token: "small_acc".into(),
            refresh_token: "small_ref".into(),
            id_token: "small_id".into(),
            token_type: big.token_type.clone(),
            expires_at: big.expires_at,
            earliest_refresh_at: big.earliest_refresh_at,
            scopes: big.scopes.clone(),
            saved_at: big.saved_at,
        };
        save_tokens_chunked(&kv, "siwc_tok_acct1", &small).unwrap();
        assert_eq!(kv.0.lock().unwrap().len(), 2); // manifest + _c0

        // Delete removes manifest + chunks cleanly.
        delete_tokens_chunked(&kv, "siwc_tok_acct1").unwrap();
        assert!(kv.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn accept_callback_ignores_preconnect_stray_paths_and_stale_state() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            SiwcAuthManager::accept_callback_socket(&listener, "xyz", port)
                .await
                .map(|(_s, cb)| cb)
        });

        // 1. Empty speculative preconnect socket
        let s1 = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        drop(s1);

        // 2. Stray non-callback path
        let mut s2 = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s2.write_all(
            format!("GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
        let mut r2 = vec![0u8; 256];
        let _ = s2.read(&mut r2).await.unwrap();
        assert!(String::from_utf8_lossy(&r2).starts_with("HTTP/1.1 404"));

        // 3. Stale/mismatched state must return 400 and NOT consume the listener
        let mut s_bad = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s_bad
            .write_all(
                format!(
                    "GET /auth/callback?code=old&state=wrong&client_id=oaiapp_1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut r_bad = vec![0u8; 512];
        let _ = s_bad.read(&mut r_bad).await.unwrap();
        assert!(String::from_utf8_lossy(&r_bad).starts_with("HTTP/1.1 400"));

        // 4. Real OAuth callback succeeds
        let mut s3 = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s3.write_all(
            format!(
                "GET /auth/callback?code=abc&state=xyz&client_id=oaiapp_1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let cb = tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(cb.code.as_deref(), Some("abc"));
        assert_eq!(cb.state.as_deref(), Some("xyz"));
        assert_eq!(cb.client_id.as_deref(), Some("oaiapp_1"));
    }

    #[test]
    fn oauth_error_parser_surfaces_status_req_id_and_alt_fields() {
        let (c1, m1) = parse_oauth_error(
            400,
            Some("req_abc"),
            r#"{"error":"invalid_grant","error_uri":"https://example.com"}"#,
            "Token exchange rejected",
        );
        assert_eq!(c1, "invalid_grant");
        assert!(m1.contains("HTTP 400"));
        assert!(m1.contains("req_id=req_abc"));
        assert!(m1.contains("fields=[error,error_uri]"));

        let (c2, m2) = parse_oauth_error(
            403,
            None,
            r#"{"error":{"code":"invalid_client","message":"bad host"}}"#,
            "Token exchange rejected",
        );
        assert_eq!(c2, "invalid_client");
        assert!(m2.contains("bad host"));
        assert!(m2.contains("HTTP 403"));

        let (c3, m3) = parse_oauth_error(
            401,
            None,
            r#"{"detail":"region blocked"}"#,
            "Token exchange rejected",
        );
        assert_eq!(c3, "");
        assert!(m3.contains("region blocked"));
    }

    #[test]
    fn pkce_rfc7636_test_vector_matches_exactly() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(pkce_challenge_s256(verifier), expected);
    }

    #[test]
    fn token_form_matches_authorize_values_and_rejects_dynamic_client() {
        let endpoints = SiwcEndpoints::default();
        let redirect_uri = "http://127.0.0.1:41234/auth/callback";
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let pending = PendingAuth::new(
            "state123".into(),
            "nonce123".into(),
            verifier.into(),
            redirect_uri.into(),
            None,
            None,
        );
        let auth_url = build_authorize_url(
            &endpoints,
            "urn:uuid:11111111-1111-1111-1111-111111111111",
            &pending.redirect_uri,
            &pending,
            None,
            None,
        )
        .unwrap();
        let parsed = Url::parse(&auth_url).unwrap();
        let auth_redirect = parsed
            .query_pairs()
            .find(|(k, _)| k == "redirect_uri")
            .unwrap()
            .1
            .into_owned();
        let auth_resource = parsed
            .query_pairs()
            .find(|(k, _)| k == "resource")
            .unwrap()
            .1
            .into_owned();
        let auth_challenge = parsed
            .query_pairs()
            .find(|(k, _)| k == "code_challenge")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(auth_challenge, pending.code_challenge);

        let form = build_token_form(
            "oaiapp_test123",
            "code_xyz",
            &pending.code_verifier,
            &pending.redirect_uri,
            &endpoints.resource,
        )
        .unwrap();
        assert_eq!(form[0], ("grant_type", "authorization_code"));
        assert_eq!(form[1], ("client_id", "oaiapp_test123"));
        assert_eq!(form[4].1, auth_redirect);
        assert_eq!(form[5].1, auth_resource);

        assert!(
            build_token_form(
                DYNAMIC_AGENT_CLIENT_ID,
                "code_xyz",
                verifier,
                redirect_uri,
                &endpoints.resource,
            )
            .is_err()
        );
    }

    #[test]
    fn callback_code_percent_decodes_once_and_rejects_duplicates() {
        let cb = parse_callback_query(
            "GET /auth/callback?code=a%2Bb%2Fc%3D&state=s1&client_id=oaiapp_1 HTTP/1.1",
        )
        .unwrap();
        assert_eq!(cb.code.as_deref(), Some("a+b/c="));
        assert!(
            parse_callback_query("GET /auth/callback?code=a&code=b&state=s1 HTTP/1.1").is_err()
        );
        assert!(
            parse_callback_query("GET /auth/callback?code=a&state=s1&state=s2 HTTP/1.1").is_err()
        );
        assert!(
            parse_callback_query(
                "GET /auth/callback?code=a&state=s1&client_id=oaiapp_1&client_id=oaiapp_2 HTTP/1.1"
            )
            .is_err()
        );
    }

    #[test]
    fn earliest_refresh_at_accepts_string_number_or_iso() {
        let n: TokenEndpointResponse =
            serde_json::from_str(r#"{"access_token":"a","earliest_refresh_at":1790001000}"#)
                .unwrap();
        assert_eq!(n.earliest_refresh_at, Some(1790001000));
        let s: TokenEndpointResponse =
            serde_json::from_str(r#"{"access_token":"a","earliest_refresh_at":"1790001000"}"#)
                .unwrap();
        assert_eq!(s.earliest_refresh_at, Some(1790001000));
        let iso: TokenEndpointResponse = serde_json::from_str(
            r#"{"access_token":"a","earliest_refresh_at":"2026-12-29T16:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(iso.earliest_refresh_at, None);
    }

    #[tokio::test]
    async fn pending_client_id_persists_until_invalid_client_or_explicit_reset() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("siwc_registry.json");
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let token_err = Arc::new(StdMutex::new("invalid_grant"));
        let err_srv = token_err.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = server.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf).await;
                let code = *err_srv.lock().unwrap();
                let body = format!(r#"{{"error":"{code}"}}"#);
                let resp = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let mgr = SiwcAuthManager::new(
            SiwcEndpoints {
                token_url: format!("http://127.0.0.1:{port}/token"),
                ..SiwcEndpoints::default()
            },
            path.clone(),
            Arc::new(MemStore::default()),
        );

        // First registration gets a callback, but exchange returns invalid_grant
        let (_l1, first, first_url) = mgr.start_sign_in(None).await.unwrap();
        assert!(first_url.contains("client_id=dynamic_agent_client"));
        let err = mgr
            .finish_with_callback(
                &first,
                CallbackParams {
                    code: Some("code_1".into()),
                    state: Some(first.state.clone()),
                    client_id: Some("oaiapp_keep".into()),
                    iss: None,
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, SiwcError::ReauthRequired(_)));
        assert!(err.to_string().contains("ChatGPT Free"));

        // Retrying reuses oaiapp_keep (never creates duplicate dynamic agents on click 2)
        let (_l2, retry1, retry1_url) = mgr.start_sign_in(None).await.unwrap();
        assert!(retry1_url.contains("client_id=oaiapp_keep"));
        assert!(!retry1_url.contains("agent_name_hint="));

        // If the saved unverified pending_client_id fails again with invalid_grant, clear it
        // so the user is never permanently stuck on a dead registration.
        let err_retry = mgr
            .finish_with_callback(
                &retry1,
                CallbackParams {
                    code: Some("code_retry".into()),
                    state: Some(retry1.state.clone()),
                    client_id: None,
                    iss: None,
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err_retry, SiwcError::ReauthRequired(_)));
        assert!(err_retry.to_string().contains("cleared"));
        assert!(
            SiwcRegistry::load_or_create(&path)
                .unwrap()
                .pending_client_id
                .is_none()
        );

        // Next sign-in cleanly starts fresh with dynamic_agent_client
        let (_l3, fresh, fresh_url) = mgr.start_sign_in(None).await.unwrap();
        assert!(fresh_url.contains("client_id=dynamic_agent_client"));
        let _ = mgr
            .finish_with_callback(
                &fresh,
                CallbackParams {
                    code: Some("code_fresh".into()),
                    state: Some(fresh.state.clone()),
                    client_id: Some("oaiapp_keep2".into()),
                    iss: None,
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap_err();

        // Explicit reset clears pending_client_id while preserving ext_agent_host_id
        let host_before = SiwcRegistry::load_or_create(&path)
            .unwrap()
            .ext_agent_host_id;
        assert!(mgr.clear_pending_registration().unwrap());
        let reg_after_reset = SiwcRegistry::load_or_create(&path).unwrap();
        assert!(reg_after_reset.pending_client_id.is_none());
        assert_eq!(reg_after_reset.ext_agent_host_id, host_before);

        // Save again, then invalid_client clears it automatically
        let (_l4, fourth, _) = mgr.start_sign_in(None).await.unwrap();
        *token_err.lock().unwrap() = "invalid_client";
        let err_ic = mgr
            .finish_with_callback(
                &fourth,
                CallbackParams {
                    code: Some("code_2".into()),
                    state: Some(fourth.state.clone()),
                    client_id: Some("oaiapp_revoked".into()),
                    iss: None,
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err_ic, SiwcError::InvalidClient(_)));
        assert!(
            SiwcRegistry::load_or_create(&path)
                .unwrap()
                .pending_client_id
                .is_none()
        );
    }

    #[tokio::test]
    async fn complete_sign_in_auto_retries_once_with_302_on_initial_invalid_grant() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let token_hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = token_hits.clone();
        let last_form = Arc::new(StdMutex::new(String::new()));
        let form_srv = last_form.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = server.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = s.read(&mut buf).await else { break };
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                *form_srv.lock().unwrap() = body;
                let hit = hits_srv.fetch_add(1, Ordering::AcqRel) + 1;
                let reply = r#"{"error":"invalid_grant"}"#;
                let resp = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nx-request-id: req_attempt_{hit}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let dir = tempdir().unwrap();
        let path = dir.path().join("siwc_registry.json");
        let mgr = Arc::new(SiwcAuthManager::new(
            SiwcEndpoints {
                token_url: format!("http://127.0.0.1:{port}/token"),
                ..SiwcEndpoints::default()
            },
            path.clone(),
            Arc::new(MemStore::default()),
        ));

        let (listener, pending, _url) = mgr.start_sign_in(None).await.unwrap();
        let cb_port = listener.local_addr().unwrap().port();
        let first_state = pending.state.clone();
        let first_nonce = pending.nonce.clone();
        let first_challenge = pending.code_challenge.clone();
        let mgr_task = mgr.clone();
        let task = tokio::spawn(async move {
            mgr_task
                .complete_sign_in(listener, &pending, Duration::from_secs(5))
                .await
        });

        // Attempt 1 callback returns issued client_id -> token exchange fails -> expects 302 retry
        let mut c1 = tokio::net::TcpStream::connect(("127.0.0.1", cb_port))
            .await
            .unwrap();
        c1.write_all(
            format!(
                "GET /auth/callback?code=code_1&state={first_state}&client_id=oaiapp_retry1 HTTP/1.1\r\nHost: 127.0.0.1:{cb_port}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut r1 = vec![0u8; 4096];
        let n1 = c1.read(&mut r1).await.unwrap();
        let resp1 = String::from_utf8_lossy(&r1[..n1]).to_string();
        assert!(resp1.starts_with("HTTP/1.1 302 Found"), "got: {resp1}");
        assert!(resp1.contains("Cache-Control: no-store"));
        assert!(resp1.contains("Referrer-Policy: no-referrer"));
        let loc = resp1
            .lines()
            .find_map(|l| l.strip_prefix("Location: "))
            .expect("Location header")
            .trim();
        let loc_url = Url::parse(loc).unwrap();
        assert_eq!(
            loc_url
                .query_pairs()
                .find(|(k, _)| k == "client_id")
                .unwrap()
                .1,
            "oaiapp_retry1"
        );
        assert!(loc_url.query_pairs().all(|(k, _)| k != "agent_name_hint"));
        let retry_state = loc_url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let retry_nonce = loc_url
            .query_pairs()
            .find(|(k, _)| k == "nonce")
            .unwrap()
            .1
            .into_owned();
        let retry_challenge = loc_url
            .query_pairs()
            .find(|(k, _)| k == "code_challenge")
            .unwrap()
            .1
            .into_owned();
        assert_ne!(retry_state, first_state);
        assert_ne!(retry_nonce, first_nonce);
        assert_ne!(retry_challenge, first_challenge);

        // Stale attempt-1 state is rejected with 400 and does NOT consume the retry
        let mut c_stale = tokio::net::TcpStream::connect(("127.0.0.1", cb_port))
            .await
            .unwrap();
        c_stale
            .write_all(
                format!(
                    "GET /auth/callback?code=code_stale&state={first_state} HTTP/1.1\r\nHost: 127.0.0.1:{cb_port}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut r_stale = vec![0u8; 512];
        let ns = c_stale.read(&mut r_stale).await.unwrap();
        assert!(String::from_utf8_lossy(&r_stale[..ns]).starts_with("HTTP/1.1 400"));

        // Attempt 2 callback omits client_id (valid on returning flow) -> bounded to 2 total hits
        let mut c2 = tokio::net::TcpStream::connect(("127.0.0.1", cb_port))
            .await
            .unwrap();
        c2.write_all(
            format!(
                "GET /auth/callback?code=code_2&state={retry_state} HTTP/1.1\r\nHost: 127.0.0.1:{cb_port}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut r2 = vec![0u8; 1024];
        let n2 = c2.read(&mut r2).await.unwrap();
        assert!(String::from_utf8_lossy(&r2[..n2]).starts_with("HTTP/1.1 200 OK"));

        let err = task.await.unwrap().unwrap_err();
        assert!(matches!(err, SiwcError::ReauthRequired(_)));
        assert!(err.to_string().contains("req_attempt_2"));
        assert_eq!(token_hits.load(Ordering::Acquire), 2);
        assert!(
            last_form
                .lock()
                .unwrap()
                .contains("client_id=oaiapp_retry1")
        );
        assert_eq!(
            SiwcRegistry::load_or_create(&path)
                .unwrap()
                .pending_client_id
                .as_deref(),
            None
        );
    }

    #[tokio::test]
    async fn authorize_url_uses_rfc3986_encoding_and_callback_parses_literal_plus_and_iss() {
        let pending = PendingAuth::new(
            "st+1".into(),
            "nc".into(),
            "v".repeat(43),
            "http://127.0.0.1:41234/auth/callback".into(),
            None,
            None,
        );
        let url = build_authorize_url(
            &SiwcEndpoints::default(),
            "urn:uuid:00000000-0000-0000-0000-000000000000",
            &pending.redirect_uri,
            &pending,
            None,
            None,
        )
        .unwrap();
        assert!(url.contains("scope=openid%20profile%20email"), "got: {url}");
        assert!(!url.contains("scope=openid+profile"));

        let cb = parse_callback_query(
            "GET /auth/callback?code=abc+def%2Bghi&state=st+1&iss=https%3A%2F%2Fauth.openai.com HTTP/1.1",
        )
        .unwrap();
        assert_eq!(cb.code.as_deref(), Some("abc+def+ghi"));
        assert_eq!(cb.state.as_deref(), Some("st+1"));
        assert_eq!(cb.iss.as_deref(), Some("https://auth.openai.com"));

        // Mismatched RFC 9207 callback issuer must be rejected before token exchange.
        let dir = tempdir().unwrap();
        let mgr = SiwcAuthManager::new(
            SiwcEndpoints::default(),
            dir.path().join("siwc_registry.json"),
            Arc::new(MemStore::default()),
        );
        let err = mgr
            .finish_with_callback(
                &pending,
                CallbackParams {
                    code: Some("code_ok".into()),
                    state: Some(pending.state.clone()),
                    client_id: Some("oaiapp_1".into()),
                    iss: Some("https://evil.example".into()),
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, SiwcError::Callback(_)));
        assert!(err.to_string().contains("issuer"));
    }
}
