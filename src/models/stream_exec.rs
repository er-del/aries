//! Streaming OpenAI-compatible SSE line executor with backoff and opt-in failover.
//!
//! Reads SSE chunks incrementally, passes text through `StreamGuard` + `LineParser`,
//! and invokes the caller's callback **as soon as each command line is complete**.

use std::time::Duration;

use futures::StreamExt;
use reqwest::{Client, StatusCode, header::RETRY_AFTER};
use serde_json::{Value, json};

use crate::{
    grammar::{CoordinateSpace, LineParser, Parsed, StreamGuard},
    models::{
        ModelError,
        resilience::{BackoffPolicy, FailoverPolicy, FailoverTarget, parse_retry_after},
    },
};

/// Result of streaming a completion and dispatching each line as it completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamExecSummary {
    pub provider_used: String,
    pub model_used: String,
    pub failed_over: bool,
    pub retries: usize,
    pub commands_emitted: usize,
    pub bad_lines: usize,
    pub malformed_chunks: usize,
}

/// Streams an OpenAI-compatible `/chat/completions` request with `stream: true`,
/// invoking `on_command` immediately whenever a complete command line arrives.
#[allow(clippy::too_many_arguments)]
pub async fn stream_commands_with_resilience<F>(
    client: &Client,
    policy: &FailoverPolicy,
    backoff: &BackoffPolicy,
    api_key: Option<&str>,
    prompt: &str,
    frame_size: (Option<u32>, Option<u32>),
    space: CoordinateSpace,
    mut on_command: F,
) -> Result<StreamExecSummary, ModelError>
where
    F: FnMut(Parsed),
{
    match run_target_with_backoff(
        client,
        &policy.primary,
        backoff,
        api_key,
        prompt,
        frame_size,
        space,
        &mut on_command,
    )
    .await
    {
        Ok(mut summary) => {
            summary.failed_over = false;
            Ok(summary)
        }
        Err(primary_err) => {
            let secondary = match policy.permitted_secondary() {
                Ok(Some(target)) => target,
                Ok(None) => return Err(primary_err),
                Err(consent_err) => return Err(consent_err),
            };
            let mut summary = run_target_with_backoff(
                client,
                secondary,
                backoff,
                api_key,
                prompt,
                frame_size,
                space,
                &mut on_command,
            )
            .await?;
            summary.failed_over = true;
            Ok(summary)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_target_with_backoff<F>(
    client: &Client,
    target: &FailoverTarget,
    backoff: &BackoffPolicy,
    api_key: Option<&str>,
    prompt: &str,
    frame_size: (Option<u32>, Option<u32>),
    space: CoordinateSpace,
    on_command: &mut F,
) -> Result<StreamExecSummary, ModelError>
where
    F: FnMut(Parsed),
{
    let url = format!("{}/chat/completions", target.base_url.trim_end_matches('/'));
    let mut retries = 0usize;

    loop {
        let mut req = client.post(&url).json(&json!({
            "model": target.model,
            "stream": true,
            "messages": [{ "role": "user", "content": prompt }],
        }));
        if let Some(key) = api_key
            && !key.trim().is_empty()
        {
            req = req.bearer_auth(key);
        }
        if let Some(timeout) = backoff.request_timeout {
            req = req.timeout(timeout);
        }

        let response = req
            .send()
            .await
            .map_err(|e| ModelError::Transport(format!("Request to {} failed: {e}", target.name)))?;

        if matches!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            if retries >= backoff.max_retries {
                return Err(ModelError::Transport(format!(
                    "Transient HTTP {} from {} after {} retries",
                    response.status().as_u16(),
                    target.name,
                    retries
                )));
            }
            let retry_after: Option<Duration> = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_retry_after);
            let delay = backoff.delay_for(retries, retry_after);
            retries += 1;
            tokio::time::sleep(delay).await;
            continue;
        }

        if !response.status().is_success() {
            return Err(ModelError::Transport(format!(
                "Provider {} returned HTTP {}",
                target.name,
                response.status().as_u16()
            )));
        }

        let mut guard = StreamGuard::new();
        let mut parser = LineParser::new(frame_size.0, frame_size.1, space);
        let mut sse_buf = String::new();
        let mut commands_emitted = 0usize;
        let mut bad_lines = 0usize;
        let mut malformed_chunks = 0usize;

        let mut bytes = response.bytes_stream();
        while let Some(chunk) = bytes.next().await {
            let chunk = chunk
                .map_err(|e| ModelError::Transport(format!("Stream read error: {e}")))?;
            let text = String::from_utf8_lossy(&chunk);
            sse_buf.push_str(&text);

            while let Some(pos) = sse_buf.find('\n') {
                let raw_line = sse_buf[..pos].trim_end_matches('\r').to_owned();
                sse_buf.drain(..=pos);
                let line = raw_line.trim();
                if line.is_empty() || line.starts_with(':') {
                    continue;
                }
                let Some(data) = line.strip_prefix("data:") else {
                    malformed_chunks += 1;
                    continue;
                };
                let data = data.trim();
                if data == "[DONE]" {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(data) else {
                    malformed_chunks += 1;
                    continue;
                };
                let Some(delta) = value
                    .pointer("/choices/0/delta/content")
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                let clean = guard.feed_plain(delta);
                for parsed in parser.feed(&clean, None) {
                    match &parsed {
                        Parsed::Command(_) => {
                            commands_emitted += 1;
                            on_command(parsed);
                        }
                        Parsed::Rejected(_) => {
                            bad_lines += 1;
                        }
                    }
                }
            }
        }

        for parsed in parser.flush(None) {
            match &parsed {
                Parsed::Command(_) => {
                    commands_emitted += 1;
                    on_command(parsed);
                }
                Parsed::Rejected(_) => {
                    bad_lines += 1;
                }
            }
        }

        return Ok(StreamExecSummary {
            provider_used: target.name.clone(),
            model_used: target.model.clone(),
            failed_over: false,
            retries,
            commands_emitted,
            bad_lines,
            malformed_chunks,
        });
    }
}
