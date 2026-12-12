use super::*;

const ALL: Value = Value::Null;

fn config(options: Value) -> Config {
    let mut creds = json!({"brave_api_key":"brave-fixture", "tavily_api_key":"tavily-fixture", "exa_api_key":"exa-fixture"});
    if let Some(extra) = options.as_object() {
        creds.as_object_mut().unwrap().extend(extra.clone());
    }
    Config::parse(creds.to_string().as_bytes()).unwrap()
}

fn response(status: i32, body: &str) -> Result<sdk::HttpResponse, String> {
    Ok(sdk::HttpResponse {
        status,
        body: body.into(),
        headers: HashMap::new(),
        body_base64: String::new(),
    })
}

fn run(
    config: Config,
    args: Value,
    send: impl FnMut(&sdk::HttpRequest) -> Result<sdk::HttpResponse, String>,
) -> Value {
    let result = search(&config, &serde_json::from_value(args).unwrap(), send);
    assert!(!result.data.contains("fixture"));
    let data: Value = serde_json::from_str(&result.data).unwrap();
    assert_eq!(result.is_error, data["status"] == "error");
    data
}

#[test]
fn default_brave_request_is_encoded_and_a_short_batch_stops_spending() {
    let data = run(config(ALL), json!({"query":" café + &?/# "}), |req| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.url, "https://api.search.brave.com/res/v1/web/search?q=caf%C3%A9%20%2B%20%26%3F%2F%23&count=5&text_decorations=false&result_filter=web");
        assert_eq!(req.headers["X-Subscription-Token"], "brave-fixture");
        assert!(req.body.is_empty());
        response(
            200,
            r#"{"web":{"results":[{"title":" Brave ","url":"https://example.org/","description":" First "}]}}"#,
        )
    });
    assert_eq!(data["status"], "ok");
    assert_eq!(
        data["attempts"],
        json!([{"source":"brave","status":"ok","added":1}])
    );
    assert_eq!(
        data["results"],
        json!([{"title":"Brave","url":"https://example.org/","snippet":"First","source":"brave"}])
    );
}

#[test]
fn skipped_brave_costs_nothing_and_tavily_uses_basic() {
    let data = run(
        config(json!({"brave_api_key":" ", "max_calls":"1"})),
        json!({"query":"test", "limit":"2"}),
        |req| {
            assert_eq!(req.method, "POST");
            assert_eq!(req.url, "https://api.tavily.com/search");
            assert_eq!(req.headers["Authorization"], "Bearer tavily-fixture");
            assert_eq!(
                serde_json::from_str::<Value>(&req.body).unwrap(),
                json!({
                    "query":"test", "max_results":2, "search_depth":"basic", "auto_parameters":false,
                    "include_answer":false, "include_raw_content":false
                })
            );
            response(
                200,
                r#"{"results":[{"url":"https://example.org","content":"Tavily snippet"}]}"#,
            )
        },
    );
    assert_eq!(data["results"][0]["snippet"], "Tavily snippet");
    assert_eq!(data["results"][0]["source"], "tavily");
}

#[test]
fn custom_order_and_call_cap_bound_empty_fallback() {
    let mut calls = 0;
    let data = run(
        config(json!({"provider_order":" EXA, brave, tavily", "max_calls":"2"})),
        json!({"query":"test"}),
        |req| {
            calls += 1;
            if calls == 1 {
                assert_eq!(req.method, "POST");
                assert_eq!(req.url, "https://api.exa.ai/search");
                assert_eq!(req.headers["x-api-key"], "exa-fixture");
                assert_eq!(
                    serde_json::from_str::<Value>(&req.body).unwrap(),
                    json!({
                        "query":"test", "numResults":5, "type":"fast", "contents":{"highlights":{"maxCharacters":500}}
                    })
                );
                response(200, r#"{"results":[]}"#)
            } else {
                assert!(req.url.starts_with("https://api.search.brave.com/"));
                response(200, r#"{"type":"search","query":{"original":"test"}}"#)
            }
        },
    );
    assert_eq!(calls, 2);
    assert_eq!(data["status"], "no_results");
    assert_eq!(data["results"], json!([]));
}

#[test]
fn min_results_counts_unique_hits_and_first_source_wins() {
    let mut responses = [
        r#"{"web":{"results":[{"url":"https://EXAMPLE.org:443/item/?utm_source=a#top"},{"url":"https://example.org/item"}]}}"#,
        r#"{"results":[{"url":"http://example.org/item?fbclid=b"}]}"#,
        r#"{"results":[{"url":"https://example.org/item?n=1","highlights":["Exa snippet"]},{"url":"https://extra.org"}]}"#,
    ].into_iter();
    let data = run(
        config(ALL),
        json!({"query":"test","limit":2,"min_results":"2"}),
        |_| response(200, responses.next().unwrap()),
    );
    assert_eq!(data["status"], "ok");
    assert_eq!(data["attempts"][1]["added"], 0);
    assert_eq!(data["results"].as_array().unwrap().len(), 2);
    assert_eq!(data["results"][0]["source"], "brave");
    assert_eq!(data["results"][1]["source"], "exa");
    assert_eq!(data["results"][1]["snippet"], "Exa snippet");
}

#[test]
fn failed_or_short_search_is_not_a_clean_miss() {
    for (code, body, outcome) in [
        (429, "tavily-fixture", "http_error"),
        (0, "timeout brave-fixture", "transport_error"),
        (200, "{", "invalid_response"),
        (
            200,
            r#"{"error":"exa-fixture","results":[]}"#,
            "invalid_response",
        ),
        (200, r#"{"unexpected":true}"#, "invalid_response"),
        (
            200,
            r#"{"results":[{"url":"javascript:void(0)"},{"url":"https://user@example.org"}]}"#,
            "invalid_response",
        ),
    ] {
        let data = run(
            config(json!({"provider_order":"tavily,exa"})),
            json!({"query":"test"}),
            |req| {
                if req.url.contains("tavily") {
                    response(code, body)
                } else {
                    response(200, r#"{"results":[]}"#)
                }
            },
        );
        assert_eq!(data["status"], "error");
        assert_eq!(data["attempts"][0]["status"], outcome);
        assert_eq!(data["attempts"][1]["status"], "empty");
    }
    let data = run(
        config(json!({"provider_order":"exa"})),
        json!({"query":"test", "min_results":2}),
        |_| response(200, r#"{"results":[{"url":"https://short.org"}]}"#),
    );
    assert_eq!(data["status"], "partial");
}

#[test]
fn recovery_and_reflected_keys_are_safe_and_visible_as_partial() {
    let data = run(config(ALL), json!({"query":"test"}), |req| {
        if req.method == "GET" {
            return Err("host failure: brave-fixture".into());
        }
        response(
            200,
            &json!({"results":[
                {"url":"https://example.org/?k=brave-fixture"},
                {"url":"https://example.org/2","title":"tavily-fixture"},
                {"url":"https://example.org/3","content":"exa-fixture"},
                {"url":"https://example.org/4","content":"é".repeat(800)}
            ]})
            .to_string(),
        )
    });
    assert_eq!(data["status"], "partial");
    assert_eq!(data["attempts"][0]["status"], "transport_error");
    assert_eq!(data["attempts"][1]["status"], "partial");
    assert_eq!(data["results"].as_array().unwrap().len(), 1);
    assert_eq!(data["results"][0]["snippet"], "é".repeat(500));
}

#[test]
fn invalid_configuration_and_arguments_fail_before_http() {
    for input in [
        json!({}),
        json!({"brave_api_key":"a\nb"}),
        json!({"brave_api_key":"x","provider_order":"exa"}),
        json!({"exa_api_key":"x","provider_order":"exa,EXA"}),
        json!({"provider_order":"brave-fixture"}),
        json!({"max_calls":"4","exa_api_key":"x"}),
    ] {
        assert!(!Config::parse(input.to_string().as_bytes())
            .err()
            .unwrap()
            .contains("fixture"));
    }
    for input in [
        json!({}),
        json!({"query":" "}),
        json!({"query":"x".repeat(401)}),
        json!({"query":"secret exa-fixture"}),
        json!({"query":"q","limit":0}),
        json!({"query":"q","limit":11}),
        json!({"query":"q","limit":true}),
        json!({"query":"q","min_results":6}),
    ] {
        let result = search(
            &config(ALL),
            &serde_json::from_value(input).unwrap(),
            |_| panic!("unexpected HTTP"),
        );
        assert!(result.is_error);
        assert!(!result.data.contains("fixture"));
    }
}
