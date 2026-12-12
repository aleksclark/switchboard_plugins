use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::DateTime;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use switchboard_guest_sdk as sdk;

const OAUTH_URL: &str = "https://api.ebay.com/identity/v1/oauth2/token";
const BROWSE_URL: &str = "https://api.ebay.com/buy/browse/v1";

#[derive(Deserialize)]
struct Credentials {
    client_id: String,
    client_secret: String,
    #[serde(default)]
    marketplace: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
}

pub struct Client {
    credentials: Credentials,
    token: String,
    refresh_at: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Client {
    pub fn configure(input: &[u8]) -> Result<Self, &'static str> {
        let mut credentials: Credentials = serde_json::from_slice(input)
            .map_err(|_| "ebay: provide client_id and client_secret")?;
        credentials.client_id = credentials.client_id.trim().into();
        credentials.client_secret = credentials.client_secret.trim().into();
        if credentials.client_id.is_empty()
            || credentials.client_id.contains(':')
            || credentials.client_secret.is_empty()
        {
            return Err("ebay: provide client_id and client_secret");
        }
        credentials.marketplace = credentials.marketplace.trim().to_ascii_uppercase();
        if credentials.marketplace.is_empty() {
            credentials.marketplace = "EBAY_US".into();
        }
        crate::params::currency(&credentials.marketplace)?;
        Ok(Self {
            credentials,
            token: String::new(),
            refresh_at: 0,
        })
    }

    pub fn marketplace(&self) -> &str {
        &self.credentials.marketplace
    }

    fn basic(&self) -> String {
        STANDARD.encode(format!(
            "{}:{}",
            self.credentials.client_id, self.credentials.client_secret
        ))
    }

    fn authorize(&mut self) -> Result<(), String> {
        let started = now();
        if started < self.refresh_at {
            return Ok(());
        }
        let response = sdk::host_http_request(&sdk::HttpRequest {
            method: "POST".into(),
            url: OAUTH_URL.into(),
            headers: HashMap::from([
                ("Authorization".into(), format!("Basic {}", self.basic())),
                (
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                ),
            ]),
            body:
                "grant_type=client_credentials&scope=https%3A%2F%2Fapi.ebay.com%2Foauth%2Fapi_scope"
                    .into(),
            ..Default::default()
        })
        .map_err(|_| "ebay: OAuth transport error")?;
        check_status("OAuth", response.status)?;
        let token: Token =
            serde_json::from_str(&response.body).map_err(|_| "ebay: invalid OAuth response")?;
        if token.expires_in == 0
            || token.access_token.is_empty()
            || !token.access_token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("ebay: invalid OAuth token or lifetime".into());
        }
        self.token = token.access_token;
        self.refresh_at = started.saturating_add(token.expires_in.saturating_sub(60));
        Ok(())
    }

    pub fn get(&mut self, marketplace: &str, path: &str) -> Result<(Value, i64), String> {
        let mut retried = false;
        loop {
            self.authorize()?;
            let mut headers = HashMap::from([
                ("Authorization".into(), format!("Bearer {}", self.token)),
                ("X-EBAY-C-MARKETPLACE-ID".into(), marketplace.to_owned()),
            ]);
            // Multi-language marketplaces require a locale as well as the site ID.
            match marketplace {
                "EBAY_CA" => headers.insert("Accept-Language".into(), "en-CA".into()),
                "EBAY_BE" => headers.insert("Accept-Language".into(), "nl-BE".into()),
                _ => None,
            };
            let response = sdk::host_http_request(&sdk::HttpRequest {
                method: "GET".into(),
                url: format!("{BROWSE_URL}{path}"),
                headers,
                ..Default::default()
            })
            .map_err(|_| "ebay: Browse transport error")?;
            if response.status == 401 {
                self.refresh_at = 0;
                if !retried {
                    retried = true;
                    continue;
                }
            }
            check_status("Browse", response.status)?;
            let data: Value =
                serde_json::from_str(&response.body).map_err(|_| "ebay: invalid Browse JSON")?;
            if !data.is_object()
                || data.get("error").is_some()
                || data
                    .get("errors")
                    .is_some_and(|e| !e.as_array().is_some_and(Vec::is_empty))
            {
                return Err("ebay: Browse returned an error or invalid response".into());
            }
            // Check decoded strings, not JSON text: quotes and escapes can hide a secret.
            if contains_secret(
                &data,
                &[
                    &self.credentials.client_id,
                    &self.credentials.client_secret,
                    &self.basic(),
                    &self.token,
                ],
            ) {
                return Err("ebay: unsafe Browse response withheld".into());
            }
            // A WASI host may supply a synthetic clock. Prefer the API's HTTP Date.
            let server_time = response
                .headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case("date"))
                .and_then(|(_, value)| DateTime::parse_from_rfc2822(value).ok())
                .map_or_else(|| now() as i64, |date| date.timestamp());
            return Ok((data, server_time));
        }
    }
}

fn contains_secret(value: &Value, secrets: &[&str]) -> bool {
    match value {
        Value::String(text) => secrets.iter().any(|secret| text.contains(secret)),
        Value::Array(values) => values.iter().any(|v| contains_secret(v, secrets)),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, v)| secrets.contains(&key.as_str()) || contains_secret(v, secrets)),
        _ => false,
    }
}

// Neither host transport messages nor provider payloads are safe to echo.
fn check_status(api: &str, status: i32) -> Result<(), String> {
    let reason = match status {
        200..=299 => return Ok(()),
        0 => "transport failure",
        400 if api == "OAuth" => "check production application credentials",
        400 => "check search parameters or item ID",
        401 | 403 => "check production credentials and API access",
        404 => "listing not found or no longer available",
        429 => "rate limited; try again later",
        500..=599 => "service unavailable; try again later",
        _ => "request failed",
    };
    Err(format!("ebay: {api} HTTP {status}: {reason}"))
}
