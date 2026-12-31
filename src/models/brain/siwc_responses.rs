//! OpenAI SIWC (ChatGPT plan) model listing & streaming Responses API client.
//! - `GET {base_url}/models` keeping only `visibility == "list"` (`display_name` -> `slug`).
//! - `POST {base_url}/responses` with `Authorization: Bearer <access_token>`, always setting
//!   `store: false` and `stream: true`, omitting forbidden SIWC preview fields, zero auto-retries,
//!   and distinct handling for `response.completed`, `response.failed`, `response.incomplete`,
//!   usage-limit errors, and interrupted streams.
//!
//! Strictly follows https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference.
//! Never calls `chatgpt.com/backend-api`.

use std::time::Duration;

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::models::{
    ModelError,
    siwc_auth::{SiwcAuthManager, USAGE_SETTINGS_URL},
};

pub const DEFAULT_API_BASE_URL: &str = "https://api.openai.com/v1";

/// Forbidden request body fields per OpenAI SIWC Preview limitations docs.
const FORBIDDEN_FIELDS: &[&str] = &[
    "background",
    "conversation",
    "max_output_tokens",
    "max_tool_calls",
    "metadata",
    "moderation",
    "multi_agent",
    "prompt",
    "prompt_cache_retention",
    "safety_identifier",
    "temperature",
    "top_logprobs",
    "top_p",
    "truncation",
    "user",
    "previous_response_id",
];

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "WIP model listing type preserved during OAuth/model migration"
    )
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiwcModelOption {
    pub slug: String,
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamOutcome {
    Completed { text: String },
    Failed { code: String, message: String },
    Incomplete { reason: String },
    Interrupted { partial_text: String },
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "WIP model listing envelope preserved during OAuth/model migration"
    )
)]
#[derive(Deserialize)]
struct ModelsEnvelope {
    #[serde(default)]
    models: Vec<RawModel>,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "WIP model listing entry preserved during OAuth/model migration"
    )
)]
#[derive(Deserialize)]
struct RawModel {
    slug: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    supported_in_api: Option<bool>,
}

/// Filter `GET /v1/models` keeping only items with `visibility == "list"` and
/// `supported_in_api != false` in server order.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "WIP model listing parser preserved during OAuth/model migration"
    )
)]
pub fn parse_listed_models(json_text: &str) -> Result<Vec<SiwcModelOption>, ModelError> {
    let env: ModelsEnvelope = serde_json::from_str(json_text)
        .map_err(|e| ModelError::Protocol(format!("Invalid models response: {e}")))?;
    Ok(env
        .models
        .into_iter()
        .filter(|m| {
            m.visibility.as_deref() == Some("list")
                && m.supported_in_api != Some(false)
                && !m.slug.trim().is_empty()
        })
        .map(|m| SiwcModelOption {
            display_name: m.display_name.unwrap_or_else(|| m.slug.clone()),
            slug: m.slug,
        })
        .collect())
}

/// Build a compliant SIWC `/v1/responses` JSON body (`store: false`, `stream: true`, no forbidden fields,
/// explicit `role: "system"` items converted to `developer`).
pub fn build_responses_body(model_slug: &str, instructions: Option<&str>, mut input: Vec<Value>) -> Value {
    for item in &mut input {
        if item.get("role").and_then(Value::as_str) == Some("system") {
            item["role"] = json!("developer");
        }
    }
    let mut body = json!({
        "model": model_slug,
        "input": input,
        "store": false,
        "stream": true,
    });
    if let Some(inst) = instructions.filter(|s| !s.trim().is_empty()) {
        body["instructions"] = json!(inst);
    }
    strip_forbidden_fields(&mut body);
    body
}

pub fn strip_forbidden_fields(body: &mut Value) {
    if let Some(obj) = body.as_object_mut() {
        for field in FORBIDDEN_FIELDS {
            obj.remove(*field);
        }
        obj.insert("store".into(), Value::Bool(false));
        obj.insert("stream".into(), Value::Bool(true));
    }
}

/// Translate SIWC HTTP status & structured error codes into plain, actionable messages
/// (never silently retries or switches to paid billing).
pub fn explain_siwc_http_error(status: u16, body: &str) -> String {
    let val = serde_json::from_str::<Value>(body).ok();
    let code = val
        .as_ref()
        .and_then(|v| v.pointer("/error/code").and_then(Value::as_str))
        .unwrap_or("");
    let detail = val
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("detail"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    format_siwc_error_code(status, code, detail)
}

pub fn format_siwc_error_code(status: u16, code: &str, detail: &str) -> String {
    let safe_detail = crate::privacy_shield::redact_secrets(detail);
    match code {
        "subscription_sharing_usage_limit_exceeded"
        | "subscription_sharing_workplace_individual_usage_limit_exceeded" => format!(
            "ChatGPT plan usage limit reached. Check usage at {USAGE_SETTINGS_URL}. Aries did not retry or switch to paid billing."
        ),
        "subscription_sharing_user_not_eligible" => {
            "This ChatGPT account or workspace is not eligible for plan usage. Choose another account or provider.".into()
        }
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            "ChatGPT usage check is temporarily unavailable. Try again shortly.".into()
        }
        "subscription_sharing_unsupported_capability" => format!(
            "Selected model/request uses an unsupported ChatGPT-plan parameter: {safe_detail}"
        ),
        "subscription_sharing_route_not_supported" => {
            "This API route is not supported by ChatGPT plan usage (use POST /v1/responses).".into()
        }
        "subscription_sharing_invalid_user" => {
            "Your ChatGPT session is no longer valid. Please sign in again.".into()
        }
        "chatpass_v2_scope_not_authorized" | "chatpass_v2_invalid_authorization_context" => {
            "ChatGPT plan permission is missing or revoked. Sign in again to re-grant access.".into()
        }
        _ if status == 429 => format!(
            "Rate or usage limit reached (HTTP 429). Check {USAGE_SETTINGS_URL}."
        ),
        _ if status == 401 => "ChatGPT authorization rejected (HTTP 401). Please sign in again.".into(),
        _ if status == 403 => {
            let suffix = if safe_detail.is_empty() { String::new() } else { format!(": {safe_detail}") };
            format!("ChatGPT plan access denied (HTTP 403){suffix}")
        }
        _ => {
            let suffix = if safe_detail.is_empty() { String::new() } else { format!(": {safe_detail}") };
            format!("ChatGPT request failed (HTTP {status}){suffix}")
        }
    }
}

/// Parse an SSE event stream buffer incrementally from raw bytes so multibyte UTF-8
/// characters split across TCP chunks are never corrupted.
pub fn consume_sse_bytes(
    state: &mut SseParser,
    chunk: &[u8],
    on_delta: &mut impl FnMut(&str),
) -> Option<StreamOutcome> {
    state.raw_buf.extend_from_slice(chunk);
    while let Some(pos) = state.raw_buf.iter().position(|&b| b == b'\n') {
        let mut raw_line = state.raw_buf.drain(..=pos).collect::<Vec<u8>>();
        raw_line.pop(); // '\n'
        if raw_line.last() == Some(&b'\r') {
            raw_line.pop();
        }
        let line = String::from_utf8_lossy(&raw_line);
        if let Some(data) = line.strip_prefix("data:") {
            let payload = data.trim();
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            let Ok(ev) = serde_json::from_str::<Value>(payload) else {
                continue;
            };
            match ev.get("type").and_then(Value::as_str) {
                Some("response.output_text.delta") => {
                    if let Some(delta) = ev.get("delta").and_then(Value::as_str) {
                        state.text.push_str(delta);
                        on_delta(delta);
                    }
                }
                Some("response.completed") => {
                    return Some(StreamOutcome::Completed {
                        text: std::mem::take(&mut state.text),
                    });
                }
                Some("response.failed") => {
                    let code = ev
                        .pointer("/response/error/code")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown_error");
                    let msg = ev
                        .pointer("/response/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Response failed");
                    let status = ev
                        .pointer("/response/error/status")
                        .and_then(Value::as_u64)
                        .map(|n| n as u16)
                        .unwrap_or(500);
                    return Some(StreamOutcome::Failed {
                        code: code.into(),
                        message: format_siwc_error_code(status, code, msg),
                    });
                }
                Some("response.incomplete") => {
                    let reason = ev
                        .pointer("/response/incomplete_details/reason")
                        .and_then(Value::as_str)
                        .unwrap_or("incomplete");
                    return Some(StreamOutcome::Incomplete {
                        reason: reason.into(),
                    });
                }
                Some("error") => {
                    let code = ev
                        .pointer("/error/code")
                        .or_else(|| ev.get("code"))
                        .and_then(Value::as_str)
                        .unwrap_or("stream_error");
                    let msg = ev
                        .pointer("/error/message")
                        .or_else(|| ev.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("Stream error");
                    let status = ev
                        .pointer("/error/status")
                        .or_else(|| ev.get("status"))
                        .and_then(Value::as_u64)
                        .map(|n| n as u16)
                        .unwrap_or(500);
                    return Some(StreamOutcome::Failed {
                        code: code.into(),
                        message: format_siwc_error_code(status, code, msg),
                    });
                }
                _ => {}
            }
        }
    }
    None
}

/// Parse an SSE event stream buffer incrementally; only `response.completed` succeeds.
#[cfg(test)]
pub fn consume_sse_chunk(
    state: &mut SseParser,
    chunk: &str,
    on_delta: &mut impl FnMut(&str),
) -> Option<StreamOutcome> {
    consume_sse_bytes(state, chunk.as_bytes(), on_delta)
}

#[derive(Default)]
pub struct SseParser {
    raw_buf: Vec<u8>,
    text: String,
}

/// Client using a `SiwcAuthManager` access token against `https://api.openai.com/v1` (or test fake URL).
pub struct SiwcResponsesClient {
    base_url: String,
    auth: std::sync::Arc<SiwcAuthManager>,
    http: reqwest::Client,
}

impl SiwcResponsesClient {
    pub fn new(base_url: impl Into<String>, auth: std::sync::Arc<SiwcAuthManager>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            auth,
            http,
        }
    }

    #[expect(
        dead_code,
        reason = "WIP client constructor preserved during OAuth/model migration"
    )]
    pub fn production(auth: std::sync::Arc<SiwcAuthManager>) -> Self {
        Self::new(DEFAULT_API_BASE_URL, auth)
    }

    #[expect(
        dead_code,
        reason = "WIP model listing request preserved during OAuth/model migration"
    )]
    pub async fn list_models(&self) -> Result<Vec<SiwcModelOption>, ModelError> {
        let mut refreshed = false;
        loop {
            let token = if refreshed {
                self.auth.force_refresh_access_token().await
            } else {
                self.auth.valid_access_token().await
            }
            .map_err(|e| ModelError::Config(e.to_string()))?;
            let resp = self
                .http
                .get(format!("{}/models", self.base_url))
                .bearer_auth(token.expose())
                .send()
                .await
                .map_err(|e| {
                    ModelError::Unavailable(format!("Could not fetch ChatGPT models: {e}"))
                })?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if status.as_u16() == 401 && !refreshed {
                refreshed = true;
                continue;
            }
            if !status.is_success() {
                return Err(ModelError::Protocol(explain_siwc_http_error(
                    status.as_u16(),
                    &body,
                )));
            }
            return parse_listed_models(&body);
        }
    }

    /// Stream a turn against `POST /v1/responses` with zero generic retries (`maxRetries = 0`),
    /// except at most 1 forced token refresh + retry on HTTP `401`.
    /// Caller supplies the needed conversation history inside `input`.
    pub async fn stream_responses(
        &self,
        model_slug: &str,
        instructions: Option<&str>,
        input: Vec<Value>,
        mut on_delta: impl FnMut(&str),
    ) -> Result<StreamOutcome, ModelError> {
        let body = build_responses_body(model_slug, instructions, input);
        let mut refreshed = false;
        let resp = loop {
            let token = if refreshed {
                self.auth.force_refresh_access_token().await
            } else {
                self.auth.valid_access_token().await
            }
            .map_err(|e| ModelError::Config(e.to_string()))?;
            let resp = self
                .http
                .post(format!("{}/responses", self.base_url))
                .bearer_auth(token.expose())
                .json(&body)
                .send()
                .await
                .map_err(|e| ModelError::Unavailable(format!("ChatGPT request failed: {e}")))?;

            let status = resp.status();
            if status.as_u16() == 401 && !refreshed {
                refreshed = true;
                continue;
            }
            if !status.is_success() {
                let err_body = resp.text().await.unwrap_or_default();
                return Err(ModelError::Protocol(explain_siwc_http_error(
                    status.as_u16(),
                    &err_body,
                )));
            }
            break resp;
        };

        let mut parser = SseParser::default();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = match chunk {
                Ok(b) => b,
                Err(_) => {
                    return Ok(StreamOutcome::Interrupted {
                        partial_text: std::mem::take(&mut parser.text),
                    });
                }
            };
            if let Some(outcome) = consume_sse_bytes(&mut parser, &bytes, &mut on_delta) {
                return Ok(outcome);
            }
        }
        Ok(StreamOutcome::Interrupted {
            partial_text: std::mem::take(&mut parser.text),
        })
    }
}

/// First-class `Brain` implementation backed by `SiwcResponsesClient` ("Continue with ChatGPT").
/// Keeps conversation history client-side (`store: false`, `stream: true`) and emits `Finished`
/// only after `response.completed`.
pub struct SiwcBrain {
    client: std::sync::Arc<SiwcResponsesClient>,
    model: String,
    history: std::sync::Arc<tokio::sync::Mutex<Vec<Value>>>,
}

impl SiwcBrain {
    pub fn new(client: std::sync::Arc<SiwcResponsesClient>, model: impl Into<String>) -> Self {
        Self {
            client,
            model: model.into(),
            history: std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new())),
        }
    }

    pub fn production(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        let auth = std::sync::Arc::new(SiwcAuthManager::production());
        let client = std::sync::Arc::new(SiwcResponsesClient::new(base_url, auth));
        Self::new(client, model)
    }
}

impl crate::models::Brain for SiwcBrain {
    fn retire_session<'a>(&'a self, _session_id: &'a str) -> futures::future::BoxFuture<'a, ()> {
        let hist = self.history.clone();
        Box::pin(async move {
            hist.lock().await.clear();
        })
    }

    fn open(
        &self,
        ctx: crate::models::Ctx,
        mut input: crate::models::Input<crate::models::BrainInput>,
    ) -> crate::models::Output<crate::models::BrainEvent> {
        let client = self.client.clone();
        let model = self.model.clone();
        let history = self.history.clone();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Result<crate::models::BrainEvent, ModelError>>();
        tokio::spawn(async move {
            use futures::StreamExt as _;
            while let Some(item) = input.next().await {
                if ctx.cancellation_token.is_cancelled() {
                    let _ = tx.send(Ok(crate::models::BrainEvent::Interrupted));
                    break;
                }
                let text = match item {
                    crate::models::BrainInput::Text(t) => t,
                    _ => continue,
                };
                let snapshot = {
                    let mut h = history.lock().await;
                    h.push(json!({"type": "message", "role": "user", "content": text}));
                    h.clone()
                };
                let tx_delta = tx.clone();
                let res = client
                    .stream_responses(&model, None, snapshot, move |delta| {
                        let _ = tx_delta.send(Ok(crate::models::BrainEvent::TextDelta(delta.to_string())));
                    })
                    .await;
                match res {
                    Ok(StreamOutcome::Completed { text: reply }) => {
                        history.lock().await.push(json!({
                            "type": "message",
                            "role": "assistant",
                            "content": reply,
                        }));
                        let _ = tx.send(Ok(crate::models::BrainEvent::Finished));
                    }
                    Ok(StreamOutcome::Failed { message, .. }) => {
                        let _ = tx.send(Err(ModelError::Protocol(message)));
                    }
                    Ok(StreamOutcome::Incomplete { reason }) => {
                        let _ = tx.send(Err(ModelError::Protocol(format!(
                            "Response incomplete ({reason}); did not receive response.completed."
                        ))));
                    }
                    Ok(StreamOutcome::Interrupted { .. }) => {
                        let _ = tx.send(Err(ModelError::Protocol(
                            "Response stream interrupted before response.completed.".into(),
                        )));
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                    }
                }
            }
        });
        Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_only_visibility_list_models() {
        let raw = r#"{"models":[
            {"slug":"gpt-6.2-sol","display_name":"GPT-6.2 Sol","visibility":"list"},
            {"slug":"internal-x","display_name":"Internal","visibility":"hide"},
            {"slug":"gpt-6-luna","display_name":"GPT-6 Luna","visibility":"list"}
        ]}"#;
        let models = parse_listed_models(raw).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].slug, "gpt-6.2-sol");
        assert_eq!(models[1].display_name, "GPT-6 Luna");
    }

    #[test]
    fn enforces_store_false_stream_true_and_strips_forbidden_fields() {
        let mut body = build_responses_body(
            "gpt-6.2-sol",
            Some("Be brief."),
            vec![
                json!({"type":"message","role":"system","content":"sys"}),
                json!({"role":"user","content":"hi"}),
            ],
        );
        body["temperature"] = json!(0.5);
        body["previous_response_id"] = json!("resp_1");
        strip_forbidden_fields(&mut body);
        assert_eq!(body["store"], json!(false));
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["input"][0]["role"], json!("developer"));
        assert!(body.get("temperature").is_none());
        assert!(body.get("previous_response_id").is_none());
    }

    #[test]
    fn distinguishes_completed_failed_incomplete_and_interrupted() {
        let mut deltas = String::new();
        let mut p = SseParser::default();
        assert!(consume_sse_chunk(&mut p, "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hel\"}\n\n", &mut |d| deltas.push_str(d)).is_none());
        let done = consume_sse_chunk(&mut p, "data: {\"type\":\"response.output_text.delta\",\"delta\":\"lo\"}\n\ndata: {\"type\":\"response.completed\"}\n\n", &mut |d| deltas.push_str(d)).unwrap();
        assert_eq!(done, StreamOutcome::Completed { text: "Hello".into() });
        assert_eq!(deltas, "Hello");

        let mut p2 = SseParser::default();
        let fail = consume_sse_chunk(
            &mut p2,
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"subscription_sharing_usage_limit_exceeded\",\"message\":\"limit\"}}}\n\n",
            &mut |_| {},
        )
        .unwrap();
        match fail {
            StreamOutcome::Failed { code, message } => {
                assert_eq!(code, "subscription_sharing_usage_limit_exceeded");
                assert!(message.contains("chatgpt.com/settings/usage"));
            }
            _ => panic!("expected Failed"),
        }

        let mut p3 = SseParser::default();
        let inc = consume_sse_chunk(
            &mut p3,
            "data: {\"type\":\"response.incomplete\",\"response\":{\"incomplete_details\":{\"reason\":\"max_tokens\"}}}\n\n",
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(inc, StreamOutcome::Incomplete { reason: "max_tokens".into() });
    }

    #[test]
    fn buffers_split_multibyte_utf8_sse_chunks_and_filters_unsupported_api() {
        let raw = r#"{"models":[
            {"slug":"m1","display_name":"M1","visibility":"list","supported_in_api":true},
            {"slug":"m2","display_name":"M2","visibility":"list","supported_in_api":false}
        ]}"#;
        let models = parse_listed_models(raw).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slug, "m1");

        let full = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"café 🚀\"}\n\ndata: {\"type\":\"response.completed\"}\n\n".as_bytes();
        // Split right inside the 4-byte rocket emoji UTF-8 sequence.
        let split_idx = full.windows(2).position(|w| w == [0xF0, 0x9F]).unwrap() + 2;
        let mut parser = SseParser::default();
        let mut deltas = String::new();
        assert!(consume_sse_bytes(&mut parser, &full[..split_idx], &mut |d| deltas.push_str(d)).is_none());
        let done = consume_sse_bytes(&mut parser, &full[split_idx..], &mut |d| deltas.push_str(d)).unwrap();
        assert_eq!(done, StreamOutcome::Completed { text: "café 🚀".into() });
        assert_eq!(deltas, "café 🚀");

        let msg = format_siwc_error_code(
            429,
            "subscription_sharing_workplace_individual_usage_limit_exceeded",
            "limit",
        );
        assert!(msg.contains("chatgpt.com/settings/usage"));
    }

    #[tokio::test]
    async fn sse_error_preserves_status_and_non_429_default() {
        let mut p = SseParser::default();
        let fail = consume_sse_chunk(
            &mut p,
            "data: {\"type\":\"error\",\"code\":\"server_error\",\"message\":\"boom\"}\n\n",
            &mut |_| {},
        )
        .unwrap();
        match fail {
            StreamOutcome::Failed { message, .. } => {
                assert!(message.contains("HTTP 500"), "got: {message}");
            }
            _ => panic!("expected Failed"),
        }
    }

    #[tokio::test]
    async fn responses_refreshes_once_on_401_and_retries_with_new_token() {
        use std::sync::{
            Arc, Mutex as StdMutex,
            atomic::{AtomicUsize, Ordering},
        };
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        use crate::models::siwc_auth::{
            REQUIRED_DIRECT_SCOPE, SiwcAccountRecord, SiwcEndpoints, SiwcError, SiwcRegistry,
            SiwcSecretStore, SiwcTokenSet, now_unix,
        };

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

        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let resp_hits = Arc::new(AtomicUsize::new(0));
        let token_hits = Arc::new(AtomicUsize::new(0));
        let seen_auths = Arc::new(StdMutex::new(Vec::<String>::new()));
        let rh = resp_hits.clone();
        let th = token_hits.clone();
        let sa = seen_auths.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = server.accept().await else { break };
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
                let resp = if path == "/token" {
                    th.fetch_add(1, Ordering::AcqRel);
                    let body = serde_json::json!({
                        "access_token": "tok_new",
                        "refresh_token": "ref_new",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "scope": format!("openid {REQUIRED_DIRECT_SCOPE}"),
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else if path == "/v1/responses" {
                    if let Some(auth_val) = req.lines().skip(1).take_while(|l| !l.is_empty()).find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.trim().eq_ignore_ascii_case("authorization").then(|| v.trim().to_string())
                    }) {
                        sa.lock().unwrap().push(auth_val);
                    }
                    let hit = rh.fetch_add(1, Ordering::AcqRel) + 1;
                    if hit == 1 {
                        let body = r#"{"error":{"code":"invalid_token","message":"expired"}}"#;
                        format!(
                            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    } else {
                        let body = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\ndata: {\"type\":\"response.completed\"}\n\n";
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    }
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let reg_path = dir.path().join("siwc_registry.json");
        let mut reg = SiwcRegistry::new_with_uuid_host();
        reg.active_account_id = Some("acct_1".into());
        reg.accounts.push(SiwcAccountRecord {
            account_id: "acct_1".into(),
            client_id: "oaiapp_1".into(),
            subject: "sub_1".into(),
            email: "u@example.com".into(),
            label: "u@example.com".into(),
            selected_model_slug: None,
        });
        reg.save(&reg_path).unwrap();

        let store = Arc::new(MemStore::default());
        store
            .save_tokens(
                "acct_1",
                &SiwcTokenSet {
                    access_token: "tok_old".into(),
                    refresh_token: "ref_old".into(),
                    id_token: "id_old".into(),
                    token_type: "Bearer".into(),
                    expires_at: now_unix() + 3600,
                    earliest_refresh_at: None,
                    scopes: vec!["openid".into(), REQUIRED_DIRECT_SCOPE.into()],
                    saved_at: now_unix(),
                },
            )
            .unwrap();

        let auth = Arc::new(SiwcAuthManager::new(
            SiwcEndpoints {
                token_url: format!("{base}/token"),
                ..SiwcEndpoints::default()
            },
            reg_path,
            store,
        ));
        let client = SiwcResponsesClient::new(format!("{base}/v1"), auth);
        let mut deltas = String::new();
        let out = client
            .stream_responses("gpt-6-luna", None, vec![json!({"role":"user","content":"hi"})], |d| {
                deltas.push_str(d)
            })
            .await
            .unwrap();
        assert_eq!(out, StreamOutcome::Completed { text: "ok".into() });
        assert_eq!(deltas, "ok");
        assert_eq!(token_hits.load(Ordering::Acquire), 1);
        assert_eq!(resp_hits.load(Ordering::Acquire), 2);
        assert_eq!(
            *seen_auths.lock().unwrap(),
            vec!["Bearer tok_old".to_string(), "Bearer tok_new".to_string()]
        );
    }

    #[test]
    fn format_siwc_error_code_redacts_secrets_in_detail() {
        let msg = format_siwc_error_code(500, "", "leaked sk-1234567890abcdefghijklmnop");
        assert!(!msg.contains("sk-1234567890abcdefghijklmnop"), "{msg}");
        assert!(msg.contains("HTTP 500"), "{msg}");

        let msg_403 = format_siwc_error_code(403, "", "token sk-1234567890abcdefghijklmnop");
        assert!(!msg_403.contains("sk-1234567890abcdefghijklmnop"), "{msg_403}");
    }
}
