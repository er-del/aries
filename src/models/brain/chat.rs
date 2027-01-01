//! Message, tool and image formats for Chat, Messages and Ollama.
use super::{
    ModelError, ProfileConfig, anthropic, deepseek,
    history::HttpEpoch,
    media, ollama, openai_compat,
    streaming::{StreamingActionScanner, StreamingSayScanner},
    trace,
    transport::{AttemptError, Transport, disable_thinking, invalid_response},
};
use crate::models::exchange::bounded::{Assistant, Client, Codec, Settings};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

pub(in crate::models) type Chat = Client<Protocol>;

#[derive(Clone)]
pub(in crate::models) enum Protocol {
    DeepSeek(deepseek::Mode),
    OpenAI {
        effort: Option<String>,
        disable_thinking: bool,
    },
    Anthropic {
        thinking_budget: Option<u32>,
    },
    Ollama {
        think: Option<Value>,
    },
}

struct CallStreamState {
    scanned_bytes: usize,
    started_at: Instant,
    actions: StreamingActionScanner,
    say: StreamingSayScanner,
    say_chars: usize,
    logged_halt: bool,
    logged_say_end: bool,
}

impl CallStreamState {
    fn new() -> Self {
        Self {
            scanned_bytes: 0,
            started_at: Instant::now(),
            actions: StreamingActionScanner::new(),
            say: StreamingSayScanner::new(),
            say_chars: 0,
            logged_halt: false,
            logged_say_end: false,
        }
    }
}

fn is_batch_tool(name: &str) -> bool {
    matches!(name, "action_block" | "execute_batch")
}

#[derive(Default)]
pub(in crate::models) struct Reply {
    pub text: String,
    pub reasoning: Option<String>,
    pub calls: BTreeMap<u64, Call>,
    pub blocks: BTreeMap<u64, anthropic::Block>,
    pub truncated: bool,
    pub protocol_error: Option<String>,
    stream_scans: BTreeMap<u64, CallStreamState>,
}

impl Reply {
    /// Incrementally inspects new tool-call argument fragments for metrics and debug logging.
    /// Never executes desktop actions; control's owner gate validates the completed batch.
    fn scan_stream_deltas(&mut self) {
        for (&index, call) in &self.calls {
            if !is_batch_tool(&call.name) {
                continue;
            }
            let state = self
                .stream_scans
                .entry(index)
                .or_insert_with(CallStreamState::new);
            if call.arguments.len() < state.scanned_bytes
                || !call.arguments.is_char_boundary(state.scanned_bytes)
            {
                *state = CallStreamState::new();
            }
            let delta = &call.arguments[state.scanned_bytes..];
            if delta.is_empty() {
                continue;
            }
            state.scanned_bytes = call.arguments.len();
            let elapsed_ms =
                u64::try_from(state.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
            let mut emitted_now = 0usize;
            state.actions.feed(delta, |_step| {
                emitted_now += 1;
            });
            if emitted_now > 0 {
                tracing::debug!(
                    target: "aries::models",
                    tool = %call.name,
                    call_index = index,
                    emitted_steps = state.actions.emitted_count(),
                    elapsed_ms,
                    "streamed_action_step_ready"
                );
            }
            if state.actions.halted() && !state.logged_halt {
                state.logged_halt = true;
                tracing::debug!(
                    target: "aries::models",
                    tool = %call.name,
                    call_index = index,
                    emitted_steps = state.actions.emitted_count(),
                    elapsed_ms,
                    "streamed_action_scan_halted"
                );
            }
            let say_chars = &mut state.say_chars;
            state.say.feed(delta, |chunk| {
                *say_chars = say_chars.saturating_add(chunk.chars().count());
            });
            if state.say.is_finished() && !state.logged_say_end && state.say_chars > 0 {
                state.logged_say_end = true;
                tracing::debug!(
                    target: "aries::models",
                    tool = %call.name,
                    call_index = index,
                    say_chars = state.say_chars,
                    elapsed_ms,
                    "streamed_action_say_ready"
                );
            }
        }
    }
}

#[derive(Default)]
pub(in crate::models) struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
    pub extra_content: Option<Value>,
}

impl Call {
    pub fn args(&self) -> Result<Value, ModelError> {
        trace::json("arguments", Some(self), self.arguments.len(), || {
            serde_json::from_str(&self.arguments)
        })
        .map_err(|_| invalid_response())
    }
}

impl Chat {
    pub(in crate::models) fn new_with_motor(
        profile: &ProfileConfig,
        api_key: Option<&str>,
        motor: super::MotorMode,
        vision: media::Vision,
    ) -> Result<Self, ModelError> {
        let protocol = match profile.adapter.as_str() {
            "deepseek-chat" => Protocol::DeepSeek(deepseek::Mode::new(profile)),
            "openai-compat" | "cerebras" => {
                let effort = profile
                    .reasoning_effort
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                Protocol::OpenAI {
                    effort,
                    disable_thinking: disable_thinking(profile),
                }
            }
            "anthropic" => Protocol::Anthropic {
                thinking_budget: anthropic::thinking_budget(profile)?,
            },
            "ollama" => Protocol::Ollama {
                think: ollama::think(profile)?,
            },
            _ => return Err(ModelError::Config("Unknown brain adapter".into())),
        };
        let header = if matches!(protocol, Protocol::Anthropic { .. }) {
            "x-api-key"
        } else {
            "authorization"
        };
        if matches!(
            profile.adapter.as_str(),
            "cerebras" | "anthropic" | "ollama"
        ) && profile.model_id().is_none()
        {
            return Err(ModelError::Config(format!(
                "{} requires a model",
                profile.adapter
            )));
        }
        let transport = Transport::new(profile.endpoint_url()?, api_key, header)?;
        Self::create(protocol, transport, profile, motor, vision)
    }
}

impl Codec for Protocol {
    type Reply = Reply;
    const CHAT: bool = true;

    fn drain_usage(&self) -> bool {
        !matches!(self, Self::Anthropic { .. } | Self::Ollama { .. })
    }
    fn user(&self, text: &str) -> Value {
        json!({"role":"user","content":text})
    }
    fn answers(&self, items: Vec<Value>) -> Vec<Value> {
        if matches!(self, Self::Anthropic { .. }) {
            vec![json!({"role":"user","content":items})]
        } else {
            items
        }
    }
    fn answer(&self, call: &Call, result: &Value) -> Value {
        match self {
            Protocol::Anthropic { .. } => {
                json!({"type":"tool_result","tool_use_id":call.id,"content":result.to_string()})
            }
            Protocol::Ollama { .. } => {
                json!({"role":"tool","tool_name":call.name,"content":result.to_string()})
            }
            _ => json!({"role":"tool","tool_call_id":call.id,"content":result.to_string()}),
        }
    }

    fn attach_image(
        &self,
        turn: &mut Vec<Value>,
        data: &str,
        detail: &str,
    ) -> Result<(), ModelError> {
        let last = turn.last_mut().ok_or_else(invalid_response)?;
        let part = match self {
            Self::Ollama { .. } => {
                last["images"] = json!([data]);
                return Ok(());
            }
            Self::Anthropic { .. } => json!({"type":"image","source":{
                "type":"base64","media_type":"image/jpeg","data":data
            }}),
            Self::DeepSeek(_) | Self::OpenAI { .. } => json!({"type":"image_url","image_url":{
                "url":format!("data:image/jpeg;base64,{data}"),"detail":detail
            }}),
        };
        // Chat Completions only permits text on tools, while DeepSeek
        // supports an image part directly alongside the tool result.
        if matches!(self, Self::OpenAI { .. }) && last["role"] == "tool" {
            turn.push(json!({"role":"user","content":[part]}));
        } else if let Some(blocks) = last["content"].as_array_mut() {
            blocks.push(part);
        } else {
            let text = last["content"].take();
            last["content"] = json!([{"type":"text","text":text},part]);
        }
        Ok(())
    }

    fn request(
        &self,
        cfg: &Settings,
        declarations: Vec<Value>,
        epoch: &HttpEpoch,
        messages: Vec<Value>,
        _session_id: &str,
    ) -> Result<reqwest::RequestBuilder, ModelError> {
        let mut payload = json!({"stream":true});
        payload["messages"] = Value::Array(messages);
        if let Some(model) = &cfg.model {
            payload["model"] = json!(model);
        }
        if !epoch.prefix.is_empty() {
            payload["messages"]
                .as_array_mut()
                .unwrap()
                .insert(0, json!({"role":"user","content":epoch.prefix}));
        }
        let path = match self {
            Self::Anthropic { thinking_budget } => {
                return Ok(anthropic::request(
                    &cfg.transport,
                    payload,
                    declarations,
                    *thinking_budget,
                    cfg.cache.anthropic_breakpoint == Some(true),
                ));
            }
            Self::Ollama { think } => {
                if let Some(keep) = &cfg.cache.keep_alive {
                    payload["keep_alive"] = json!(keep);
                }
                if let Some(think) = think {
                    payload["think"] = think.clone();
                }
                "/api/chat"
            }
            Self::OpenAI {
                disable_thinking,
                effort,
            } => {
                if *disable_thinking {
                    payload["chat_template_kwargs"] = json!({"enable_thinking":false});
                }
                if let Some(effort) = effort {
                    payload["reasoning_effort"] = json!(effort);
                }
                openai_compat::cache(&mut payload, &cfg.cache);
                payload["stream_options"] = json!({"include_usage":true});
                "/chat/completions"
            }
            Self::DeepSeek(mode) => {
                mode.configure(&mut payload);
                "/chat/completions"
            }
        };
        payload["tools"] = declarations
            .into_iter()
            .map(|f| json!({"type":"function","function":f}))
            .collect();
        Ok(cfg.transport.post(path).json(&payload))
    }

    fn absorb(&self, reply: &mut Reply, record: Value) -> Result<bool, AttemptError> {
        let offset = reply.text.len();
        let done = match self {
            Self::Anthropic { .. } => anthropic::absorb(reply, &record)?,
            Self::Ollama { .. } => ollama::absorb(reply, &record)?,
            _ => openai_compat::absorb(reply, &record)?,
        };
        if reply.truncated {
            reply.text.truncate(offset);
        } else {
            reply.scan_stream_deltas();
        }
        Ok(done)
    }

    fn text(reply: &Reply) -> &str {
        &reply.text
    }
    fn finish(&self, reply: Reply, completed: bool, done: bool) -> Result<Assistant, ModelError> {
        if reply.truncated {
            return Err(ModelError::Protocol("Incomplete chat completion".into()));
        }
        if let Some(error) = &reply.protocol_error {
            return Err(ModelError::Protocol(error.clone()));
        }
        if !(completed || (done && (!reply.text.is_empty() || !reply.calls.is_empty()))) {
            return Err(ModelError::Protocol(
                "Chat stream ended before completion".into(),
            ));
        }
        let mut assistant = match self {
            Self::Anthropic { .. } => anthropic::assistant(&reply)?,
            Self::Ollama { .. } => ollama::assistant(&reply)?,
            _ => openai_compat::assistant(&reply),
        };
        if let Self::DeepSeek(mode) = self {
            mode.remember(&mut assistant, reply.reasoning)?;
        }
        Ok(Assistant {
            text: reply.text,
            calls: reply.calls.into_values().collect(),
            items: vec![assistant],
        })
    }
}

#[cfg(test)]
mod stream_scan_tests {
    use super::*;

    #[test]
    fn openai_absorb_scans_action_block_deltas_without_mutating_arguments() {
        let protocol = Protocol::OpenAI {
            effort: None,
            disable_thinking: false,
        };
        let mut reply = Reply::default();
        let fragments = [
            r#"{"say":"hi","steps":[{"#,
            r#""wait":{"ms":10}},"#,
            r#"{"wait":{"ms":20}}]}"#,
        ];
        for (i, frag) in fragments.iter().enumerate() {
            let chunk = if i == 0 {
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"action_block","arguments":frag}}]}}]})
            } else {
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":frag}}]}}]})
            };
            assert!(matches!(protocol.absorb(&mut reply, chunk), Ok(false)));
        }
        let scan = reply.stream_scans.get(&0).unwrap();
        assert_eq!(scan.actions.emitted_count(), 2);
        assert!(!scan.actions.halted());
        assert_eq!(scan.say_chars, 2);
        assert_eq!(reply.calls[&0].arguments, fragments.concat());
    }

    #[test]
    fn anthropic_absorb_halts_scan_on_bad_step_but_preserves_raw_arguments() {
        let protocol = Protocol::Anthropic {
            thinking_budget: None,
        };
        let mut reply = Reply::default();
        assert!(matches!(
            protocol.absorb(
                &mut reply,
                json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tu1","name":"execute_batch","input":{}}}),
            ),
            Ok(false)
        ));
        let raw = r#"{"actions":[{"ok":1},{bad},{"after":2}]}"#;
        assert!(matches!(
            protocol.absorb(
                &mut reply,
                json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":raw}}),
            ),
            Ok(false)
        ));
        let scan = reply.stream_scans.get(&0).unwrap();
        assert_eq!(scan.actions.emitted_count(), 1);
        assert!(scan.actions.halted());
        assert_eq!(reply.calls[&0].arguments, raw);
    }
}
