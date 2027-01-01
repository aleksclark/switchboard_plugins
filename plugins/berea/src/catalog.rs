//! Berea's full MCP tool catalog, embedded from `catalog.json`, and the
//! translation between Switchboard's flat string parameters and Berea's typed
//! JSON Schemas.

use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;
use switchboard_guest_sdk::ToolDefinition;

pub const PREFIX: &str = "berea_";

/// Tool whose description carries Switchboard's "Start here" wayfinding.
const ENTRY_POINT: &str = "discover";

/// Operations not offered through Switchboard:
/// - `read_original`: Berea marks it as an editor-import service capability,
///   not a model browsing tool.
/// - `export_original`: carries original bytes as embedded resource chunks of
///   at least 64 KiB, which can never fit Switchboard's response limit.
const EXCLUDED: &[&str] = &["read_original", "export_original"];

// The native description suggests a shell command and a native-only fallback.
// Here the URL itself can be retained by the gateway before result processing.
const DOWNLOAD_DESCRIPTION: &str = concat!(
    "Mint a one-hour signed bearer URL for the exact, unsanitized original of a managed raster image/map, ",
    "supplementary file or PDF. Switchboard history and pinned results may retain the URL. ",
    "Use the evidence digest for images and supplements, original_digest for managed PDFs. ",
    "GET the returned url directly without Authorization, cookies or redirects; verify bytes and sha256. ",
    "Do not put the URL in command lines, logs, prompts or tool arguments.",
);

/// Parameters that carry source addresses. Berea keeps a raw query only as
/// private transport data, but Switchboard may persist tool arguments before
/// the plugin sees them, even for calls refused here. Refusing query-bearing
/// addresses keeps them from being forwarded and teaches the right path; it
/// cannot unlog them. Sensitive query URLs must never be passed to
/// Switchboard at all, only submitted natively to Berea.
const ADDRESS_PARAMS: &[(&str, &str)] = &[("submit_import", "urls"), ("inspect_web", "url")];

const ADDRESS_NOTE: &str = concat!(
    " Through Switchboard, addresses must not contain a query string (?…): Switchboard records",
    " tool arguments, so submit query-bearing addresses directly to Berea's native /mcp and",
    " afterwards refer to them by source_id, revision or the public #query-sha256= form. Select",
    " captured directory links by directory_revision_id and link_positions instead.",
);

#[derive(Deserialize)]
pub struct Tool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "inputSchema", default)]
    pub input_schema: Value,
    #[serde(default)]
    pub annotations: Annotations,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Annotations {
    #[serde(default)]
    pub read_only_hint: bool,
    #[serde(default)]
    pub destructive_hint: bool,
}

pub fn tools() -> &'static [Tool] {
    static CATALOG: OnceLock<Vec<Tool>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut tools: Vec<Tool> =
            serde_json::from_str(include_str!("../catalog.json")).unwrap_or_default();
        tools.retain(|t| !EXCLUDED.contains(&t.name.as_str()));
        tools
    })
}

/// Look up a Berea operation by its Switchboard tool name (`berea_<op>`).
pub fn find(tool_name: &str) -> Option<&'static Tool> {
    let op = tool_name.strip_prefix(PREFIX)?;
    tools().iter().find(|t| t.name == op)
}

pub fn tool_definitions() -> Vec<ToolDefinition> {
    tools().iter().map(definition).collect()
}

fn definition(tool: &Tool) -> ToolDefinition {
    let schema = &tool.input_schema;
    let mut description = String::new();
    if tool.name == ENTRY_POINT {
        description.push_str(
            "Start here: find books, audiobooks and stored evidence in the Berea private library. \
             Pass a returned revision_id or locator to berea_read, berea_inspect or berea_outline. ",
        );
    }
    description.push_str(if tool.name == "create_download_url" {
        DOWNLOAD_DESCRIPTION
    } else {
        tool.description.trim()
    });
    if ADDRESS_PARAMS.iter().any(|(op, _)| *op == tool.name) {
        description.push_str(ADDRESS_NOTE);
    }
    let effect = match (
        tool.annotations.read_only_hint,
        tool.annotations.destructive_hint,
    ) {
        (true, _) => " [read-only]",
        (false, true) => " [write, destructive]",
        (false, false) => " [write]",
    };
    description.push_str(effect);

    let parameters = properties(schema)
        .map(|props| {
            props
                .iter()
                .map(|(name, prop)| (name.clone(), describe_param(prop)))
                .collect()
        })
        .unwrap_or_default();
    ToolDefinition {
        name: format!("{PREFIX}{}", tool.name),
        description,
        parameters,
        required: required(schema),
    }
}

fn properties(schema: &Value) -> Option<&Map<String, Value>> {
    schema.get("properties").and_then(Value::as_object)
}

fn required(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn type_of(schema: &Value) -> &str {
    schema.get("type").and_then(Value::as_str).unwrap_or("")
}

/// One line per parameter: type, allowed values, Berea's description and, for
/// structured values, the expected JSON shape.
fn describe_param(prop: &Value) -> String {
    let ty = type_of(prop);
    let mut out = match ty {
        "object" => "JSON object".to_string(),
        "array" => "JSON array".to_string(),
        "" => "value".to_string(),
        other => other.to_string(),
    };
    if let Some(values) = enum_values(prop) {
        out.push_str(&format!(", one of: {values}"));
    }
    if let Some(desc) = prop.get("description").and_then(Value::as_str) {
        out.push_str(". ");
        out.push_str(desc.trim());
    }
    if matches!(ty, "object" | "array") {
        out.push_str(" Shape: ");
        out.push_str(&shape(prop, 0));
        // The flattened shape loses nested descriptions and conditionals.
        // Keep the server's eligibility restrictions visible on registry rules.
        if let Some(note) = prop
            .pointer("/items/properties/xml_profile/description")
            .and_then(Value::as_str)
        {
            out.push_str(" xml_profile: ");
            out.push_str(note);
        }
    }
    out
}

fn enum_values(prop: &Value) -> Option<String> {
    let values = prop.get("enum")?.as_array()?;
    let rendered: Vec<String> = values
        .iter()
        .map(|v| {
            v.as_str()
                .map(String::from)
                .unwrap_or_else(|| v.to_string())
        })
        .collect();
    Some(rendered.join("|"))
}

/// Compact, human-readable rendering of a JSON Schema's structure.
fn shape(schema: &Value, depth: usize) -> String {
    if depth > 4 {
        return "…".into();
    }
    match type_of(schema) {
        "object" => {
            let req = required(schema);
            let fields: Vec<String> = properties(schema)
                .map(|props| {
                    props
                        .iter()
                        .map(|(name, prop)| {
                            let mark = if req.contains(name) { "" } else { "?" };
                            format!("{name}{mark}: {}", shape(prop, depth + 1))
                        })
                        .collect()
                })
                .unwrap_or_default();
            format!("{{{}}}", fields.join(", "))
        }
        "array" => format!(
            "[{}]",
            schema
                .get("items")
                .map(|items| shape(items, depth + 1))
                .unwrap_or_else(|| "any".into())
        ),
        "" => "any".into(),
        other => match enum_values(schema) {
            Some(values) => values,
            None => other.into(),
        },
    }
}

/// Refuse query-bearing source addresses before anything is sent. The error
/// never repeats the address.
pub fn reject_query_addresses(tool: &Tool, args: &Map<String, Value>) -> Result<(), String> {
    for (op, param) in ADDRESS_PARAMS {
        if tool.name != *op {
            continue;
        }
        let has_query = |v: &Value| v.as_str().is_some_and(|s| s.contains('?'));
        let refused = match args.get(*param) {
            Some(Value::Array(items)) => items.iter().any(has_query),
            Some(value) => has_query(value),
            None => false,
        };
        if refused {
            return Err(format!(
                "argument {param}: query-bearing addresses are not accepted through Switchboard because it \
                 records tool arguments; submit them directly to Berea's native /mcp, or select captured \
                 directory links with directory_revision_id and link_positions"
            ));
        }
    }
    Ok(())
}

/// Coerce Switchboard's loosely typed arguments into the JSON types Berea's
/// strict schemas expect. Agents frequently send numbers, booleans and
/// structured values as strings; Berea itself validates everything else.
pub fn coerce_args(
    tool: &Tool,
    args: HashMap<String, Value>,
) -> Result<Map<String, Value>, String> {
    coerce_object(&tool.input_schema, args).map_err(|e| format!("argument {e}"))
}

fn coerce(schema: &Value, value: Value) -> Result<Value, String> {
    let ty = type_of(schema);
    let text = match value {
        Value::String(text) => text,
        Value::Object(map) if ty == "object" => {
            return coerce_object(schema, map).map(Value::Object)
        }
        Value::Array(items) if ty == "array" => {
            return coerce_array(schema, items).map(Value::Array)
        }
        other => return Ok(other),
    };
    let trimmed = text.trim();
    match ty {
        "integer" => trimmed
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| "expected an integer".into()),
        "number" => trimmed
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| "expected a number".into()),
        "boolean" => match trimmed.to_ascii_lowercase().as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err("expected true or false".into()),
        },
        "object" => match serde_json::from_str(trimmed) {
            Ok(parsed @ Value::Object(_)) => coerce(schema, parsed),
            _ => Err("expected a JSON object".into()),
        },
        "array" => {
            let item_type = type_of(schema.get("items").unwrap_or(&Value::Null));
            match serde_json::from_str(trimmed) {
                Ok(parsed @ Value::Array(_)) => coerce(schema, parsed),
                // A bare scalar means a one-element array, e.g. one position.
                Ok(parsed) if !matches!(parsed, Value::Object(_)) && item_type != "object" => {
                    coerce(schema, Value::Array(vec![parsed]))
                }
                // A plain string for a string array means one element, e.g. one URL.
                Err(_) if item_type == "string" => Ok(Value::Array(vec![Value::String(text)])),
                _ => Err("expected a JSON array".into()),
            }
        }
        _ => Ok(Value::String(text)),
    }
}

fn coerce_object(
    schema: &Value,
    fields: impl IntoIterator<Item = (String, Value)>,
) -> Result<Map<String, Value>, String> {
    let props = properties(schema);
    let mut out = Map::new();
    for (name, value) in fields {
        if value.is_null() {
            // A malformed profile is not a request for the strict reader.
            // This applies to both submit_import and nested registry rules.
            if name == "xml_profile" {
                return Err("xml_profile: expected a profile or omission".into());
            }
            continue;
        }
        let value = match props.and_then(|p| p.get(&name)) {
            Some(prop) => coerce(prop, value).map_err(|e| format!("{name}: {e}"))?,
            None => value,
        };
        out.insert(name, value);
    }
    Ok(out)
}

fn coerce_array(schema: &Value, items: Vec<Value>) -> Result<Vec<Value>, String> {
    match schema.get("items") {
        Some(item_schema) => items.into_iter().map(|v| coerce(item_schema, v)).collect(),
        None => Ok(items),
    }
}
