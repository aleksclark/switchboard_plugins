mod browse;
mod client;
mod params;
mod tools;

#[cfg(test)]
mod tests;

use client::Client;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use switchboard_guest_sdk as sdk;

type Args = HashMap<String, Value>;
static CONFIG: Mutex<Option<Client>> = Mutex::new(None);

#[no_mangle]
pub extern "C" fn name() -> u64 {
    sdk::leaked_string("ebay")
}

#[no_mangle]
pub extern "C" fn metadata() -> u64 {
    sdk::leaked_metadata(&sdk::PluginMetadata {
        name: "ebay".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        abi_version: 1,
        description:
            "Read active eBay listings and asking prices via the Browse API. No sold prices.".into(),
        author: "aleksclark".into(),
        homepage: "https://github.com/aleksclark/switchboard_plugins".into(),
        license: "MIT".into(),
        capabilities: vec!["http".into()],
        credential_keys: vec![
            "client_id".into(),
            "client_secret".into(),
            "marketplace".into(),
        ],
        plain_text_keys: vec!["marketplace".into()],
        optional_keys: vec!["marketplace".into()],
        placeholders: HashMap::from([
            ("client_id".into(), "Production App ID (Client ID)".into()),
            (
                "client_secret".into(),
                "Production Cert ID (Client Secret)".into(),
            ),
            ("marketplace".into(), "EBAY_US".into()),
        ]),
    })
}

#[no_mangle]
pub extern "C" fn tools() -> u64 {
    sdk::leaked_result(&serde_json::to_vec(&tools::tool_definitions()).unwrap_or_default())
}

#[no_mangle]
pub extern "C" fn configure(ptr_size: u64) -> u64 {
    let Ok(mut config) = CONFIG.lock() else {
        return sdk::leaked_string("ebay: configuration unavailable");
    };
    // Never reuse the previous application's token after a failed reconfiguration.
    *config = None;
    match Client::configure(&sdk::read_input(ptr_size)) {
        Ok(client) => {
            *config = Some(client);
            0
        }
        Err(message) => sdk::leaked_string(message),
    }
}

#[no_mangle]
pub extern "C" fn healthy() -> i32 {
    // Health polling must not spend OAuth or Browse quota.
    i32::from(CONFIG.lock().is_ok_and(|config| config.is_some()))
}

#[no_mangle]
pub extern "C" fn execute(ptr_size: u64) -> u64 {
    let result = match serde_json::from_slice::<sdk::ExecuteRequest>(&sdk::read_input(ptr_size)) {
        Ok(req) => dispatch(&req.tool_name, &req.args),
        Err(_) => sdk::err_result("ebay: invalid request"),
    };
    sdk::leaked_result(&serde_json::to_vec(&result).unwrap_or_default())
}

fn dispatch(tool: &str, args: &Args) -> sdk::ToolResult {
    let Ok(mut config) = CONFIG.lock() else {
        return sdk::err_result("ebay: configuration unavailable");
    };
    let Some(client) = config.as_mut() else {
        return sdk::err_result("ebay: not configured");
    };
    let result = match tool {
        "ebay_search" => browse::search(client, args),
        "ebay_get_listing" => browse::get_listing(client, args),
        _ => return sdk::err_result("ebay: unknown tool"),
    };
    match result {
        Ok(data) => sdk::raw_result(data.to_string()),
        Err(message) => sdk::err_result(&message),
    }
}
