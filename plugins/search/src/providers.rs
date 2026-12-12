use crate::Config;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use switchboard_guest_sdk::HttpRequest;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Provider {
    Brave,
    Tavily,
    Exa,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Brave, Self::Tavily, Self::Exa];

    pub fn name(self) -> &'static str {
        match self {
            Self::Brave => "brave",
            Self::Tavily => "tavily",
            Self::Exa => "exa",
        }
    }

    pub fn request(self, query: &str, limit: i64, key: &str) -> HttpRequest {
        let mut headers = HashMap::from([("Accept".into(), "application/json".into())]);
        let (url, body) = match self {
            Self::Brave => {
                headers.insert("X-Subscription-Token".into(), key.into());
                let q = encode(query);
                return HttpRequest {
                    method: "GET".into(),
                    url: format!("https://api.search.brave.com/res/v1/web/search?q={q}&count={limit}&text_decorations=false&result_filter=web"),
                    headers,
                    ..Default::default()
                };
            }
            Self::Tavily => {
                headers.insert("Authorization".into(), format!("Bearer {key}"));
                (
                    "https://api.tavily.com/search",
                    json!({
                        "query":query, "max_results":limit, "search_depth":"basic",
                        "auto_parameters":false, "include_answer":false, "include_raw_content":false
                    }),
                )
            }
            Self::Exa => {
                headers.insert("x-api-key".into(), key.into());
                (
                    "https://api.exa.ai/search",
                    json!({
                        "query":query, "numResults":limit, "type":"fast",
                        "contents":{"highlights":{"maxCharacters":500}}
                    }),
                )
            }
        };
        headers.insert("Content-Type".into(), "application/json".into());
        HttpRequest {
            method: "POST".into(),
            url: url.into(),
            headers,
            body: body.to_string(),
            ..Default::default()
        }
    }

    pub fn rows(self, body: &str) -> Option<Vec<Value>> {
        if body.len() > 1_048_576 {
            return None;
        }
        let mut root: Value = serde_json::from_str(body).ok()?;
        if !root["error"].is_null() || !root["errors"].is_null() {
            return None;
        }
        let path = match self {
            // Brave can omit the entire web section on a search with no matches.
            Self::Brave
                if root.get("web").is_none()
                    && root["type"] == "search"
                    && root["query"]["original"].is_string() =>
            {
                return Some(vec![])
            }
            Self::Brave => "/web/results",
            _ => "/results",
        };
        match root.pointer_mut(path)?.take() {
            Value::Array(rows) => Some(rows),
            _ => None,
        }
    }

    pub fn normalize(self, row: &Value, config: &Config) -> Option<(String, Hit)> {
        let url = row["url"].as_str()?.trim();
        let title = row["title"].as_str().unwrap_or("").trim();
        let snippet = match self {
            Self::Brave => row["description"].as_str(),
            Self::Tavily => row["content"].as_str(),
            Self::Exa => row["highlights"]
                .as_array()
                .and_then(|a| a.iter().find_map(Value::as_str))
                .or_else(|| row["text"].as_str()),
        }
        .unwrap_or("")
        .trim();
        // Provider responses are untrusted, including successful ones. Reject
        // reflected credentials before truncating or returning any field.
        if [url, title, snippet].iter().any(|s| config.contains_key(s)) {
            return None;
        }
        let identity = url_identity(url)?;
        let hit = Hit {
            url: url.into(),
            title: if title.is_empty() { url } else { title }
                .chars()
                .take(240)
                .collect(),
            snippet: snippet.chars().take(500).collect(),
            source: self.name(),
        };
        Some((identity, hit))
    }
}

#[derive(Serialize)]
pub(super) struct Hit {
    url: String,
    title: String,
    snippet: String,
    source: &'static str,
}

// Comparison only: preserve the first provider's actual URL and ranking.
fn url_identity(url: &str) -> Option<String> {
    if url.len() > 2048
        || url.contains(['\\', '"', '<', '>'])
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => return None,
    };
    let rest = rest.split('#').next()?;
    let (base, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = base.split_once('/').unwrap_or((base, ""));
    let host = authority.strip_suffix(default_port).unwrap_or(authority);
    let domain = if let Some((domain, port)) = host.split_once(':') {
        port.parse::<u16>().ok()?;
        domain
    } else {
        host
    };
    if domain.trim_matches('.').is_empty()
        || !domain
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '.'))
    {
        return None;
    }
    let query = query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
            !key.starts_with("utm_") && !matches!(key.as_str(), "gclid" | "fbclid")
        })
        .collect::<Vec<_>>()
        .join("&");
    Some(format!(
        "{}/{}?{query}",
        host.to_ascii_lowercase(),
        path.trim_end_matches('/')
    ))
}

fn encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            encoded.push(b as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[(b >> 4) as usize] as char);
            encoded.push(HEX[(b & 15) as usize] as char);
        }
    }
    encoded
}
