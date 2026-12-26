//! A tool name selects the operation. The model supplies only its arguments.
use crate::{AgentReply, AgentTool};
use schemars::generate::SchemaSettings;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Format MCP result payloads after version selection. The transport owns
/// JSON-RPC framing and must preserve the client's original request ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpVersion {
    V2025_11_25,
    V2026_07_28,
}

impl McpVersion {
    /// The permitted set can vary per agent. Avoid caching it across clients.
    pub fn list_tools<'a>(self, tools: impl IntoIterator<Item = &'a ToolDefinition>) -> Value {
        let tools: Vec<_> = tools.into_iter().collect();
        match self {
            Self::V2025_11_25 => json!({ "tools": tools }),
            Self::V2026_07_28 => json!({
                "resultType": "complete", "cacheScope": "private", "ttlMs": 0, "tools": tools
            }),
        }
    }

    /// A structured tool result and the identical serialized text for older
    /// clients. The model should consume one representation of the result.
    pub fn call_result(self, reply: &AgentReply) -> Value {
        use AgentReply::*;
        let error = matches!(
            reply,
            Denied {}
                | InvalidTarget {}
                | KeyConflict {}
                | CursorAhead { .. }
                | Busy {}
                | StaleAttempt {}
                | ReplyLimit {}
                | Paused {}
        );
        let data = json!(reply);
        let mut result = json!({
            "content": [{"type":"text", "text":data.to_string()}],
            "structuredContent":data,
            "isError":error
        });
        if self == Self::V2026_07_28 {
            result["resultType"] = json!("complete");
        }
        result
    }
}

/// Derive the MCP tool catalogue from the same Rust enum as the dispatcher.
/// Inline definitions so each input schema works in isolation.
pub fn tool_definitions() -> &'static [ToolDefinition] {
    static TOOLS: LazyLock<Vec<ToolDefinition>> = LazyLock::new(|| {
        let root = SchemaSettings::draft2020_12()
            .with(|settings| settings.inline_subschemas = true)
            .into_generator()
            .into_root_schema_for::<AgentTool>();
        root.as_value()["oneOf"]
            .as_array()
            .expect("tagged tool enum")
            .iter()
            .cloned()
            .map(|mut schema| {
                let fields = schema["properties"]
                    .as_object_mut()
                    .expect("tool parameters");
                let tag = fields.remove("op").expect("tool operation");
                let op = tag["const"].as_str().expect("literal operation");
                schema["required"]
                    .as_array_mut()
                    .expect("required parameters")
                    .retain(|field| field != "op");
                let description = schema
                    .as_object_mut()
                    .unwrap()
                    .remove("description")
                    .expect("tool documentation");
                ToolDefinition {
                    name: format!("chatty_{op}"),
                    description: description.as_str().unwrap().to_owned(),
                    input_schema: schema,
                }
            })
            .collect()
    });
    &TOOLS
}

impl AgentTool {
    /// Decode a named function's argument object. Never let a second tag
    /// inside the object override the operation chosen by the runtime.
    pub fn from_function(name: &str, arguments: Value) -> Result<Self, serde_json::Error> {
        use serde::de::Error;
        let op = name
            .strip_prefix("chatty_")
            .ok_or_else(|| Error::custom("unknown tool"))?;
        let Value::Object(mut fields) = arguments else {
            return Err(Error::custom("tool arguments must be an object"));
        };
        if fields.contains_key("op") {
            return Err(Error::custom("the tool name supplies the operation"));
        }
        fields.insert("op".into(), Value::String(op.into()));
        serde_json::from_value(Value::Object(fields))
    }
}
