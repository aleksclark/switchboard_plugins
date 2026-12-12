mod providers;
mod tools;

#[cfg(test)]
mod tests;

use providers::Provider;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use switchboard_guest_sdk as sdk;

const DEFAULT_ORDER: &str = "brave,tavily,exa";
static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

#[derive(Clone)]
struct Config {
    keys: HashMap<Provider, String>,
    order: Vec<Provider>,
}

impl Config {
    fn parse(input: &[u8]) -> Result<Self, &'static str> {
        let credentials: HashMap<String, String> =
            serde_json::from_slice(input).map_err(|_| "search: invalid credentials JSON")?;
        let get = |name: &str| credentials.get(name).map_or("", |s| s.trim());
        let mut keys = HashMap::new();
        for provider in Provider::ALL {
            let key = get(&format!("{}_api_key", provider.name()));
            if !key.is_empty() {
                if !key.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err("search: invalid API key format");
                }
                keys.insert(provider, key.to_owned());
            }
        }
        let order = match get("provider_order") {
            "" => DEFAULT_ORDER,
            value => value,
        };
        let mut providers = Vec::new();
        for name in order.split(',') {
            let provider = Provider::ALL
                .into_iter()
                .find(|p| p.name().eq_ignore_ascii_case(name.trim()))
                .ok_or("search: provider_order must list brave, tavily or exa")?;
            if providers.contains(&provider) {
                return Err("search: duplicate provider in provider_order");
            }
            providers.push(provider);
        }
        providers.retain(|p| keys.contains_key(p));
        if providers.is_empty() {
            return Err("search: configure at least one API key for a listed provider");
        }
        let max_calls = match get("max_calls") {
            "" => 3,
            value => value
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=3).contains(n))
                .ok_or("search: max_calls must be 1, 2 or 3")?,
        };
        providers.truncate(max_calls);
        Ok(Self {
            keys,
            order: providers,
        })
    }

    fn contains_key(&self, text: &str) -> bool {
        self.keys.values().any(|key| text.contains(key))
    }
}

#[no_mangle]
pub extern "C" fn name() -> u64 {
    sdk::leaked_string("search")
}

#[no_mangle]
pub extern "C" fn metadata() -> u64 {
    let fields = [
        "brave_api_key",
        "tavily_api_key",
        "exa_api_key",
        "provider_order",
        "max_calls",
    ]
    .map(String::from)
    .to_vec();
    sdk::leaked_metadata(&sdk::PluginMetadata {
        name: "search".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        abi_version: 1,
        description: "Sequential web search with Brave Search, Tavily and Exa. Configure at least one API key.".into(),
        author: "aleksclark".into(),
        homepage: "https://github.com/aleksclark/switchboard_plugins".into(),
        license: "MIT".into(),
        capabilities: vec!["http".into()],
        credential_keys: fields.clone(),
        optional_keys: fields,
        plain_text_keys: vec!["provider_order".into(), "max_calls".into()],
        placeholders: HashMap::from([
            ("brave_api_key".into(), "Brave Search API key".into()),
            ("tavily_api_key".into(), "Tavily API key".into()),
            ("exa_api_key".into(), "Exa API key".into()),
            ("provider_order".into(), DEFAULT_ORDER.into()),
            ("max_calls".into(), "3".into()),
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
        return sdk::leaked_string("search: configuration unavailable");
    };
    // Never retain a previous user's credentials on failed reconfiguration.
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
        Err(_) => sdk::err_result("search: invalid request"),
        Ok(req) => dispatch(req),
    };
    sdk::leaked_result(&serde_json::to_vec(&result).unwrap_or_default())
}

fn dispatch(req: sdk::ExecuteRequest) -> sdk::ToolResult {
    match req.tool_name.as_str() {
        "search_web" => {
            let Some(config) = CONFIG.lock().ok().and_then(|config| config.clone()) else {
                return sdk::err_result("search: configure at least one provider first");
            };
            search(&config, &req.args, sdk::host_http_request)
        }
        _ => sdk::err_result("search: unknown tool"),
    }
}

struct Results {
    hits: Vec<providers::Hit>,
    seen: HashSet<String>,
    limit: usize,
}

impl Results {
    fn merge(&mut self, provider: Provider, config: &Config, body: &str) -> &'static str {
        let Some(rows) = provider.rows(body) else {
            return "invalid_response";
        };
        if rows.is_empty() {
            return "empty";
        }
        let mut valid = 0;
        let mut invalid = false;
        for row in rows {
            let Some((identity, hit)) = provider.normalize(&row, config) else {
                invalid = true;
                continue;
            };
            valid += 1;
            if self.seen.insert(identity) {
                self.hits.push(hit);
                if self.hits.len() == self.limit {
                    break;
                }
            }
        }
        match (valid, invalid) {
            (0, _) => "invalid_response",
            (_, true) => "partial",
            _ => "ok",
        }
    }
}

fn search(
    config: &Config,
    args: &HashMap<String, Value>,
    mut send: impl FnMut(&sdk::HttpRequest) -> Result<sdk::HttpResponse, String>,
) -> sdk::ToolResult {
    let text = sdk::arg_str(args, "query");
    let query = text.trim();
    if query.is_empty()
        || query.chars().count() > 400
        || query.split_whitespace().count() > 50
        || config.contains_key(query)
    {
        return sdk::err_result(
            "search: supply a non-secret query of 1–400 characters and at most 50 words",
        );
    }
    let number = |name, default| {
        if args.contains_key(name) {
            sdk::arg_int(args, name)
        } else {
            Some(default)
        }
    };
    let Some(limit @ 1..=10) = number("limit", 5) else {
        return sdk::err_result("search: limit must be an integer from 1 to 10");
    };
    let Some(minimum) = number("min_results", 1).filter(|n| (1..=limit).contains(n)) else {
        return sdk::err_result("search: min_results must be an integer from 1 to limit");
    };

    let mut results = Results {
        hits: Vec::new(),
        seen: HashSet::new(),
        limit: limit as usize,
    };
    let mut attempts = Vec::new();
    let mut failed = false;
    for &provider in &config.order {
        let Some(key) = config.keys.get(&provider) else {
            continue;
        };
        // The synchronous ABI has no guest timeout field. Switchboard's HTTP
        // client enforces 30s per call. No retries, pagination or parallel calls.
        let request = provider.request(query, limit, key);
        let before = results.hits.len();
        let outcome = match send(&request) {
            Err(_) => "transport_error",
            Ok(resp) if resp.status == 0 => "transport_error",
            Ok(resp) if !(200..300).contains(&resp.status) => {
                failed = true;
                attempts.push(json!({"source":provider.name(), "status":"http_error", "http_status":resp.status, "added":0}));
                continue;
            }
            Ok(resp) => results.merge(provider, config, &resp.body),
        };
        failed |= !matches!(outcome, "ok" | "empty");
        attempts.push(
            json!({"source":provider.name(), "status":outcome, "added":results.hits.len()-before}),
        );
        if results.hits.len() >= minimum as usize {
            break;
        }
    }
    let status = match (results.hits.len(), failed) {
        (0, true) => "error",
        (0, false) => "no_results",
        (n, false) if n >= minimum as usize => "ok",
        _ => "partial",
    };
    let data = json!({"status":status, "results":results.hits, "attempts":attempts}).to_string();
    if status == "error" {
        sdk::err_result(&data)
    } else {
        sdk::raw_result(data)
    }
}
