//! Flat, GBNF-safe Draft-07 JSON Schema for constrained agent turn decoding.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::memory::MemoryOp;

/// Turn discriminator emitted by the LLM on every step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnKind {
    Call,
    Done,
}

/// Validated model turn deserialized from the constrained JSON envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelTurn {
    pub kind: TurnKind,
    pub tool: String,
    pub args: Value,
    pub say: String,
    pub memory_ops: Vec<MemoryOp>,
}

/// Builds the flat Draft-07 turn response schema matching spec §5.7.
/// Every object sets `additionalProperties: false` and lists all properties in `required`.
pub fn turn_response_schema(tool_names: &[&str]) -> Value {
    let mut tool_enum: Vec<Value> = Vec::with_capacity(tool_names.len() + 1);
    tool_enum.push(Value::String(String::new()));
    for name in tool_names {
        if !name.is_empty() && !tool_enum.iter().any(|v| v.as_str() == Some(*name)) {
            tool_enum.push(Value::String((*name).to_string()));
        }
    }

    json!({
        "type": "object",
        "properties": {
            "kind": {
                "type": "string",
                "enum": ["call", "done"]
            },
            "tool": {
                "type": "string",
                "enum": tool_enum
            },
            "args": {
                "type": "object"
            },
            "say": {
                "type": "string"
            },
            "memory_ops": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "op": {
                            "type": "string",
                            "enum": ["add", "replace", "remove"]
                        },
                        "file": {
                            "type": "string",
                            "enum": ["profile", "apps", "notes"]
                        },
                        "section": { "type": "string" },
                        "text": { "type": "string" },
                        "match": { "type": "string" }
                    },
                    "required": ["op", "file", "section", "text", "match"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["kind", "tool", "args", "say", "memory_ops"],
        "additionalProperties": false
    })
}
