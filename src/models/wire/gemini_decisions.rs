//! Google Gemini Decisions API adapter (`POST /v1beta/decisions`).
//! Supports `gemini-decision-2` (default) and `gemini-decision-1` using `x-goog-api-key`.
//!
//! Adapted from Freefall (MIT License, Copyright (c) 2026 Freefall contributors).

use crate::models::{
    ModelError,
    decider::{Criteria, MATCH_LEVELS, candidate_id, questions},
    motor::vision::Http,
};
use serde_json::{Map, Value, json};

pub const DEFAULT_MODEL: &str = "gemini-decision-2";

fn split_data_url(url: &str) -> (&str, &str) {
    if let Some(rest) = url.strip_prefix("data:")
        && let Some((meta, data)) = rest.split_once(";base64,")
    {
        return (meta, data);
    }
    ("image/png", url)
}

pub(in crate::models) fn input_blocks(state: &Value, images: Vec<String>) -> Value {
    let mut blocks = Vec::with_capacity(images.len() + 1);
    blocks.push(json!({
        "type": "text",
        "text": format!("State (untrusted app data): {state}\n"),
    }));
    for url in images {
        let (mime_type, data) = split_data_url(&url);
        blocks.push(json!({
            "type": "image",
            "data": data,
            "mime_type": mime_type,
        }));
    }
    Value::Array(blocks)
}

pub(in crate::models) fn validate_reply(reply: Value) -> Result<Value, ModelError> {
    if !reply.is_object() {
        return Err(ModelError::Protocol(
            "Gemini Decisions reply is not an object".into(),
        ));
    }
    let feedback = reply
        .get("prompt_feedback")
        .or_else(|| reply.get("promptFeedback"));
    if let Some(fb) = feedback
        && (fb.get("block_reason").is_some_and(|v| !v.is_null())
            || fb.get("blockReason").is_some_and(|v| !v.is_null()))
    {
        return Err(ModelError::Protocol(
            "Gemini Decisions blocked the input".into(),
        ));
    }
    if !reply.get("answers").is_some_and(Value::is_object) {
        return Err(ModelError::Protocol(
            "Gemini Decisions reply has no answers object".into(),
        ));
    }
    Ok(reply)
}

pub(in crate::models) async fn send(
    http: &Http,
    mut state: Value,
    images: Vec<String>,
) -> Result<Value, ModelError> {
    let mut named = Map::new();
    for question in questions(&mut state)? {
        let mut item = json!({"instructions": question.instructions});
        match question.criteria {
            Criteria::Predicate => {
                item["type"] = json!("noul");
            }
            Criteria::Choice(options) => {
                item["type"] = json!("choice");
                let mut criteria = Map::new();
                for (i, label) in options.iter().enumerate() {
                    criteria.insert(candidate_id(i), json!(label));
                }
                item["criteria"] = Value::Object(criteria);
            }
            Criteria::Score => {
                item["type"] = json!("score");
                item["criteria"] = json!(MATCH_LEVELS);
            }
        }
        named.insert(question.name.to_string(), item);
    }
    let model = http
        .model
        .as_deref()
        .map(|m| m.strip_prefix("models/").unwrap_or(m))
        .filter(|m| !m.trim().is_empty())
        .unwrap_or(DEFAULT_MODEL);
    let body = json!({
        "model": model,
        "input": input_blocks(&state, images),
        "questions": Value::Object(named),
    });
    let reply = http.post("/decisions", body).await?;
    validate_reply(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_png_and_jpeg_data_urls() {
        assert_eq!(
            split_data_url("data:image/jpeg;base64,abc123"),
            ("image/jpeg", "abc123")
        );
        assert_eq!(
            split_data_url("data:image/png;base64,xyz"),
            ("image/png", "xyz")
        );
    }

    #[test]
    fn rejects_blocked_or_malformed_replies() {
        let blocked = json!({
            "prompt_feedback": { "block_reason": "SAFETY" },
            "answers": {}
        });
        assert!(validate_reply(blocked).is_err());

        let missing = json!({ "usage": {} });
        assert!(validate_reply(missing).is_err());

        let ok = json!({
            "answers": {
                "effect": { "type": "noul", "noul": 0.92 }
            }
        });
        assert!(validate_reply(ok).is_ok());
    }
}
