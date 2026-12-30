//! Switchboard WASM plugin for Berea's native MCP endpoint (`POST /mcp`).
//!
//! Every Berea operation in the embedded full catalog is exposed as
//! `berea_<operation>` and forwarded as an MCP `tools/call` over Streamable
//! HTTP with the installation's pre-shared bearer key.

mod catalog;

#[cfg(test)]
mod tests;

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use switchboard_guest_sdk as sdk;

/// A legacy revision Berea negotiates without `initialize`; its stateless
/// endpoint ignores sessions, so each call is a single self-contained POST.
const PROTOCOL_VERSION: &str = "2025-06-18";
/// Index, import and scan control calls can take longer than the host default.
const TIMEOUT_SECONDS: &str = "120";
/// Switchboard rejects WASM tool results whose text plus decoded media exceed
/// 50 KiB, so oversized images are dropped with guidance instead of failing
/// the whole call. Keep a little headroom for the note itself.
const RESPONSE_BUDGET: usize = 50 * 1024 - 1024;

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

#[derive(Clone)]
struct Config {
    endpoint: String,
    key: String,
}

impl Config {
    fn parse(input: &[u8]) -> Result<Self, &'static str> {
        let creds: HashMap<String, Value> =
            serde_json::from_slice(input).map_err(|_| "berea: invalid credentials JSON")?;
        let get = |name: &str| {
            creds
                .get(name)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string()
        };
        let key = get("api_key");
        if key.is_empty() {
            return Err("berea: api_key is required");
        }
        if !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("berea: api_key must be printable ASCII without spaces");
        }
        let endpoint = endpoint(&get("base_url"))?;
        Ok(Self { endpoint, key })
    }

    /// Never echo the key back, even inside an upstream error message.
    fn redact(&self, text: &str) -> String {
        text.replace(&self.key, "[redacted]")
    }
}

/// Normalize the configured origin to the exact `/mcp` endpoint.
fn endpoint(base: &str) -> Result<String, &'static str> {
    let base = base.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("berea: base_url is required, e.g. https://berea.fleet.clark.team");
    }
    let rest = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .ok_or("berea: base_url must start with https:// or http://")?;
    if rest.is_empty()
        || rest.contains(['?', '#', '@', ' '])
        || !rest.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(
            "berea: base_url must be a plain origin without credentials, query or fragment",
        );
    }
    let base = base.strip_suffix("/mcp").unwrap_or(base);
    Ok(format!("{base}/mcp"))
}

#[no_mangle]
pub extern "C" fn name() -> u64 {
    sdk::leaked_string("berea")
}

#[no_mangle]
pub extern "C" fn metadata() -> u64 {
    sdk::leaked_metadata(&sdk::PluginMetadata {
        name: "berea".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        abi_version: 1,
        description: "Berea private library — discover, read, cite and annotate books, audiobooks and stored evidence through Berea's native MCP endpoint.".into(),
        author: "aleksclark".into(),
        homepage: "https://github.com/aleksclark/switchboard_plugins".into(),
        license: "MIT".into(),
        capabilities: vec!["http".into()],
        credential_keys: vec!["base_url".into(), "api_key".into()],
        plain_text_keys: vec!["base_url".into()],
        optional_keys: vec![],
        placeholders: HashMap::from([
            ("base_url".into(), "https://berea.fleet.clark.team".into()),
            ("api_key".into(), "Berea pre-shared key (BEREA_KEY)".into()),
        ]),
    })
}

#[no_mangle]
pub extern "C" fn tools() -> u64 {
    sdk::leaked_result(&serde_json::to_vec(&catalog::tool_definitions()).unwrap_or_default())
}

#[no_mangle]
pub extern "C" fn configure(ptr_size: u64) -> u64 {
    let Ok(mut config) = CONFIG.lock() else {
        return sdk::leaked_string("berea: configuration unavailable");
    };
    // Never keep a previous key after a failed reconfiguration.
    *config = None;
    match Config::parse(&sdk::read_input(ptr_size)) {
        Ok(parsed) => {
            *config = Some(parsed);
            0
        }
        Err(message) => sdk::leaked_string(message),
    }
}

#[no_mangle]
pub extern "C" fn healthy() -> i32 {
    i32::from(CONFIG.lock().is_ok_and(|config| config.is_some()))
}

#[no_mangle]
pub extern "C" fn execute(ptr_size: u64) -> u64 {
    let result = match serde_json::from_slice::<sdk::ExecuteRequest>(&sdk::read_input(ptr_size)) {
        Err(_) => Output::error("berea: invalid request".into()),
        Ok(req) => match CONFIG.lock().ok().and_then(|config| config.clone()) {
            None => Output::error("berea: configure base_url and api_key first".into()),
            Some(config) => call(&config, &req.tool_name, req.args, sdk::host_http_request),
        },
    };
    sdk::leaked_result(&serde_json::to_vec(&result).unwrap_or_default())
}

/// Switchboard's host `ToolResult`, including image media (which the guest
/// SDK's `ToolResult` cannot carry). `data` in media is base64, matching the
/// host's `[]byte` JSON encoding and MCP image content.
#[derive(Serialize, Debug, Default)]
struct Output {
    #[serde(skip_serializing_if = "String::is_empty")]
    data: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    media: Vec<Media>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    is_error: bool,
}

#[derive(Serialize, Debug)]
struct Media {
    data: String,
    mime_type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
}

impl Output {
    fn error(data: String) -> Self {
        Self {
            data,
            is_error: true,
            ..Self::default()
        }
    }
}

fn call(
    config: &Config,
    tool_name: &str,
    args: HashMap<String, Value>,
    send: impl FnOnce(&sdk::HttpRequest) -> Result<sdk::HttpResponse, String>,
) -> Output {
    let Some(tool) = catalog::find(tool_name) else {
        return Output::error(format!("berea: unknown tool {tool_name}"));
    };
    let arguments = match catalog::coerce_args(tool, args) {
        Ok(arguments) => arguments,
        Err(e) => return Output::error(format!("berea: {e}")),
    };
    if let Err(e) = catalog::reject_query_addresses(tool, &arguments) {
        return Output::error(format!("berea: {e}"));
    }
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": tool.name, "arguments": Value::Object(arguments)},
    });
    let request = sdk::HttpRequest {
        method: "POST".into(),
        url: config.endpoint.clone(),
        headers: HashMap::from([
            ("Authorization".into(), format!("Bearer {}", config.key)),
            ("Content-Type".into(), "application/json".into()),
            (
                "Accept".into(),
                "application/json, text/event-stream".into(),
            ),
            ("MCP-Protocol-Version".into(), PROTOCOL_VERSION.into()),
            ("X-Host-Timeout-Seconds".into(), TIMEOUT_SECONDS.into()),
        ]),
        body: body.to_string(),
        ..Default::default()
    };
    let mut output = match send(&request) {
        Err(e) => Output::error(format!("berea: request failed: {e}")),
        Ok(resp) => interpret(resp),
    };
    output.data = config.redact(&output.data);
    output
}

fn interpret(resp: sdk::HttpResponse) -> Output {
    match resp.status {
        401 => return Output::error("berea: unauthorized — check api_key".into()),
        403 => {
            return Output::error(
                "berea: forbidden by the Berea endpoint (Origin or ingress policy)".into(),
            )
        }
        s if s >= 400 => {
            return Output::error(format!(
                "berea: HTTP {s}: {}",
                truncate(resp.body.trim(), 500)
            ))
        }
        _ => {}
    }
    let Some(message) = parse_message(&resp.body) else {
        return Output::error(format!(
            "berea: unreadable MCP response: {}",
            truncate(resp.body.trim(), 500)
        ));
    };
    if let Some(error) = message.get("error") {
        let text = error.get("message").and_then(Value::as_str).unwrap_or("");
        let code = error.get("code").map(Value::to_string).unwrap_or_default();
        return Output::error(format!("berea: MCP error {code}: {text}"));
    }
    match message.get("result") {
        Some(result) => tool_result(result),
        None => Output::error("berea: MCP response has no result".into()),
    }
}

/// Accept either a plain JSON-RPC response or a request-scoped SSE stream,
/// returning the response to our request (id 1), skipping notifications.
fn parse_message(body: &str) -> Option<Value> {
    let body = body.trim();
    if body.starts_with('{') {
        return serde_json::from_str(body).ok();
    }
    let mut events = Vec::new();
    let mut data = String::new();
    for line in body.lines().chain(std::iter::once("")) {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            if !data.is_empty() {
                events.push(std::mem::take(&mut data));
            }
        } else if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    events
        .iter()
        .filter_map(|e| serde_json::from_str::<Value>(e).ok())
        .find(|m| {
            m.get("id") == Some(&json!(1))
                && (m.get("result").is_some() || m.get("error").is_some())
        })
}

/// Prefer structuredContent (Berea's exact JSON result) for data, fall back to
/// text content, and carry image content as media.
fn tool_result(result: &Value) -> Output {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let content = result
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut texts = Vec::new();
    let mut media = Vec::new();
    for item in &content {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    texts.push(text.to_string());
                }
            }
            Some("image") | Some("audio") => {
                if let (Some(data), Some(mime)) = (
                    item.get("data").and_then(Value::as_str),
                    item.get("mimeType").and_then(Value::as_str),
                ) {
                    media.push(Media {
                        data: data.to_string(),
                        mime_type: mime.to_string(),
                        name: String::new(),
                    });
                }
            }
            // Embedded resources: text joins the text content, blobs become
            // media named after the resource URI's last path segment.
            Some("resource") => {
                let resource = item.get("resource").unwrap_or(&Value::Null);
                let field = |key: &str| resource.get(key).and_then(Value::as_str);
                if let Some(text) = field("text") {
                    texts.push(text.to_string());
                } else if let Some(blob) = field("blob") {
                    let uri = field("uri").unwrap_or("");
                    media.push(Media {
                        data: blob.to_string(),
                        mime_type: field("mimeType")
                            .unwrap_or("application/octet-stream")
                            .to_string(),
                        name: uri.rsplit('/').next().unwrap_or("").to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    let data = match result.get("structuredContent") {
        Some(structured) if !structured.is_null() => structured.to_string(),
        _ => texts.join("\n"),
    };
    let data = if data.is_empty() && !media.is_empty() {
        json!({"media": media.len()}).to_string()
    } else {
        data
    };
    fit_budget(Output {
        data,
        media,
        is_error,
    })
}

/// Drop media that would push the result past Switchboard's response limit and
/// explain how to request a smaller rendition.
fn fit_budget(mut out: Output) -> Output {
    let mut used = out.data.len();
    let mut omitted = Vec::new();
    out.media.retain(|m| {
        let bytes = m.data.len() / 4 * 3;
        if used + bytes <= RESPONSE_BUDGET {
            used += bytes;
            true
        } else {
            omitted.push(format!("{} of about {} KB", m.mime_type, bytes / 1024));
            false
        }
    });
    if omitted.is_empty() {
        return out;
    }
    let images = omitted.iter().any(|m| m.starts_with("image/"));
    let note = format!(
        "Omitted {} because Switchboard limits tool responses to 50 KB.{}",
        omitted.join(", "),
        if images {
            " Retry with a smaller region (normalized x, y, width, height, e.g. a 0.25 x 0.25 crop) \
             to view part of it. Exact originals are not available through Switchboard; transfer them \
             natively from Berea (export_original against its own /mcp)."
        } else {
            ""
        }
    );
    out.data = match serde_json::from_str::<Value>(&out.data) {
        Ok(Value::Object(mut map)) => {
            map.insert("media_omitted".into(), Value::String(note));
            Value::Object(map).to_string()
        }
        _ => format!("{}\n{note}", out.data),
    };
    out
}

fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}
