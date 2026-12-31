//! OpenAI Codex Responses API streaming client (`https://chatgpt.com/backend-api/codex/responses`).
//!
//! Reference: `reference/9router/open-sse/executors/codex.js` and
//! `reference/9router/open-sse/providers/registry/codex.js`.
//!
//! WARNING: Uses internal ChatGPT/Codex backend endpoints that OpenAI may change
//! without notice. Keep for personal use only, behind `[codex_oauth] enabled = true`.

use std::{sync::Arc, time::Duration};

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::models::{
    ModelError,
    codex_oauth::{CODEX_CLI_VERSION, CodexOAuthManager, ORIGINATOR},
};

pub const DEFAULT_RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
pub const DEFAULT_MODELS_URL: &str = "https://chatgpt.com/backend-api/codex/models";
const DEFAULT_INSTRUCTIONS: &str = "Reply in as few words as possible (1 short line). Spend tokens on doing the work, not explaining it. Give detailed answers only when asked. Names like 'Smart' can be Chrome/Edge browser profiles, not just apps.";

/// Allowlist of request fields accepted by the Codex Responses endpoint.
const ALLOWED_BODY_FIELDS: &[&str] = &[
    "model",
    "input",
    "instructions",
    "tools",
    "tool_choice",
    "stream",
    "store",
    "reasoning",
    "service_tier",
    "include",
    "prompt_cache_key",
    "client_metadata",
    "text",
    "parallel_tool_calls",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexModelOption {
    pub id: String,
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodexStreamOutcome {
    Completed { text: String },
    Failed { code: String, message: String },
    Incomplete { reason: String },
    Interrupted { partial_text: String },
}

#[derive(Default)]
pub struct CodexSseParser {
    raw_buf: Vec<u8>,
    text: String,
}

/// Parse Codex Responses SSE chunks incrementally from raw bytes (UTF-8 chunk-safe).
pub fn consume_codex_sse_bytes(
    state: &mut CodexSseParser,
    chunk: &[u8],
    on_delta: &mut impl FnMut(&str),
) -> Option<CodexStreamOutcome> {
    state.raw_buf.extend_from_slice(chunk);
    while let Some(pos) = state.raw_buf.iter().position(|&b| b == b'\n') {
        let mut raw_line = state.raw_buf.drain(..=pos).collect::<Vec<u8>>();
        raw_line.pop();
        if raw_line.last() == Some(&b'\r') {
            raw_line.pop();
        }
        let line = String::from_utf8_lossy(&raw_line);
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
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
                return Some(CodexStreamOutcome::Completed {
                    text: std::mem::take(&mut state.text),
                });
            }
            Some("response.failed") => {
                let code = ev
                    .pointer("/response/error/code")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown_error")
                    .to_string();
                let msg = ev
                    .pointer("/response/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Codex response failed")
                    .to_string();
                return Some(CodexStreamOutcome::Failed { code, message: msg });
            }
            Some("response.incomplete") => {
                let reason = ev
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("incomplete")
                    .to_string();
                return Some(CodexStreamOutcome::Incomplete { reason });
            }
            Some("error") => {
                let code = ev
                    .pointer("/error/code")
                    .or_else(|| ev.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("stream_error")
                    .to_string();
                let msg = ev
                    .pointer("/error/message")
                    .or_else(|| ev.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Codex stream error")
                    .to_string();
                return Some(CodexStreamOutcome::Failed { code, message: msg });
            }
            _ => {}
        }
    }
    None
}

fn is_server_item_id(id: &str) -> bool {
    id.starts_with("rs_")
        || id.starts_with("fc_")
        || id.starts_with("resp_")
        || id.starts_with("msg_")
}

/// Normalize a Codex Responses request body:
/// - `system` role -> `developer`
/// - Strip server-generated IDs (`rs_`, `fc_`, `resp_`, `msg_`) incompatible with `store: false`
/// - Always force `stream: true` and `store: false`
/// - Inject default `instructions` when empty
/// - Drop any field outside `ALLOWED_BODY_FIELDS`
pub fn build_codex_request_body(
    model: &str,
    instructions: Option<&str>,
    mut input: Vec<Value>,
    session_id: &str,
) -> Value {
    input.retain_mut(|item| {
        if let Some(id) = item.as_str() {
            return !is_server_item_id(id);
        }
        if let Some(obj) = item.as_object_mut() {
            if obj.get("type").and_then(Value::as_str) == Some("item_reference") {
                return false;
            }
            if obj.get("role").and_then(Value::as_str) == Some("system") {
                obj.insert("role".into(), json!("developer"));
            }
            if let Some(id) = obj.get("id").and_then(Value::as_str)
                && is_server_item_id(id)
            {
                obj.remove("id");
            }
        }
        true
    });

    if input.is_empty() {
        input.push(json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": "..."}]
        }));
    }

    let inst = instructions
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_INSTRUCTIONS);

    let mut body = json!({
        "model": model,
        "input": input,
        "instructions": inst,
        "stream": true,
        "store": false,
        "prompt_cache_key": session_id,
    });

    if let Some(obj) = body.as_object_mut() {
        obj.retain(|k, _| ALLOWED_BODY_FIELDS.contains(&k.as_str()));
    }
    body
}

/// Format HTTP errors from the Codex backend clearly for 401, 429, and unsupported model.
pub fn explain_codex_http_error(status: u16, model: &str, body: &str) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let code = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/code")
                .or_else(|| v.pointer("/error/type"))
                .or_else(|| v.get("code"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    let detail = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("detail"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");

    if status == 401 {
        return "OpenAI Codex authorization rejected (HTTP 401). Please run `aries codex-oauth login` again.".into();
    }
    if status == 429 {
        let reset = parsed
            .as_ref()
            .and_then(|v| v.pointer("/error/resets_in_seconds").and_then(Value::as_u64))
            .map(|s| format!(" Resets in {s}s."))
            .unwrap_or_default();
        let msg = if detail.is_empty() {
            "Usage or rate limit reached.".to_owned()
        } else {
            crate::privacy_shield::redact_secrets(detail)
        };
        return format!("OpenAI Codex rate limit (HTTP 429): {msg}{reset}");
    }
    if code == "model_not_found"
        || detail.to_ascii_lowercase().contains("model")
            && (status == 400 || status == 404)
            && (detail.to_ascii_lowercase().contains("not found")
                || detail.to_ascii_lowercase().contains("not supported")
                || detail.to_ascii_lowercase().contains("unsupported"))
    {
        return format!(
            "Model `{model}` is not available for this ChatGPT account (HTTP {status}). Run `aries codex-oauth models` to list available models."
        );
    }
    if detail.is_empty() {
        format!("OpenAI Codex request failed (HTTP {status}).")
    } else {
        format!(
            "OpenAI Codex request failed (HTTP {status}): {}",
            crate::privacy_shield::redact_secrets(detail)
        )
    }
}

/// Parse models returned by `GET /backend-api/codex/models`.
/// Supports `{ models: [{ slug, display_name }] }` and `{ data: [{ id, name }] }`.
pub fn parse_codex_models(json_text: &str) -> Result<Vec<CodexModelOption>, ModelError> {
    let val: Value = serde_json::from_str(json_text)
        .map_err(|e| ModelError::Protocol(format!("Invalid Codex models JSON: {e}")))?;
    let mut out = Vec::new();
    let arr = val
        .get("models")
        .or_else(|| val.get("data"))
        .and_then(Value::as_array);
    if let Some(items) = arr {
        for item in items {
            if item.get("visibility").and_then(Value::as_str) == Some("hide") {
                continue;
            }
            let Some(id) = item
                .get("slug")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            else {
                continue;
            };
            let display_name = item
                .get("display_name")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string();
            out.push(CodexModelOption {
                id: id.to_string(),
                display_name,
            });
        }
    }
    Ok(out)
}

pub struct CodexResponsesClient {
    responses_url: String,
    models_url: String,
    auth: Arc<CodexOAuthManager>,
    http: reqwest::Client,
}

impl CodexResponsesClient {
    pub fn new(
        responses_url: impl Into<String>,
        models_url: impl Into<String>,
        auth: Arc<CodexOAuthManager>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        Self {
            responses_url: responses_url.into(),
            models_url: models_url.into(),
            auth,
            http,
        }
    }

    pub fn production(auth: Arc<CodexOAuthManager>) -> Self {
        Self::new(DEFAULT_RESPONSES_URL, DEFAULT_MODELS_URL, auth)
    }

    fn apply_headers(
        &self,
        req: reqwest::RequestBuilder,
        access_token: &str,
        account_id: Option<&str>,
        session_id: &str,
    ) -> reqwest::RequestBuilder {
        let mut req = req
            .bearer_auth(access_token)
            .header("originator", ORIGINATOR)
            .header("User-Agent", format!("{ORIGINATOR}/{CODEX_CLI_VERSION}"))
            .header("version", CODEX_CLI_VERSION)
            .header("session_id", session_id);
        if let Some(id) = account_id.filter(|s| !s.trim().is_empty()) {
            req = req.header("ChatGPT-Account-ID", id);
        }
        req
    }

    /// Fetch the model list available to the signed-in ChatGPT account.
    pub async fn list_models(&self) -> Result<Vec<CodexModelOption>, ModelError> {
        let session_id = Uuid::new_v4().to_string();
        let mut refreshed = false;
        loop {
            let (token, acct_id) = if refreshed {
                self.auth.force_refresh().await
            } else {
                self.auth.valid_credentials().await
            }
            .map_err(|e| ModelError::Config(e.to_string()))?;

            let req = self
                .http
                .get(&self.models_url)
                .query(&[("client_version", CODEX_CLI_VERSION)])
                .header("Accept", "application/json");
            let resp = self
                .apply_headers(req, token.expose(), acct_id.as_deref(), &session_id)
                .send()
                .await
                .map_err(|e| {
                    ModelError::Unavailable(format!("Could not fetch Codex models: {e}"))
                })?;

            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if status.as_u16() == 401 && !refreshed {
                refreshed = true;
                continue;
            }
            if !status.is_success() {
                return Err(ModelError::Protocol(explain_codex_http_error(
                    status.as_u16(),
                    "",
                    &body,
                )));
            }
            return parse_codex_models(&body);
        }
    }

    /// Stream a single Responses turn against the Codex backend.
    /// Retries at most once on HTTP 401 after forcing a token refresh.
    pub async fn stream_responses(
        &self,
        model: &str,
        instructions: Option<&str>,
        input: Vec<Value>,
        on_delta: impl FnMut(&str),
    ) -> Result<CodexStreamOutcome, ModelError> {
        self.stream_responses_with_cancel(
            model,
            instructions,
            input,
            None,
            None,
            on_delta,
        )
        .await
    }

    /// Stream a single Responses turn honoring optional cancellation token and deadline.
    pub async fn stream_responses_with_cancel(
        &self,
        model: &str,
        instructions: Option<&str>,
        input: Vec<Value>,
        cancel: Option<&tokio_util::sync::CancellationToken>,
        deadline: Option<tokio::time::Instant>,
        mut on_delta: impl FnMut(&str),
    ) -> Result<CodexStreamOutcome, ModelError> {
        let session_id = Uuid::new_v4().to_string();
        let body = build_codex_request_body(model, instructions, input, &session_id);
        let mut refreshed = false;
        let resp = loop {
            if cancel.is_some_and(|c| c.is_cancelled()) {
                return Err(ModelError::Cancelled);
            }
            if deadline.is_some_and(|d| tokio::time::Instant::now() >= d) {
                return Err(ModelError::DeadlineExceeded);
            }
            let (token, acct_id) = if refreshed {
                self.auth.force_refresh().await
            } else {
                self.auth.valid_credentials().await
            }
            .map_err(|e| ModelError::Config(crate::privacy_shield::redact_secrets(&e.to_string())))?;

            let req = self
                .http
                .post(&self.responses_url)
                .header("Accept", "text/event-stream")
                .header("Content-Type", "application/json")
                .json(&body);
            let send_fut = self
                .apply_headers(req, token.expose(), acct_id.as_deref(), &session_id)
                .send();
            let resp = tokio::select! {
                biased;
                _ = async {
                    match cancel {
                        Some(c) => c.cancelled().await,
                        None => std::future::pending().await,
                    }
                } => return Err(ModelError::Cancelled),
                _ = async {
                    match deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending().await,
                    }
                } => return Err(ModelError::DeadlineExceeded),
                res = send_fut => res.map_err(|e| {
                    ModelError::Unavailable(format!(
                        "Codex request failed: {}",
                        crate::privacy_shield::redact_secrets(&e.to_string())
                    ))
                })?,
            };

            let status = resp.status();
            if status.as_u16() == 401 && !refreshed {
                refreshed = true;
                continue;
            }
            if !status.is_success() {
                let err_body = resp.text().await.unwrap_or_default();
                let msg = explain_codex_http_error(status.as_u16(), model, &err_body);
                return Err(ModelError::Protocol(msg));
            }
            break resp;
        };

        let mut parser = CodexSseParser::default();
        let mut stream = resp.bytes_stream();
        loop {
            let chunk = tokio::select! {
                biased;
                _ = async {
                    match cancel {
                        Some(c) => c.cancelled().await,
                        None => std::future::pending().await,
                    }
                } => {
                    return Ok(CodexStreamOutcome::Interrupted {
                        partial_text: std::mem::take(&mut parser.text),
                    });
                }
                _ = async {
                    match deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending().await,
                    }
                } => return Err(ModelError::DeadlineExceeded),
                next = stream.next() => next,
            };
            let Some(chunk) = chunk else {
                break;
            };
            let bytes = match chunk {
                Ok(b) => b,
                Err(_) => {
                    return Ok(CodexStreamOutcome::Interrupted {
                        partial_text: std::mem::take(&mut parser.text),
                    });
                }
            };
            if let Some(outcome) = consume_codex_sse_bytes(&mut parser, &bytes, &mut on_delta) {
                return Ok(outcome);
            }
        }
        Ok(CodexStreamOutcome::Interrupted {
            partial_text: std::mem::take(&mut parser.text),
        })
    }
}

/// First-class `Brain` implementation backed by `CodexResponsesClient` (CodexOAuth).
/// Keeps per-session conversation history client-side (`store: false`, `stream: true`)
/// and emits `Finished` only after `response.completed`.
pub struct CodexOAuthBrain {
    client: Arc<CodexResponsesClient>,
    model: String,
    histories: Arc<tokio::sync::Mutex<std::collections::HashMap<String, Vec<Value>>>>,
}

impl CodexOAuthBrain {
    pub fn new(client: Arc<CodexResponsesClient>, model: impl Into<String>) -> Self {
        Self {
            client,
            model: model.into(),
            histories: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    pub fn production(model: impl Into<String>) -> Self {
        let auth = Arc::new(CodexOAuthManager::production());
        let client = Arc::new(CodexResponsesClient::production(auth));
        Self::new(client, model)
    }
}

impl crate::models::Brain for CodexOAuthBrain {
    fn retire_session<'a>(&'a self, session_id: &'a str) -> futures::future::BoxFuture<'a, ()> {
        let histories = self.histories.clone();
        Box::pin(async move {
            histories.lock().await.remove(session_id);
        })
    }

    fn open(
        &self,
        ctx: crate::models::Ctx,
        mut input: crate::models::Input<crate::models::BrainInput>,
    ) -> crate::models::Output<crate::models::BrainEvent> {
        let client = self.client.clone();
        let model = self.model.clone();
        let histories = self.histories.clone();
        let (tx, rx) =
            tokio::sync::mpsc::unbounded_channel::<Result<crate::models::BrainEvent, ModelError>>();
        let session_key = ctx.session_id.clone();
        tokio::spawn(async move {
            use futures::StreamExt as _;
            loop {
                let item = tokio::select! {
                    biased;
                    _ = tx.closed() => break,
                    _ = ctx.cancellation_token.cancelled() => {
                        let _ = tx.send(Ok(crate::models::BrainEvent::Interrupted));
                        break;
                    }
                    next = input.next() => match next {
                        Some(item) => item,
                        None => break,
                    },
                };
                if ctx.cancellation_token.is_cancelled() {
                    let _ = tx.send(Ok(crate::models::BrainEvent::Interrupted));
                    break;
                }
                let text = match item {
                    crate::models::BrainInput::Text(t) => t,
                    _ => continue,
                };
                let snapshot = {
                    let mut map = histories.lock().await;
                    let h = map.entry(session_key.clone()).or_default();
                    h.push(json!({"type": "message", "role": "user", "content": text}));
                    h.clone()
                };
                let tx_delta = tx.clone();
                let res = client
                    .stream_responses_with_cancel(
                        &model,
                        None,
                        snapshot,
                        Some(&ctx.cancellation_token),
                        Some(ctx.deadline),
                        move |delta| {
                            let _ = tx_delta
                                .send(Ok(crate::models::BrainEvent::TextDelta(delta.to_string())));
                        },
                    )
                    .await;
                match res {
                    Ok(CodexStreamOutcome::Completed { text: reply }) => {
                        histories
                            .lock()
                            .await
                            .entry(session_key.clone())
                            .or_default()
                            .push(json!({
                                "type": "message",
                                "role": "assistant",
                                "content": reply,
                            }));
                        let _ = tx.send(Ok(crate::models::BrainEvent::Finished));
                    }
                    Ok(CodexStreamOutcome::Failed { message, .. }) => {
                        let _ = tx.send(Err(ModelError::Protocol(message)));
                    }
                    Ok(CodexStreamOutcome::Incomplete { reason }) => {
                        let _ = tx.send(Err(ModelError::Protocol(format!(
                            "Response incomplete ({reason}); did not receive response.completed."
                        ))));
                    }
                    Ok(CodexStreamOutcome::Interrupted { .. }) => {
                        if ctx.cancellation_token.is_cancelled() {
                            let _ = tx.send(Ok(crate::models::BrainEvent::Interrupted));
                            break;
                        }
                        let _ = tx.send(Err(ModelError::Protocol(
                            "Response stream interrupted before response.completed.".into(),
                        )));
                    }
                    Err(ModelError::Cancelled) => {
                        let _ = tx.send(Ok(crate::models::BrainEvent::Interrupted));
                        break;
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
    fn request_body_strips_forbidden_and_converts_system_to_developer() {
        let input = vec![
            json!({"role": "system", "id": "msg_123", "content": [{"type": "input_text", "text": "sys"}]}),
            json!({"type": "item_reference", "id": "rs_999"}),
            json!({"role": "user", "content": [{"type": "input_text", "text": "hi"}]}),
        ];
        let body = build_codex_request_body("gpt-6-luna", None, input, "sess-1");
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert_eq!(body["prompt_cache_key"], "sess-1");
        let items = body["input"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["role"], "developer");
        assert!(items[0].get("id").is_none());
    }

    #[test]
    fn sse_parser_handles_deltas_split_across_chunks_and_completion() {
        let mut parser = CodexSseParser::default();
        let mut streamed = String::new();
        let c1 = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hel";
        let c2 = "lo \"}\n\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"world!\"}\n";
        let c3 = "data: {\"type\":\"response.completed\"}\n\n";
        assert!(consume_codex_sse_bytes(&mut parser, c1.as_bytes(), &mut |d| streamed.push_str(d)).is_none());
        assert!(consume_codex_sse_bytes(&mut parser, c2.as_bytes(), &mut |d| streamed.push_str(d)).is_none());
        let out = consume_codex_sse_bytes(&mut parser, c3.as_bytes(), &mut |d| streamed.push_str(d));
        assert_eq!(streamed, "Hello world!");
        assert_eq!(
            out,
            Some(CodexStreamOutcome::Completed {
                text: "Hello world!".into()
            })
        );
    }

    #[test]
    fn error_messages_cover_401_429_and_unsupported_model() {
        let e401 = explain_codex_http_error(401, "m", "");
        assert!(e401.contains("401") && e401.contains("login"));

        let e429 = explain_codex_http_error(
            429,
            "m",
            r#"{"error":{"type":"usage_limit_reached","message":"Limit hit","resets_in_seconds":120}}"#,
        );
        assert!(e429.contains("429") && e429.contains("120s"));

        let e_model = explain_codex_http_error(
            400,
            "bad-model",
            r#"{"error":{"code":"model_not_found","message":"Model not found"}}"#,
        );
        assert!(e_model.contains("bad-model") && e_model.contains("models"));
    }

    #[test]
    fn parses_models_envelope_and_filters_hidden() {
        let raw = r#"{"models":[
            {"slug":"gpt-6-luna","display_name":"GPT 6 Luna","visibility":"list"},
            {"slug":"internal-x","display_name":"Hidden","visibility":"hide"}
        ]}"#;
        let models = parse_codex_models(raw).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-6-luna");
    }

    #[test]
    fn explain_codex_http_error_redacts_secrets_in_detail() {
        let msg = explain_codex_http_error(
            500,
            "m",
            r#"{"error":{"message":"bad bearer sk-1234567890abcdefghijklmnop"}}"#,
        );
        assert!(!msg.contains("sk-1234567890abcdefghijklmnop"), "{msg}");
        assert!(msg.contains("HTTP 500"), "{msg}");

        let msg_429 = explain_codex_http_error(
            429,
            "m",
            r#"{"error":{"message":"token sk-1234567890abcdefghijklmnop denied","resets_in_seconds":30}}"#,
        );
        assert!(!msg_429.contains("sk-1234567890abcdefghijklmnop"), "{msg_429}");
    }

    #[tokio::test]
    async fn codex_retire_session_scopes_history_per_session() {
        use crate::models::Brain;
        let auth = Arc::new(CodexOAuthManager::production());
        let client = Arc::new(CodexResponsesClient::new(
            "http://127.0.0.1:1/responses",
            "http://127.0.0.1:1/models",
            auth,
        ));
        let brain = CodexOAuthBrain::new(client, "gpt-6-luna");
        {
            let mut map = brain.histories.lock().await;
            map.insert("s1".into(), vec![json!({"role": "user", "content": "one"})]);
            map.insert("s2".into(), vec![json!({"role": "user", "content": "two"})]);
        }
        brain.retire_session("s1").await;
        let map = brain.histories.lock().await;
        assert!(!map.contains_key("s1"));
        assert_eq!(map.get("s2").map(Vec::len), Some(1));
    }
}
