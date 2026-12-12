mod tools;

use serde_json::{json, Value};
use std::{collections::HashMap, sync::Mutex};
use switchboard_guest_sdk as sdk;

struct Config {
    port: u16,
    token: String,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
type Args = HashMap<String, Value>;

#[no_mangle]
pub extern "C" fn name() -> u64 {
    sdk::leaked_string("document")
}

#[no_mangle]
pub extern "C" fn metadata() -> u64 {
    sdk::leaked_metadata(&sdk::PluginMetadata {
        name: "document".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        abi_version: 1,
        description:
            "Public HTTPS PDF and text reader. Requires the local document reader companion.".into(),
        author: "aleksclark".into(),
        homepage: "https://github.com/aleksclark/switchboard_plugins/tree/master/plugins/document"
            .into(),
        license: "MIT".into(),
        capabilities: vec!["http".into()],
        credential_keys: vec!["reader_port".into(), "reader_token".into()],
        plain_text_keys: vec!["reader_port".into()],
        optional_keys: vec![],
        placeholders: HashMap::from([
            (
                "reader_port".into(),
                "Port printed by the local reader".into(),
            ),
            (
                "reader_token".into(),
                "Local DOCUMENT_TOKEN (64 hex digits)".into(),
            ),
        ]),
    })
}

#[no_mangle]
pub extern "C" fn tools() -> u64 {
    sdk::leaked_result(&serde_json::to_vec(&tools::tool_definitions()).unwrap_or_default())
}

fn parse_config(input: &[u8]) -> Option<Config> {
    let mut creds: HashMap<String, String> = serde_json::from_slice(input).ok()?;
    let port = creds.get("reader_port")?.parse().ok()?;
    let token = creds.remove("reader_token")?;
    (port >= 1024 && token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(Config { port, token })
}

#[no_mangle]
pub extern "C" fn configure(ptr_size: u64) -> u64 {
    let Ok(mut config) = CONFIG.lock() else {
        return sdk::leaked_string("configuration unavailable");
    };
    *config = parse_config(&sdk::read_input(ptr_size));
    if config.is_none() {
        return sdk::leaked_string(
            "expected reader_port (1024-65535) and reader_token (64 hex digits)",
        );
    }
    0
}

#[no_mangle]
pub extern "C" fn healthy() -> i32 {
    CONFIG.lock().is_ok_and(|cfg| cfg.is_some()) as i32
}

#[no_mangle]
pub extern "C" fn execute(ptr_size: u64) -> u64 {
    let result = match serde_json::from_slice::<sdk::ExecuteRequest>(&sdk::read_input(ptr_size)) {
        Ok(req) => dispatch(&req.tool_name, &req.args),
        Err(_) => sdk::err_result("invalid request"),
    };
    sdk::leaked_result(&serde_json::to_vec(&result).unwrap_or_default())
}

fn dispatch(tool: &str, args: &Args) -> sdk::ToolResult {
    match tool {
        "document_read" => match read(args) {
            Ok(body) => sdk::raw_result(body),
            Err(message) => sdk::err_result(message),
        },
        _ => sdk::err_result("unknown document tool"),
    }
}

fn pages(input: &str) -> Option<Vec<u32>> {
    if input.len() > 128 {
        return None;
    }
    let mut selected = Vec::new();
    for part in input.split(',') {
        let (from, to) = part.split_once('-').unwrap_or((part, part));
        let from = from.trim().parse::<u32>().ok()?;
        let to = to.trim().parse::<u32>().ok()?;
        if from <= selected.last().copied().unwrap_or(0)
            || to < from
            || to > 10_000
            || selected.len() + (to - from + 1) as usize > 10
        {
            return None;
        }
        selected.extend(from..=to);
    }
    Some(selected)
}

fn request_body(args: &Args) -> Result<String, &'static str> {
    if args
        .keys()
        .any(|key| !matches!(key.as_str(), "url" | "pages" | "max_chars"))
    {
        return Err("only url, pages and max_chars are accepted");
    }
    let url = sdk::arg_str(args, "url");
    if !url.starts_with("https://") || url.len() > 4096 {
        return Err("url must be a direct public https:// URL (max 4096 bytes)");
    }
    let pages = if args.contains_key("pages") {
        Some(
            pages(&sdk::arg_str(args, "pages"))
                .ok_or("pages must be ascending, e.g. 1,3-5 (1-10000; max 10 pages)")?,
        )
    } else {
        None
    };
    let max_chars = if args.contains_key("max_chars") {
        sdk::arg_int(args, "max_chars")
            .filter(|n| (1..=30_000).contains(n))
            .ok_or("max_chars must be an integer from 1 to 30000")?
    } else {
        12_000
    };
    Ok(json!({"url": url, "pages": pages, "max_chars": max_chars}).to_string())
}

fn read(args: &Args) -> Result<String, &'static str> {
    let body = request_body(args)?;
    let config = CONFIG.lock().map_err(|_| "configuration unavailable")?;
    let cfg = config.as_ref().ok_or("document reader not configured")?;
    // The host follows redirects and does not expose DNS/dial policy to guests.
    // Never use a tool argument as a host request target.
    let response = sdk::host_http_request(&sdk::HttpRequest {
        method: "POST".into(),
        url: format!("http://127.0.0.1:{}/v1/read", cfg.port),
        headers: HashMap::from([
            ("Authorization".into(), format!("Bearer {}", cfg.token)),
            ("Content-Type".into(), "application/json".into()),
        ]),
        body,
        ..Default::default()
    })
    .map_err(|_| "document reader unavailable")?;
    // Never reflect transport errors, upstream responses or parser diagnostics.
    match response.status {
        200 if response.body.len() <= 256 * 1024
            && !response.body.contains(&cfg.token)
            && serde_json::from_str::<Value>(&response.body).is_ok_and(|doc| {
                doc["content_trust"] == "UNTRUSTED_DOCUMENT_CONTENT" && doc["pages"].is_array()
            }) =>
        {
            Ok(response.body)
        }
        400 => {
            Err("invalid request: use a direct public HTTPS URL without credentials or fragments")
        }
        401 => Err("check document reader token"),
        413 => Err("document too large (10 MiB max)"),
        415 => Err("expected a PDF or nonempty UTF-8 plain text/Markdown document"),
        416 => Err("requested page outside the document"),
        422 => {
            Err("PDF extraction failed: invalid, encrypted, unsupported, parser limit exceeded or sandbox unavailable")
        }
        429 => Err("document reader busy"),
        502 => Err("document fetch blocked or failed (public HTTPS only, no redirects)"),
        504 => Err("document read timed out"),
        _ => Err("document reader unavailable or invalid response"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_selection() {
        assert_eq!(pages("2, 4-6"), Some(vec![2, 4, 5, 6]));
        assert!(pages("9991-10000").is_some());
        for invalid in [
            "",
            "0",
            "-1",
            "1,",
            "1,1",
            "4-2",
            "1-3,3",
            "1-11",
            "1-10,15",
            "1-4294967295",
        ] {
            assert_eq!(pages(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn fixed_destination_and_credentials() {
        let config = |port: &str, token: &str| {
            parse_config(
                json!({"reader_port":port,"reader_token":token})
                    .to_string()
                    .as_bytes(),
            )
        };
        let token = "a".repeat(64);
        assert!(config("12345", &token).is_some());
        for invalid in ["0", "443", "99999", "12345@bad.example", "12345/path"] {
            assert!(config(invalid, &token).is_none());
        }
        assert!(config("12345", "").is_none());
    }

    #[test]
    fn no_implicit_fallback_for_bad_arguments() {
        let mut args = HashMap::from([("url".into(), json!("https://docs.example/a"))]);
        for (key, bad) in [
            ("pages", json!(null)),
            ("headers", json!({})),
            ("max_chars", json!(0)),
            ("max_chars", json!(30001)),
            ("max_chars", json!(true)),
        ] {
            args.insert(key.into(), bad);
            assert!(request_body(&args).is_err());
            args.remove(key);
        }
        args.insert("max_chars".into(), json!("12"));
        assert_eq!(
            serde_json::from_str::<Value>(&request_body(&args).unwrap()).unwrap()["max_chars"],
            12
        );
    }
}
