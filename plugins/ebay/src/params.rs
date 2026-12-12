use crate::Args;
use serde_json::Value;
use switchboard_guest_sdk as sdk;

pub fn currency(marketplace: &str) -> Result<&'static str, &'static str> {
    match marketplace {
        "EBAY_US" => Ok("USD"),
        "EBAY_GB" => Ok("GBP"),
        "EBAY_AU" => Ok("AUD"),
        "EBAY_CA" => Ok("CAD"),
        "EBAY_CH" => Ok("CHF"),
        "EBAY_PL" => Ok("PLN"),
        "EBAY_HK" => Ok("HKD"),
        "EBAY_MY" => Ok("MYR"),
        "EBAY_PH" => Ok("PHP"),
        "EBAY_SG" => Ok("SGD"),
        "EBAY_AT" | "EBAY_BE" | "EBAY_DE" | "EBAY_ES" | "EBAY_FR" | "EBAY_IE" | "EBAY_IT"
        | "EBAY_NL" => Ok("EUR"),
        _ => Err("ebay: unsupported marketplace; use an eBay marketplace ID such as EBAY_US"),
    }
}

fn require_arg(args: &Args, key: &str) -> Result<String, String> {
    let value = sdk::arg_str(args, key).trim().to_owned();
    if value.is_empty() {
        return Err(format!("ebay: {key} must be a nonempty string"));
    }
    Ok(value)
}

pub fn marketplace(args: &Args, default: &str) -> Result<String, String> {
    if !args.contains_key("marketplace") {
        return Ok(default.to_owned());
    }
    let site = require_arg(args, "marketplace")?.to_ascii_uppercase();
    currency(&site)?;
    Ok(site)
}

fn encode(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn item_id(args: &Args) -> Result<String, String> {
    let id = require_arg(args, "item_id")?;
    let mut parts = id.split('|');
    if parts.next() != Some("v1")
        || !parts.next().is_some_and(digits)
        || !parts.next().is_some_and(digits)
        || parts.next().is_some()
    {
        return Err(
            "ebay: item_id must be the Browse itemId from ebay_search (v1|listing|variation)"
                .into(),
        );
    }
    Ok(id)
}

// Parse to hundredths for exact bound comparison. Only decimal literals can
// reach the filter grammar, not user-provided delimiters or exponents.
fn price(args: &Args, key: &str) -> Result<Option<u64>, String> {
    let Some(value) = args.get(key) else {
        return Ok(None);
    };
    let text = match value {
        Value::Number(n) => n.to_string(),
        _ => require_arg(args, key)?,
    };
    let invalid =
        || format!("ebay: {key} must be a nonnegative decimal with at most two fractional digits");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, "0"));
    if !digits(whole) || !digits(fraction) || fraction.len() > 2 {
        return Err(invalid());
    }
    format!("{whole}{fraction:0<2}")
        .parse()
        .map(Some)
        .map_err(|_| invalid())
}

fn bound(value: Option<u64>) -> String {
    value
        .map(|v| format!("{}.{:02}", v / 100, v % 100))
        .unwrap_or_default()
}

fn filters(args: &Args, site: &str) -> Result<String, String> {
    let mut filters = Vec::new();
    if args.contains_key("condition") {
        let condition = require_arg(args, "condition")?.to_ascii_uppercase();
        filters.push(match condition.as_str() {
            "NEW" | "USED" | "UNSPECIFIED" => format!("conditions:{{{condition}}}"),
            id if digits(id) && id.len() <= 5 => format!("conditionIds:{{{id}}}"),
            _ => return Err(
                "ebay: condition must be NEW, USED, UNSPECIFIED or a numeric condition ID string"
                    .into(),
            ),
        });
    }
    let min = price(args, "min_price")?;
    let max = price(args, "max_price")?;
    if min.zip(max).is_some_and(|(a, b)| a > b) {
        return Err("ebay: min_price exceeds max_price".into());
    }
    if min.is_some() || max.is_some() {
        let code = if args.contains_key("currency") {
            require_arg(args, "currency")?.to_ascii_uppercase()
        } else {
            currency(site)?.into()
        };
        if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err("ebay: currency must be a three-letter ISO currency code".into());
        }
        filters.push(format!(
            "price:[{}..{}],priceCurrency:{code}",
            bound(min),
            bound(max)
        ));
    } else if args.contains_key("currency") {
        return Err("ebay: currency requires min_price or max_price".into());
    }
    Ok(filters.join(","))
}

pub struct Search {
    pub path: String,
    pub limit: i64,
    pub offset: i64,
}

pub fn search(args: &Args, site: &str) -> Result<Search, String> {
    let query = require_arg(args, "query")?;
    if query.chars().count() > 100 {
        return Err("ebay: query exceeds 100 characters".into());
    }
    let integer = |key, default| {
        if args.contains_key(key) {
            sdk::arg_int(args, key).ok_or_else(|| format!("ebay: {key} must be an integer"))
        } else {
            Ok(default)
        }
    };
    let limit = integer("limit", 10)?;
    let offset = integer("offset", 0)?;
    if !(1..=200).contains(&limit) || !(0..10000).contains(&offset) || offset % limit != 0 {
        return Err("ebay: limit must be 1..200 and offset a multiple of limit in 0..9999".into());
    }
    let mut path = format!(
        "/item_summary/search?q={}&limit={limit}&offset={offset}",
        encode(&query)
    );
    let filter = filters(args, site)?;
    if !filter.is_empty() {
        path.push_str("&filter=");
        path.push_str(&encode(&filter));
    }
    Ok(Search {
        path,
        limit,
        offset,
    })
}

pub fn item_path(id: &str) -> String {
    format!("/item/{}", encode(id))
}
