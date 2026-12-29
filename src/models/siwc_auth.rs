//! "Continue with ChatGPT" (OpenAI Sign in with ChatGPT — token sharing for open-source apps).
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
    sync::Arc,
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
    #[error("Permission '{REQUIRED_DIRECT_SCOPE}' was not granted. ChatGPT plan usage cannot run without it.")]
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
    #[serde(default)]
    pub accounts: Vec<SiwcAccountRecord>,
}

impl SiwcRegistry {
    pub fn new_with_uuid_host() -> Self {
        Self {
            ext_agent_host_id: format!("urn:uuid:{}", Uuid::new_v4()),
            active_account_id: None,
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
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| SiwcError::Storage(e.to_string()))?;
        fs::write(&tmp, bytes).map_err(|e| SiwcError::Storage(e.to_string()))?;
        fs::rename(&tmp, path).map_err(|e| SiwcError::Storage(e.to_string()))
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
                SiwcError::Storage(format!("Missing SIWC token chunk {idx}/{}", manifest.chunks))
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
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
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
    pub redirect_uri: String,
    pub existing_account_id: Option<String>,
    pub existing_client_id: Option<String>,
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
    sub: String,
    #[serde(default)]
    email: Option<String>,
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
    let mut url =
        Url::parse(&endpoints.authorize_url).map_err(|e| SiwcError::InvalidClient(e.to_string()))?;
    {
        let mut q = url.query_pairs_mut();
        if let Some(issued) = &pending.existing_client_id {
            q.append_pair("client_id", issued);
            if let Some(hint) = id_token_hint.filter(|s| !s.is_empty()) {
                q.append_pair("id_token_hint", hint);
            }
            if let Some(email) = login_hint.filter(|s| !s.is_empty()) {
                q.append_pair("login_hint", email);
            }
        } else {
            q.append_pair("client_id", DYNAMIC_AGENT_CLIENT_ID);
            q.append_pair("agent_name_hint", &endpoints.agent_name_hint);
        }
        q.append_pair("ext_agent_host_id", ext_agent_host_id);
        q.append_pair("response_type", "code");
        q.append_pair("redirect_uri", redirect_uri);
        q.append_pair("scope", OAUTH_SCOPE);
        q.append_pair("resource", &endpoints.resource);
        q.append_pair("state", &pending.state);
        q.append_pair("nonce", &pending.nonce);
        q.append_pair("code_challenge_method", "S256");
        q.append_pair("code_challenge", &pkce_challenge_s256(&pending.code_verifier));
    }
    Ok(url.into())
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
        return Err(SiwcError::InvalidIdToken("Missing kid for multi-key JWKS".into()));
    };

    match header.alg.as_str() {
        "RS256" => {
            if jwk.kty != "RSA" {
                return Err(SiwcError::InvalidIdToken("JWKS key type mismatch".into()));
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
                .map_err(|_| SiwcError::InvalidIdToken("RS256 signature verification failed".into()))?;
        }
        "ES256" => {
            if jwk.kty != "EC" || jwk.crv.as_deref() != Some("P-256") {
                return Err(SiwcError::InvalidIdToken("JWKS EC key mismatch".into()));
            }
            let x = URL_SAFE_NO_PAD
                .decode(jwk.x.as_deref().ok_or_else(|| SiwcError::InvalidIdToken("Missing EC x".into()))?)
                .map_err(|_| SiwcError::InvalidIdToken("Invalid EC x".into()))?;
            let y = URL_SAFE_NO_PAD
                .decode(jwk.y.as_deref().ok_or_else(|| SiwcError::InvalidIdToken("Missing EC y".into()))?)
                .map_err(|_| SiwcError::InvalidIdToken("Invalid EC y".into()))?;
            if x.len() != 32 || y.len() != 32 {
                return Err(SiwcError::InvalidIdToken("Invalid P-256 coordinate length".into()));
            }
            let mut uncompressed = Vec::with_capacity(65);
            uncompressed.push(0x04);
            uncompressed.extend_from_slice(&x);
            uncompressed.extend_from_slice(&y);
            UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, uncompressed)
                .verify(signed_input.as_bytes(), &sig)
                .map_err(|_| SiwcError::InvalidIdToken("ES256 signature verification failed".into()))?;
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
    if claims.exp <= now_unix {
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
        error: None,
        error_description: None,
    };
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "code" => out.code = Some(v.into_owned()),
            "state" => out.state = Some(v.into_owned()),
            "client_id" => out.client_id = Some(v.into_owned()),
            "error" => out.error = Some(v.into_owned()),
            "error_description" => out.error_description = Some(v.into_owned()),
            _ => {}
        }
    }
    Ok(out)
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
    #[serde(default)]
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

    /// Bind a temporary loopback listener strictly on `127.0.0.1:<port>/auth/callback`
    /// and construct the authorize URL + pending PKCE state.
    pub async fn start_sign_in(
        &self,
        existing_account_id: Option<&str>,
    ) -> Result<(TcpListener, PendingAuth, String), SiwcError> {
        let reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| SiwcError::Callback(format!("Could not bind 127.0.0.1 listener: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| SiwcError::Callback(e.to_string()))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");

        let existing = existing_account_id
            .and_then(|id| reg.accounts.iter().find(|a| a.account_id == id));
        let (id_token_hint, login_hint) = if let Some(acct) = existing {
            let id_tok = self
                .secrets
                .load_tokens(&acct.account_id)
                .ok()
                .flatten()
                .map(|t| t.id_token.clone())
                .filter(|s| !s.is_empty());
            (id_tok, (!acct.email.is_empty()).then(|| acct.email.clone()))
        } else {
            (None, None)
        };

        let pending = PendingAuth {
            state: random_b64url(24)?,
            nonce: random_b64url(24)?,
            code_verifier: random_b64url(32)?,
            redirect_uri: redirect_uri.clone(),
            existing_account_id: existing.map(|a| a.account_id.clone()),
            existing_client_id: existing.map(|a| a.client_id.clone()),
        };

        let auth_url = build_authorize_url(
            &self.endpoints,
            &reg.ext_agent_host_id,
            &redirect_uri,
            &pending,
            id_token_hint.as_deref(),
            login_hint.as_deref(),
        )?;
        Ok((listener, pending, auth_url))
    }

    /// Wait for the single loopback callback (ignoring favicon requests), send a clean HTML response,
    /// validate state/error/client_id, exchange the code, validate the ID token, and persist tokens.
    pub async fn complete_sign_in(
        &self,
        listener: TcpListener,
        pending: &PendingAuth,
        timeout: Duration,
    ) -> Result<SiwcAccountSummary, SiwcError> {
        let cb = tokio::time::timeout(timeout, Self::accept_callback(listener))
            .await
            .map_err(|_| SiwcError::Callback("Timed out waiting for OpenAI sign-in callback.".into()))??;
        self.finish_with_callback(pending, cb).await
    }

    async fn accept_callback(listener: TcpListener) -> Result<CallbackParams, SiwcError> {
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
            trace_siwc("callback_received");
            let parsed = parse_callback_query(first_line);
            let html = match &parsed {
                Ok(p) if p.error.is_none() => "<html><body style='font-family:sans-serif;background:#000;color:#fff;padding:40px'><h2>Signed in to Aries</h2><p>You can close this browser tab and return to Aries.</p></body></html>",
                _ => "<html><body style='font-family:sans-serif;background:#000;color:#fff;padding:40px'><h2>Sign-in did not complete</h2><p>Return to Aries for details.</p></body></html>",
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            return parsed;
        }
    }

    pub async fn finish_with_callback(
        &self,
        pending: &PendingAuth,
        cb: CallbackParams,
    ) -> Result<SiwcAccountSummary, SiwcError> {
        if cb.state.as_deref() != Some(pending.state.as_str()) {
            return Err(SiwcError::InvalidState);
        }
        if let Some(err) = cb.error {
            let desc = cb.error_description.unwrap_or(err);
            return Err(SiwcError::AccessDenied(desc));
        }
        let code = cb
            .code
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| SiwcError::Callback("Callback missing authorization code.".into()))?;

        // Check client_id rules per OpenAI SIWC docs.
        let issued_client_id = match (&pending.existing_client_id, cb.client_id.as_deref()) {
            (None, Some(cid)) if !cid.trim().is_empty() && cid != DYNAMIC_AGENT_CLIENT_ID => {
                cid.to_string()
            }
            (None, _) => return Err(SiwcError::MissingIssuedClientId),
            (Some(saved), None) => saved.clone(),
            (Some(saved), Some(returned)) if returned == saved => saved.clone(),
            (Some(_), Some(_)) => return Err(SiwcError::MismatchedClientId),
        };
        let cid_kind = if issued_client_id.starts_with("oaiapp_") {
            "oaiapp"
        } else {
            "other"
        };
        trace_siwc(&format!(
            "cb_ok client_kind={cid_kind} code_len={}",
            code.len()
        ));

        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", issued_client_id.as_str()),
            ("code", code.as_str()),
            ("code_verifier", pending.code_verifier.as_str()),
            ("redirect_uri", pending.redirect_uri.as_str()),
            ("resource", self.endpoints.resource.as_str()),
        ];
        let resp = self
            .http
            .post(&self.endpoints.token_url)
            .form(&form)
            .send()
            .await
            .map_err(|e| SiwcError::Transient(format!("Token exchange network error: {e}")))?;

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
            return Err(match err_code.as_str() {
                "invalid_client" => SiwcError::InvalidClient(msg),
                "invalid_grant" => SiwcError::ReauthRequired(msg),
                _ => SiwcError::Transient(msg),
            });
        }

        let tok_resp: TokenEndpointResponse = serde_json::from_str(&body)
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
            format!("ChatGPT ({})", &issued_client_id[..issued_client_id.len().min(10)])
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
        let _guard = self.refresh_gate.lock().await;
        let reg = SiwcRegistry::load_or_create(&self.registry_path)?;
        let acct = reg
            .active_account()
            .ok_or_else(|| SiwcError::ReauthRequired("No ChatGPT account connected.".into()))?;
        let tokens = self
            .secrets
            .load_tokens(&acct.account_id)?
            .ok_or_else(|| SiwcError::ReauthRequired("Saved session cleared; please sign in.".into()))?;

        if !tokens.has_direct_scope() {
            return Err(SiwcError::MissingDirectScope);
        }

        let now = now_unix();
        if !tokens.needs_refresh(now) {
            return Ok(SecretValue::new(tokens.access_token.clone()));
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
        let resp = self
            .http
            .post(&self.endpoints.token_url)
            .form(&form)
            .send()
            .await
            .map_err(|e| SiwcError::Transient(format!("Token refresh network error: {e}")))?;

        let status = resp.status();
        let req_id = extract_request_id(resp.headers());
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let (code, msg) = parse_oauth_error(
                status.as_u16(),
                req_id.as_deref(),
                &body,
                "Refresh failed",
            );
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
        if let Some(tok) = maybe_tokens
            && !tok.refresh_token.is_empty()
            && let Ok(disc) = self.fetch_discovery().await
            && let Some(rev_url) = disc.revocation_endpoint
        {
            let form = [
                ("token", tok.refresh_token.as_str()),
                ("token_type_hint", "refresh_token"),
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
        let p_new = PendingAuth {
            state: "st1".into(),
            nonce: "n1".into(),
            code_verifier: "v1".into(),
            redirect_uri: "http://127.0.0.1:41234/auth/callback".into(),
            existing_account_id: None,
            existing_client_id: None,
        };
        let u_new = build_authorize_url(&ep, "urn:uuid:abc", &p_new.redirect_uri, &p_new, None, None).unwrap();
        assert!(u_new.contains("client_id=dynamic_agent_client"));
        assert!(u_new.contains("agent_name_hint=Aries"));
        assert!(u_new.contains("chatgpt.tokens.use.direct"));

        let p_ret = PendingAuth {
            state: p_new.state.clone(),
            nonce: p_new.nonce.clone(),
            code_verifier: p_new.code_verifier.clone(),
            redirect_uri: p_new.redirect_uri.clone(),
            existing_account_id: Some("acct1".into()),
            existing_client_id: Some("oaiapp_123".into()),
        };
        let u_ret = build_authorize_url(&ep, "urn:uuid:abc", &p_ret.redirect_uri, &p_ret, Some("idt"), Some("a@b.com")).unwrap();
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
        let id = verify_id_token(&jwt, &jwks, "https://auth.openai.com", "oaiapp_test", "nonce_ok", now).unwrap();
        assert_eq!(id.sub, "user_42");
        assert!(verify_id_token(&jwt, &jwks, "https://auth.openai.com", "wrong", "nonce_ok", now).is_err());
        assert!(verify_id_token(&jwt, &jwks, "https://auth.openai.com", "oaiapp_test", "bad_nonce", now).is_err());
        assert!(verify_id_token(&jwt, &jwks, "https://auth.openai.com", "oaiapp_test", "nonce_ok", now + 900).is_err());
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
                let Ok((mut s, _)) = server.accept().await else { break };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = s.read(&mut buf).await else { break };
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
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
                    assert!(!body.contains("scope="), "refresh must omit scope per SIWC docs");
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
                    error: None,
                    error_description: None,
                },
            )
            .await
            .unwrap();
        assert!(summary.connected);
        assert_eq!(summary.email, "me@example.com");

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
    async fn accept_callback_ignores_preconnect_and_stray_paths() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(SiwcAuthManager::accept_callback(listener));

        // 1. Empty speculative preconnect socket
        let s1 = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        drop(s1);

        // 2. Stray non-callback path
        let mut s2 = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s2.write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut r2 = vec![0u8; 256];
        let _ = s2.read(&mut r2).await.unwrap();
        assert!(String::from_utf8_lossy(&r2).starts_with("HTTP/1.1 404"));

        // 3. Real OAuth callback succeeds
        let mut s3 = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s3.write_all(
            b"GET /auth/callback?code=abc&state=xyz&client_id=oaiapp_1 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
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
}
