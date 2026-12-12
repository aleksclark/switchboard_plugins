mod tools;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use switchboard_guest_sdk as sdk;

const PLUGIN_NAME: &str = "amazonshop";
static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

#[derive(Clone, Deserialize)]
struct Config {
    companion_port: String,
    companion_token: String,
}

fn config(bytes: &[u8]) -> Option<Config> {
    let cfg: Config = serde_json::from_slice(bytes).ok()?;
    let port = cfg.companion_port.parse::<u16>().ok()?;
    (port >= 1024
        && port.to_string() == cfg.companion_port
        && cfg.companion_token.len() == 64
        && cfg.companion_token.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(cfg)
}

#[no_mangle]
pub extern "C" fn name() -> u64 {
    sdk::leaked_string(PLUGIN_NAME)
}

#[no_mangle]
pub extern "C" fn metadata() -> u64 {
    sdk::leaked_metadata(&sdk::PluginMetadata {
        name: PLUGIN_NAME.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        abi_version: 1,
        description: "Personal read-only Amazon.com availability via an isolated local browser"
            .into(),
        author: "aleksclark".into(),
        homepage:
            "https://github.com/aleksclark/switchboard_plugins/tree/master/plugins/amazonshop"
                .into(),
        license: "MIT".into(),
        capabilities: vec!["http".into()],
        credential_keys: vec!["companion_port".into(), "companion_token".into()],
        plain_text_keys: vec!["companion_port".into()],
        optional_keys: vec![],
        placeholders: HashMap::from([
            ("companion_port".into(), "Local companion port".into()),
            (
                "companion_token".into(),
                "Local companion key (not an Amazon credential)".into(),
            ),
        ]),
    })
}

#[no_mangle]
pub extern "C" fn tools() -> u64 {
    sdk::leaked_result(&serde_json::to_vec(&tools::tool_definitions()).unwrap_or_default())
}

#[no_mangle]
pub extern "C" fn configure(ptr_size: u64) -> u64 {
    let Ok(mut active) = CONFIG.lock() else {
        return sdk::leaked_string("amazonshop: configuration unavailable");
    };
    *active = config(&sdk::read_input(ptr_size));
    if active.is_some() {
        0
    } else {
        sdk::leaked_string("amazonshop: expected companion_port and 64 hex digit companion_token")
    }
}

#[no_mangle]
pub extern "C" fn healthy() -> i32 {
    i32::from(CONFIG.lock().is_ok_and(|cfg| cfg.is_some()))
}

#[no_mangle]
pub extern "C" fn execute(ptr_size: u64) -> u64 {
    let result = match serde_json::from_slice(&sdk::read_input(ptr_size)) {
        Ok(request) => dispatch(request),
        Err(_) => sdk::err_result("amazonshop: invalid request"),
    };
    sdk::leaked_result(&serde_json::to_vec(&result).unwrap_or_default())
}

#[derive(Serialize)]
struct Product {
    asin: String,
    variant: BTreeMap<String, String>,
}

fn product(args: &HashMap<String, Value>) -> Option<Product> {
    let asin = sdk::arg_str(args, "asin");
    let raw = sdk::arg_str(args, "variant");
    if args.len() != 2
        || asin.len() != 10
        || !asin
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        || raw.len() > 1024
    {
        return None;
    }
    // A duplicate selection is ambiguous, even if a normal map parser would
    // silently keep the last value.
    let mut parser = serde_json::Deserializer::from_str(&raw);
    let variant = serde::Deserializer::deserialize_map(&mut parser, Selections).ok()?;
    parser.end().ok()?;
    if variant.len() > 8
        || variant.iter().any(|(k, v)| {
            k.len() > 40
                || !k.ends_with("_name")
                || k.len() <= 5
                || !k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                || v.trim().is_empty()
                || v.len() > 100
                || v.trim() != v
                || v.chars().any(char::is_control)
        })
    {
        return None;
    }
    Some(Product { asin, variant })
}

struct Selections;

impl<'de> serde::de::Visitor<'de> for Selections {
    type Value = BTreeMap<String, String>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("exact selections by variation ID")
    }

    fn visit_map<M: serde::de::MapAccess<'de>>(
        self,
        mut input: M,
    ) -> Result<Self::Value, M::Error> {
        let mut selections = BTreeMap::new();
        while let Some((key, value)) = input.next_entry()? {
            if selections.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("duplicate variation"));
            }
        }
        Ok(selections)
    }
}

fn dispatch(request: sdk::ExecuteRequest) -> sdk::ToolResult {
    if request.tool_name != tools::CHECK {
        return sdk::err_result("amazonshop: unknown tool");
    }
    let Some(item) = product(&request.args) else {
        return sdk::err_result("amazonshop: supply only an exact ASIN and variant JSON string");
    };
    let Some(cfg) = CONFIG.lock().ok().and_then(|active| active.clone()) else {
        return sdk::err_result("amazonshop: not configured");
    };
    let req = sdk::HttpRequest {
        method: "POST".into(),
        url: format!("http://127.0.0.1:{}/v1/availability", cfg.companion_port),
        headers: HashMap::from([
            (
                "Authorization".into(),
                format!("Bearer {}", cfg.companion_token),
            ),
            ("Content-Type".into(), "application/json".into()),
        ]),
        body: serde_json::to_string(&item).unwrap_or_default(),
        ..Default::default()
    };
    // Never reflect host diagnostics or an unrecognized response (including on HTTP 200).
    match sdk::host_http_request(&req) {
        Ok(resp) if resp.status == 200 => match observation(&resp.body, &item.asin) {
            Some(data) if !data.contains(&cfg.companion_token) => sdk::raw_result(data),
            _ => sdk::err_result("amazonshop: unknown availability; invalid companion reply"),
        },
        _ => sdk::err_result(
            "amazonshop: unknown availability; check local companion and configuration",
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    asin: String,
    observed_at: u64,
    status: String,
    stock: String,
    price: Option<String>,
    seller: Option<String>,
    delivery: Option<String>,
}

fn observation(body: &str, asin: &str) -> Option<String> {
    if body.len() > 1024 {
        return None;
    }
    let o: Observation = serde_json::from_str(body).ok()?;
    if o.asin != asin || o.observed_at == 0 {
        return None;
    }
    match (o.status.as_str(), o.stock.as_str()) {
        ("observed", "in_stock") => {
            let price = o.price.as_deref()?.strip_prefix('$')?;
            let (whole, cents) = price.split_once('.')?;
            let seller = o.seller.as_deref()?;
            let delivery = o.delivery.as_deref()?;
            if whole.is_empty()
                || whole.len() > 7
                || cents.len() != 2
                || !whole
                    .bytes()
                    .chain(cents.bytes())
                    .all(|b| b.is_ascii_digit())
                || seller.is_empty()
                || seller.len() > 64
                || !seller
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" &.'-".contains(&b))
                || delivery.is_empty()
                || delivery.len() > 48
                || !delivery
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ,-".contains(&b))
            {
                return None;
            }
        }
        ("observed", "out_of_stock") | ("unknown" | "action_required", "unknown")
            if o.price.is_none() && o.seller.is_none() && o.delivery.is_none() => {}
        _ => return None,
    }
    Some(
        json!({
            "asin": asin, "product_url": format!("https://www.amazon.com/dp/{asin}"),
            "observed_at": o.observed_at, "status": o.status, "stock": o.stock,
            "price": o.price, "seller": o.seller, "delivery": o.delivery,
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_port_and_strong_token_format() {
        for port in ["0", "80", "65536", "3000@remote", "3333/path", "03000"] {
            let input = json!({"companion_port":port,"companion_token":"a".repeat(64)});
            assert!(config(input.to_string().as_bytes()).is_none());
        }
        assert!(config(br#"{"companion_port":"4321","companion_token":"weak"}"#).is_none());
    }

    #[test]
    fn require_strict_product_and_no_extra_controls() {
        let mut args = HashMap::from([
            ("asin".into(), json!("B012345678")),
            ("variant".into(), json!("{}")),
        ]);
        assert!(product(&args).is_some());
        for invalid in [
            json!({}),
            json!("[]"),
            json!(r#"{"size_name":""}"#),
            json!(r#"{"size_name":"S","size_name":"M"}"#),
            json!("{}{}"),
            json!(r#"{"url":"x"}"#),
        ] {
            args.insert("variant".into(), invalid);
            assert!(product(&args).is_none());
        }
        args.insert("variant".into(), json!(r#"{"color_name":"Blue"}"#));
        args.insert("script".into(), json!("x"));
        assert!(product(&args).is_none());
        args.remove("script");
        args.insert("asin".into(), json!("B01234567/"));
        assert!(product(&args).is_none());
    }

    #[test]
    fn reject_wrong_product_and_private_or_contradictory_data() {
        let mut reply =
            json!({"asin":"B012345678","observed_at":1234,"status":"unknown","stock":"unknown"});
        assert!(observation(&reply.to_string(), "B012345678").is_some());
        assert!(observation(&reply.to_string(), "B012345670").is_none());
        for field in ["address", "seller", "price", "delivery"] {
            reply[field] = json!("private");
            assert!(observation(&reply.to_string(), "B012345678").is_none());
            reply.as_object_mut().unwrap().remove(field);
        }
    }
}
