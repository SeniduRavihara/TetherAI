use crate::event::AgentEvent;
use serde_json::Value;
use tether_core::job::TokenUsage;

pub fn parse_stream_line(line: &str) -> Option<AgentEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        // Only plain text counts: an agent may legitimately write these words in its answer.
        if trimmed.contains("Authentication required") {
            return Some(AgentEvent::AuthRequired);
        }
        return Some(AgentEvent::Notice {
            message: trimmed.to_string(),
        });
    };

    let event_type = v.get("event")?.as_str()?;
    match event_type {
        "init" => {
            let conv_id = v
                .get("conversation_id")
                .or_else(|| v.pointer("/init/conversation_id"))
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
                        thinking_tokens: u
                            .get("thinking_tokens")
                            .and_then(|t| t.as_u64())
                            .unwrap_or(0),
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
                    thinking_tokens: u
                        .get("thinking_tokens")
                        .and_then(|t| t.as_u64())
                        .unwrap_or(0),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_init() {
        let line = r#"{"event":"init","conversation_id":"conv-123","init":{"cwd":"/work","tools":["read_file","edit_file"],"permission_mode":"always-proceed"}}"#;
        let event = parse_stream_line(line).expect("parse init");
        match event {
            AgentEvent::Init {
                conversation_id,
                tools,
                permission_mode,
            } => {
                assert_eq!(conversation_id, "conv-123");
                assert_eq!(tools, vec!["read_file", "edit_file"]);
                assert_eq!(permission_mode.as_deref(), Some("always-proceed"));
            }
            other => panic!("Unexpected event: {:?}", other),
        }
    }

    #[test]
    fn test_parse_text_delta() {
        let line = r#"{"event":"step_update","step_update":{"conversation_id":"conv-123","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"Navbar is updated"}}"#;
        let event = parse_stream_line(line).expect("parse text delta");
        match event {
            AgentEvent::TextDelta { delta } => {
                assert_eq!(delta, "Navbar is updated");
            }
            other => panic!("Unexpected event: {:?}", other),
        }
    }

    #[test]
    fn test_parse_tool_call() {
        let line = r#"{"event":"step_update","step_update":{"conversation_id":"conv-123","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"edit_file","tool_input":{"path":"index.html"}}}"#;
        let event = parse_stream_line(line).expect("parse tool call");
        match event {
            AgentEvent::ToolCall {
                tool_name,
                parameters,
            } => {
                assert_eq!(tool_name, "edit_file");
                assert!(parameters.is_some());
                assert_eq!(parameters.unwrap()["path"], "index.html");
            }
            other => panic!("Unexpected event: {:?}", other),
        }
    }

    #[test]
    fn test_parse_step_done() {
        let line = r#"{"event":"step_update","step_update":{"conversation_id":"conv-123","step_index":1,"state":"DONE","step_type":"agent_response","duration_seconds":3.45,"usage":{"input_tokens":1200,"output_tokens":80,"thinking_tokens":50,"total_tokens":1280}}}"#;
        let event = parse_stream_line(line).expect("parse step done");
        match event {
            AgentEvent::StepDone {
                step_index,
                duration_seconds,
                usage,
            } => {
                assert_eq!(step_index, 1);
                assert_eq!(duration_seconds, Some(3.45));
                let u = usage.expect("usage exists");
                assert_eq!(u.total_tokens, 1280);
                assert_eq!(u.thinking_tokens, 50);
            }
            other => panic!("Unexpected event: {:?}", other),
        }
    }

    #[test]
    fn test_parse_result() {
        let line = r#"{"event":"result","result":{"conversation_id":"conv-123","status":"SUCCESS","response":"Job completed successfully\n","duration_seconds":12.3,"num_turns":2,"usage":{"input_tokens":5000,"output_tokens":200,"thinking_tokens":100,"total_tokens":5200}}}"#;
        let event = parse_stream_line(line).expect("parse result");
        match event {
            AgentEvent::Result {
                status,
                response,
                usage,
            } => {
                assert_eq!(status, "SUCCESS");
                assert_eq!(response, "Job completed successfully\n");
                assert_eq!(usage.unwrap().total_tokens, 5200);
            }
            other => panic!("Unexpected event: {:?}", other),
        }
    }

    #[test]
    fn test_parse_auth_required() {
        let line = "Authentication required. Please visit the URL to log in:";
        let event = parse_stream_line(line).expect("parse auth required");
        assert!(matches!(event, AgentEvent::AuthRequired));
    }

    #[test]
    fn test_parse_empty_and_unknown() {
        assert!(parse_stream_line("   ").is_none());

        let line = r#"{"event":"custom_telemetry","some_key":"some_val"}"#;
        let event = parse_stream_line(line).expect("parse notice");
        match event {
            AgentEvent::Notice { message } => {
                assert!(message.contains("custom_telemetry"));
            }
            other => panic!("Unexpected event: {:?}", other),
        }
    }
}
