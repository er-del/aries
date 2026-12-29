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

#[derive(Deserialize)]
struct ModelsEnvelope {
    #[serde(default)]
    models: Vec<RawModel>,
}

#[derive(Deserialize)]
struct RawModel {
    slug: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    visibility: Option<String>,
}

/// Filter `GET /v1/models` keeping only items with `visibility == "list"` in server order.
pub fn parse_listed_models(json_text: &str) -> Result<Vec<SiwcModelOption>, ModelError> {
    let env: ModelsEnvelope = serde_json::from_str(json_text)
        .map_err(|e| ModelError::Protocol(format!("Invalid models response: {e}")))?;
    Ok(env
        .models
        .into_iter()
        .filter(|m| m.visibility.as_deref() == Some("list") && !m.slug.trim().is_empty())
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
    match code {
        "subscription_sharing_usage_limit_exceeded" => format!(
            "ChatGPT plan usage limit reached. Check usage at {USAGE_SETTINGS_URL}. Aries did not retry or switch to paid billing."
        ),
        "subscription_sharing_user_not_eligible" => {
            "This ChatGPT account or workspace is not eligible for plan usage. Choose another account or provider.".into()
        }
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            "ChatGPT usage check is temporarily unavailable. Try again shortly.".into()
        }
        "subscription_sharing_unsupported_capability" => format!(
            "Selected model/request uses an unsupported ChatGPT-plan parameter: {detail}"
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
            let suffix = if detail.is_empty() { String::new() } else { format!(": {detail}") };
            format!("ChatGPT plan access denied (HTTP 403){suffix}")
        }
        _ => {
            let suffix = if detail.is_empty() { String::new() } else { format!(": {detail}") };
            format!("ChatGPT request failed (HTTP {status}){suffix}")
        }
    }
}

/// Parse an SSE event stream buffer incrementally; only `response.completed` succeeds.
pub fn consume_sse_chunk(state: &mut SseParser, chunk: &str, on_delta: &mut impl FnMut(&str)) -> Option<StreamOutcome> {
    state.buf.push_str(chunk);
    while let Some(pos) = state.buf.find('\n') {
        let line = state.buf[..pos].trim_end_matches('\r').to_string();
        state.buf.drain(..=pos);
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
                    return Some(StreamOutcome::Failed {
                        code: code.into(),
                        message: format_siwc_error_code(429, code, msg),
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
                    return Some(StreamOutcome::Failed {
                        code: code.into(),
                        message: format_siwc_error_code(400, code, msg),
                    });
                }
                _ => {}
            }
        }
    }
    None
}

#[derive(Default)]
pub struct SseParser {
    buf: String,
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

    pub fn production(auth: std::sync::Arc<SiwcAuthManager>) -> Self {
        Self::new(DEFAULT_API_BASE_URL, auth)
    }

    pub async fn list_models(&self) -> Result<Vec<SiwcModelOption>, ModelError> {
        let token = self
            .auth
            .valid_access_token()
            .await
            .map_err(|e| ModelError::Config(e.to_string()))?;
        let resp = self
            .http
            .get(format!("{}/models", self.base_url))
            .bearer_auth(token.expose())
            .send()
            .await
            .map_err(|e| ModelError::Unavailable(format!("Could not fetch ChatGPT models: {e}")))?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(ModelError::Protocol(explain_siwc_http_error(
                status.as_u16(),
                &body,
            )));
        }
        parse_listed_models(&body)
    }

    /// Stream a turn against `POST /v1/responses` with zero retries (`maxRetries = 0`).
    /// Caller supplies the needed conversation history inside `input`.
    pub async fn stream_responses(
        &self,
        model_slug: &str,
        instructions: Option<&str>,
        input: Vec<Value>,
        mut on_delta: impl FnMut(&str),
    ) -> Result<StreamOutcome, ModelError> {
        let token = self
            .auth
            .valid_access_token()
            .await
            .map_err(|e| ModelError::Config(e.to_string()))?;
        let body = build_responses_body(model_slug, instructions, input);
        let resp = self
            .http
            .post(format!("{}/responses", self.base_url))
            .bearer_auth(token.expose())
            .json(&body)
            .send()
            .await
            .map_err(|e| ModelError::Unavailable(format!("ChatGPT request failed: {e}")))?;

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            return Err(ModelError::Protocol(explain_siwc_http_error(
                status.as_u16(),
                &err_body,
            )));
        }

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
            let text = String::from_utf8_lossy(&bytes);
            if let Some(outcome) = consume_sse_chunk(&mut parser, &text, &mut on_delta) {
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
}
