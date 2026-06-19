use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

// ─── ToolSchema ───────────────────────────────────────────────────────────────

/// Protocol-neutral tool declaration.  Converted to the per-protocol wire shape
/// by `to_openai_tools` / `to_anthropic_tools` before sending to the LLM.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    /// JSON Schema object describing the tool parameters.
    pub parameters: Value,
}

// ─── ToolCall ─────────────────────────────────────────────────────────────────

/// A single tool invocation as returned by the LLM in a function-calling response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Parsed arguments object.  For OpenAI the wire value is a JSON string;
    /// this field always holds the *parsed* object.  If argument parsing fails
    /// the raw string is preserved as `{"_raw": "<original>"}`.
    pub arguments: Value,
}

// ─── Tool-name sanitization for function-calling wire ────────────────────────
//
// OpenAI / DeepSeek / 多数 OpenAI 兼容厂商要求 function name 匹配 `^[a-zA-Z0-9_-]+$`
// （**不允许点号**）。AgentX 工具名用点分层（如 `file.read`、`delivery.im_macos_dmg.check`），
// 直接发会被厂商 400 拒绝（"模型调用出错"）。
//
// 方案：发给 LLM 前点号 `.` → 连字符 `-`（连字符在允许集内·下划线原样保留·因此
// `delivery.im_macos_dmg.check` → `delivery-im_macos_dmg-check` 可逆）；解析 LLM 返回的
// tool_call 名时连字符 `-` → 点号 `.` 还原成执行器认识的原名。
// 约束：工具名本身不得含字面连字符（AgentX 命名只用点/下划线/字母数字·满足）。

/// 工具名 → LLM 线格式（点号转连字符·满足 `^[a-zA-Z0-9_-]+$`）。
pub fn sanitize_tool_name(name: &str) -> String {
    name.replace('.', "-")
}

/// LLM 返回的工具名 → 执行器原名（连字符还原点号）。
pub fn unsanitize_tool_name(name: &str) -> String {
    name.replace('-', ".")
}

// ─── Protocol converters: ToolSchema → request `tools` array ─────────────────

/// Convert protocol-neutral tools to the OpenAI Chat / Responses wire shape:
/// `[{ "type": "function", "function": { "name", "description", "parameters" } }]`
pub fn to_openai_tools(tools: &[ToolSchema]) -> Value {
    json!(tools
        .iter()
        .map(|t| json!({
            "type": "function",
            "function": {
                "name": sanitize_tool_name(&t.name),
                "description": t.description,
                "parameters": t.parameters,
            }
        }))
        .collect::<Vec<_>>())
}

/// Convert protocol-neutral tools to the Anthropic wire shape:
/// `[{ "name", "description", "input_schema": parameters }]`
pub fn to_anthropic_tools(tools: &[ToolSchema]) -> Value {
    json!(tools
        .iter()
        .map(|t| json!({
            "name": sanitize_tool_name(&t.name),
            "description": t.description,
            "input_schema": t.parameters,
        }))
        .collect::<Vec<_>>())
}

// ─── Protocol parsers: response → Vec<ToolCall> ───────────────────────────────

/// Parse tool calls from an OpenAI Chat response value.
///
/// Reads `/choices/0/message/tool_calls` → each `{ id, function: { name, arguments } }`.
/// The `arguments` field is a JSON-encoded string; it is decoded here.
/// If decoding fails the raw string is stored as `{"_raw": "<original>"}`.
pub fn parse_openai_tool_calls(value: &Value) -> Vec<ToolCall> {
    let Some(calls) = value
        .pointer("/choices/0/message/tool_calls")
        .and_then(|v| v.as_array())
    else {
        return vec![];
    };

    calls
        .iter()
        .filter_map(|call| {
            let id = call.get("id")?.as_str()?.to_string();
            let func = call.get("function")?;
            let name = unsanitize_tool_name(func.get("name")?.as_str()?);
            let arguments = match func.get("arguments").and_then(|a| a.as_str()) {
                Some(raw) => serde_json::from_str(raw).unwrap_or_else(|_| json!({"_raw": raw})),
                None => func
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
            };
            Some(ToolCall { id, name, arguments })
        })
        .collect()
}

/// Parse tool calls from an Anthropic response value.
///
/// Reads the top-level `content` array for blocks where `type == "tool_use"`:
/// `{ id, name, input: <object> }`.  `input` is used directly as `arguments`.
pub fn parse_anthropic_tool_calls(value: &Value) -> Vec<ToolCall> {
    let Some(content) = value.get("content").and_then(|v| v.as_array()) else {
        return vec![];
    };

    content
        .iter()
        .filter_map(|block| {
            if block.get("type")?.as_str()? != "tool_use" {
                return None;
            }
            let id = block.get("id")?.as_str()?.to_string();
            let name = unsanitize_tool_name(block.get("name")?.as_str()?);
            let arguments = block
                .get("input")
                .cloned()
                .unwrap_or_else(|| json!({}));
            Some(ToolCall { id, name, arguments })
        })
        .collect()
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn weather_tool() -> ToolSchema {
        ToolSchema {
            name: "get_weather".to_string(),
            description: "Get current weather".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "location": { "type": "string" }
                },
                "required": ["location"]
            }),
        }
    }

    // ── Shape assertions ──────────────────────────────────────────────────────

    #[test]
    fn to_openai_tools_shape() {
        let tools = vec![weather_tool()];
        let wire = to_openai_tools(&tools);
        assert_eq!(wire[0]["type"], "function");
        assert_eq!(wire[0]["function"]["name"], "get_weather");
        assert_eq!(wire[0]["function"]["description"], "Get current weather");
        assert!(wire[0]["function"]["parameters"].is_object());
    }

    #[test]
    fn to_anthropic_tools_shape() {
        let tools = vec![weather_tool()];
        let wire = to_anthropic_tools(&tools);
        assert_eq!(wire[0]["name"], "get_weather");
        assert_eq!(wire[0]["description"], "Get current weather");
        assert!(wire[0]["input_schema"].is_object());
    }

    #[test]
    fn to_openai_tools_empty() {
        let wire = to_openai_tools(&[]);
        assert_eq!(wire, json!([]));
    }

    // ── OpenAI parse round-trip ───────────────────────────────────────────────

    #[test]
    fn parse_openai_tool_calls_round_trip() {
        let response = json!({
            "choices": [{
                "message": {
                    "tool_calls": [{
                        "id": "call_abc",
                        "type": "function",
                        "function": {
                            "name": "get_weather",
                            "arguments": "{\"location\":\"Paris\"}"
                        }
                    }]
                }
            }]
        });
        let calls = parse_openai_tool_calls(&response);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_abc");
        assert_eq!(calls[0].name, "get_weather");
        assert_eq!(calls[0].arguments["location"], "Paris");
    }

    #[test]
    fn parse_openai_tool_calls_bad_arguments_preserved_as_raw() {
        let response = json!({
            "choices": [{
                "message": {
                    "tool_calls": [{
                        "id": "call_bad",
                        "function": {
                            "name": "do_thing",
                            "arguments": "not valid json{"
                        }
                    }]
                }
            }]
        });
        let calls = parse_openai_tool_calls(&response);
        assert_eq!(calls.len(), 1);
        assert!(calls[0].arguments.get("_raw").is_some());
    }

    #[test]
    fn parse_openai_tool_calls_missing_returns_empty() {
        let response = json!({"choices": [{"message": {"content": "hello"}}]});
        assert!(parse_openai_tool_calls(&response).is_empty());
    }

    // ── Anthropic parse round-trip ────────────────────────────────────────────

    #[test]
    fn parse_anthropic_tool_calls_round_trip() {
        let response = json!({
            "content": [
                { "type": "text", "text": "Let me check that." },
                {
                    "type": "tool_use",
                    "id": "toolu_01",
                    "name": "get_weather",
                    "input": { "location": "Tokyo" }
                }
            ]
        });
        let calls = parse_anthropic_tool_calls(&response);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "toolu_01");
        assert_eq!(calls[0].name, "get_weather");
        assert_eq!(calls[0].arguments["location"], "Tokyo");
    }

    #[test]
    fn parse_anthropic_tool_calls_skips_text_blocks() {
        let response = json!({
            "content": [
                { "type": "text", "text": "Some text" },
                { "type": "thinking", "thinking": "inner thought" }
            ]
        });
        assert!(parse_anthropic_tool_calls(&response).is_empty());
    }

    #[test]
    fn parse_anthropic_tool_calls_multiple() {
        let response = json!({
            "content": [
                { "type": "tool_use", "id": "t1", "name": "foo", "input": {"a": 1} },
                { "type": "tool_use", "id": "t2", "name": "bar", "input": {"b": 2} }
            ]
        });
        let calls = parse_anthropic_tool_calls(&response);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "foo");
        assert_eq!(calls[1].name, "bar");
    }
}
