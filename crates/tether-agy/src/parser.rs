use crate::event::AgentEvent;
use serde_json::Value;
use tether_core::job::TokenUsage;

pub fn parse_stream_line(line: &str) -> Option<AgentEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Check for plain-text auth notice
    if trimmed.contains("Authentication required") {
        return Some(AgentEvent::AuthRequired);
    }

    // Try parsing as JSON
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return Some(AgentEvent::Notice {
            message: trimmed.to_string(),
        });
    };

    let event_type = v.get("event")?.as_str()?;
    match event_type {
        "init" => {
            let conv_id = v
                .get("conversation_id")
                .and_then(|c| c.as_str())
                .unwrap_or_default()
                .to_string();
            let init_obj = v.get("init");
            let tools = init_obj
                .and_then(|i| i.get("tools"))
                .and_then(|t| t.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let perm = init_obj
                .and_then(|i| i.get("permission_mode"))
                .and_then(|p| p.as_str())
                .map(|s| s.to_string());

            Some(AgentEvent::Init {
                conversation_id: conv_id,
                tools,
                permission_mode: perm,
            })
        }
        "step_update" => {
            let su = v.get("step_update")?;
            let step_idx = su.get("step_index").and_then(|s| s.as_u64()).unwrap_or(0) as usize;
            let step_type = su
                .get("step_type")
                .and_then(|s| s.as_str())
                .unwrap_or("unknown")
                .to_string();
            let state = su.get("state").and_then(|s| s.as_str()).unwrap_or("");

            if let Some(delta) = su.get("text_delta").and_then(|d| d.as_str()) {
                if !delta.is_empty() {
                    return Some(AgentEvent::TextDelta {
                        delta: delta.to_string(),
                    });
                }
            }

            if let Some(tool_name) = su.get("tool_name").and_then(|t| t.as_str()) {
                let params = su.get("tool_input").cloned();
                return Some(AgentEvent::ToolCall {
                    tool_name: tool_name.to_string(),
                    parameters: params,
                });
            }

            if state == "DONE" {
                let duration = su.get("duration_seconds").and_then(|d| d.as_f64());
                let usage = su.get("usage").and_then(|u| {
                    Some(TokenUsage {
                        input_tokens: u.get("input_tokens")?.as_u64()?,
                        output_tokens: u.get("output_tokens")?.as_u64()?,
                        thinking_tokens: u.get("thinking_tokens").and_then(|t| t.as_u64()).unwrap_or(0),
                        total_tokens: u.get("total_tokens")?.as_u64()?,
                    })
                });
                return Some(AgentEvent::StepDone {
                    step_index: step_idx,
                    duration_seconds: duration,
                    usage,
                });
            }

            Some(AgentEvent::StepStart {
                step_index: step_idx,
                step_type,
            })
        }
        "result" => {
            let res = v.get("result")?;
            let status = res
                .get("status")
                .and_then(|s| s.as_str())
                .unwrap_or("UNKNOWN")
                .to_string();
            let response = res
                .get("response")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string();
            let usage = res.get("usage").and_then(|u| {
                Some(TokenUsage {
                    input_tokens: u.get("input_tokens")?.as_u64()?,
                    output_tokens: u.get("output_tokens")?.as_u64()?,
                    thinking_tokens: u.get("thinking_tokens").and_then(|t| t.as_u64()).unwrap_or(0),
                    total_tokens: u.get("total_tokens")?.as_u64()?,
                })
            });

            Some(AgentEvent::Result {
                status,
                response,
                usage,
            })
        }
        _ => Some(AgentEvent::Notice {
            message: trimmed.to_string(),
        }),
    }
}
