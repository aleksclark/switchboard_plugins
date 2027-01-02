use super::*;
use std::cell::RefCell;

const KEY: &str = "fixture-key-123";

fn config() -> Config {
    Config::parse(
        json!({"base_url": "https://berea.example.test/", "api_key": KEY})
            .to_string()
            .as_bytes(),
    )
    .unwrap()
}

fn response(status: i32, body: &str) -> Result<sdk::HttpResponse, String> {
    Ok(sdk::HttpResponse {
        status,
        headers: HashMap::new(),
        body: body.into(),
        body_base64: String::new(),
    })
}

fn sse(message: Value) -> String {
    format!("event: message\ndata: {message}\n\n")
}

fn args(value: Value) -> HashMap<String, Value> {
    serde_json::from_value(value).unwrap()
}

/// Run one call and return the output plus the JSON-RPC body that was sent.
fn run(tool: &str, input: Value, reply: Result<sdk::HttpResponse, String>) -> (Output, Value) {
    let sent = RefCell::new(Value::Null);
    let output = call(&config(), tool, args(input), |req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.url, "https://berea.example.test/mcp");
        assert_eq!(req.headers["Authorization"], format!("Bearer {KEY}"));
        assert_eq!(req.headers["MCP-Protocol-Version"], PROTOCOL_VERSION);
        assert!(req.headers["Accept"].contains("text/event-stream"));
        assert!(!req.url.contains(KEY) && !req.body.contains(KEY));
        *sent.borrow_mut() = serde_json::from_str(&req.body).unwrap();
        reply
    });
    assert!(!output.data.contains(KEY), "key leaked: {}", output.data);
    (output, sent.into_inner())
}

#[test]
fn catalog_exposes_every_operation_with_prefixed_names() {
    let defs = catalog::tool_definitions();
    assert_eq!(defs.len(), catalog::tools().len());
    assert!(defs.len() >= 36, "catalog.json failed to load");
    for def in &defs {
        assert!(def.name.starts_with("berea_"), "{}", def.name);
        assert!(def.name.len() <= 64);
        assert!(!def.description.is_empty());
        for req in &def.required {
            assert!(
                def.parameters.contains_key(req),
                "{} requires undeclared {req}",
                def.name
            );
        }
    }
    // Embedded original bytes still bypass Switchboard.
    for excluded in ["read_original", "export_original"] {
        let name = format!("berea_{excluded}");
        assert!(defs.iter().all(|d| d.name != name), "{name} exposed");
        assert!(catalog::find(&name).is_none(), "{name} callable");
    }
    for d in &defs {
        assert!(
            !d.description.contains("read_original") && !d.description.contains("export_original"),
            "{} points at an excluded operation",
            d.name
        );
    }
    let download = defs
        .iter()
        .find(|d| d.name == "berea_create_download_url")
        .unwrap();
    assert_eq!(download.required, ["revision_id", "digest", "rendition"]);
    assert!(download.parameters["rendition"].contains("exact-original"));
    assert!(download.parameters["digest"].contains("original_digest"));
    assert!(download.description.contains("one-hour signed bearer URL"));
    assert!(download.description.contains("Switchboard history"));
    assert!(download.description.ends_with("[read-only]"));
    for added in [
        "berea_list_web_domains",
        "berea_get_web_domain",
        "berea_create_web_domain",
        "berea_update_web_domain",
        "berea_delete_web_domain",
    ] {
        assert!(catalog::find(added).is_some(), "{added} missing");
    }
    let delete = defs
        .iter()
        .find(|d| d.name == "berea_delete_web_domain")
        .unwrap();
    assert!(delete.description.ends_with("[write, destructive]"));
    let create = defs
        .iter()
        .find(|d| d.name == "berea_create_web_domain")
        .unwrap();
    let rules = &create.parameters["rules"];
    assert!(
        rules.contains("kind: html|pdf|image|supplement|xml"),
        "{rules}"
    );
    assert!(rules.contains("query?: boolean") && rules.contains("endpoint?: boolean"));
    assert!(
        rules.contains("xml_profile?: jats-inert-v1|jats-inert-v2"),
        "{rules}"
    );
    let assets = &create.parameters["asset_rules"];
    assert!(assets.starts_with("JSON array"), "{assets}");
    assert!(assets.contains("kind: image|supplement") && assets.contains("via: link|redirect|any"));
    assert!(assets.contains("query?: boolean") && assets.contains("endpoint?: boolean"));
    let update = defs
        .iter()
        .find(|d| d.name == "berea_update_web_domain")
        .unwrap();
    assert!(update.parameters.contains_key("asset_rules"));
    assert!(update.parameters["rules"].contains("xml_profile?: jats-inert-v1|jats-inert-v2"));
    assert!(!update.parameters["asset_rules"].contains("xml_profile"));
    let submit = defs
        .iter()
        .find(|d| d.name == "berea_submit_import")
        .unwrap();
    assert!(submit.parameters["xml_profile"].contains("jats-inert-v1|jats-inert-v2"));
    assert!(!submit.required.iter().any(|name| name == "xml_profile"));
    assert_eq!(update.required, ["domain", "expected_version"]);
    let quota = defs
        .iter()
        .find(|d| d.name == "berea_set_acquisition_quota")
        .unwrap();
    assert!(quota.description.ends_with("[write]"));
    for param in ["provider", "bucket", "limit", "expected_limit"] {
        assert!(quota.parameters.contains_key(param), "{param}");
    }
    let providers = defs
        .iter()
        .find(|d| d.name == "berea_list_providers")
        .unwrap();
    assert!(providers.description.contains("quotas"));
    for name in ["berea_submit_import", "berea_inspect_web"] {
        let def = defs.iter().find(|d| d.name == name).unwrap();
        assert!(
            def.description.contains("must not contain a query string")
                && def.description.ends_with("[write]"),
            "{name}: {}",
            def.description
        );
    }
    let discover = defs.iter().find(|d| d.name == "berea_discover").unwrap();
    assert!(discover.description.starts_with("Start here"));
    assert!(discover.description.ends_with("[read-only]"));
    let annotate = defs.iter().find(|d| d.name == "berea_annotate").unwrap();
    assert!(annotate.description.ends_with("[write]"));
    assert!(annotate.parameters["selector"].starts_with("JSON object"));
    assert!(annotate.parameters["selector"].contains("spine: integer"));
    assert!(annotate.parameters["selector"].contains("quote?: string"));
    let discover_kind = &discover.parameters["kind"];
    assert!(discover_kind.contains("one of:") && discover_kind.contains("text"));
    assert!(discover.parameters["form"].contains("supplement"));
    let evidence = defs
        .iter()
        .find(|d| d.name == "berea_search_evidence")
        .unwrap();
    assert!(evidence.parameters["kind"].contains("supplement"));
    assert!(evidence.parameters["kind"].contains("xml"));
    assert!(evidence.parameters["document_identifier"].contains("{scheme: doi, value: string}"));
    assert!(evidence.parameters["identifier"].contains("printed node"));
    let inspect = defs
        .iter()
        .find(|d| d.name == "berea_inspect_evidence")
        .unwrap();
    assert!(inspect.description.contains("blocked_assets"));
    assert!(inspect.description.contains("scope=document"));
}

#[test]
fn tool_list_fits_switchboard_response_limit() {
    // Switchboard returns definitions through search; keep the whole list
    // inside its 50 KB tool response limit, like every tool result.
    let defs = catalog::tool_definitions();
    let total = serde_json::to_string(&defs).unwrap().len();
    assert!(total < 50 * 1024, "tool definitions are {total} bytes");
    for def in &defs {
        let size = serde_json::to_string(def).unwrap().len();
        assert!(size < 8 * 1024, "{} definition is {size} bytes", def.name);
    }
}

#[test]
fn config_validation() {
    let cases = [
        (
            json!({"base_url": "https://b.test", "api_key": "k"}),
            Ok("https://b.test/mcp"),
        ),
        (
            json!({"base_url": "http://127.0.0.1:8780/mcp/", "api_key": "k"}),
            Ok("http://127.0.0.1:8780/mcp"),
        ),
        (
            json!({"base_url": " https://b.test/ ", "api_key": " k "}),
            Ok("https://b.test/mcp"),
        ),
        (
            json!({"base_url": "https://b.test"}),
            Err("api_key is required"),
        ),
        (
            json!({"base_url": "https://b.test", "api_key": "a b"}),
            Err("printable"),
        ),
        (json!({"api_key": "k"}), Err("base_url is required")),
        (
            json!({"base_url": "ftp://b.test", "api_key": "k"}),
            Err("must start with"),
        ),
        (
            json!({"base_url": "https://u:p@b.test", "api_key": "k"}),
            Err("plain origin"),
        ),
        (
            json!({"base_url": "https://b.test/?key=x", "api_key": "k"}),
            Err("plain origin"),
        ),
    ];
    for (input, want) in cases {
        let got = Config::parse(input.to_string().as_bytes()).map(|c| c.endpoint);
        match want {
            Ok(endpoint) => assert_eq!(got.as_deref(), Ok(endpoint), "{input}"),
            Err(fragment) => {
                let err = got.err().unwrap_or_else(|| panic!("{input} should fail"));
                assert!(err.contains(fragment), "{input}: {err}");
            }
        }
    }
}

#[test]
fn forwards_tools_call_and_returns_structured_content() {
    let structured = json!({"items": [{"revision_id": "rev-1", "title": "Nile"}], "total": 1});
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [{"type": "text", "text": structured.to_string()}],
        "structuredContent": structured,
    }}));
    let (out, sent) = run(
        "berea_discover",
        json!({"query": "nile", "limit": "5"}),
        response(200, &reply),
    );
    assert!(!out.is_error);
    assert_eq!(
        serde_json::from_str::<Value>(&out.data).unwrap(),
        structured
    );
    assert_eq!(sent["method"], "tools/call");
    assert_eq!(sent["params"]["name"], "discover");
    assert_eq!(
        sent["params"]["arguments"],
        json!({"query": "nile", "limit": 5})
    );
}

#[test]
fn coerces_string_arguments_to_schema_types() {
    let reply = || {
        response(
            200,
            &json!({"jsonrpc": "2.0", "id": 1, "result": {"content": []}}).to_string(),
        )
    };
    let cases = [
        (
            "berea_annotate",
            json!({"revision_id": "r", "body": "n", "selector": "{\"spine\": \"3\", \"quote\": \"q\"}"}),
            json!({"revision_id": "r", "body": "n", "selector": {"spine": 3, "quote": "q"}}),
        ),
        (
            "berea_list_reconciliation",
            json!({"missing_only": "TRUE", "limit": 2, "scope": null}),
            json!({"missing_only": true, "limit": 2}),
        ),
        (
            "berea_submit_import",
            json!({"mode": "reference", "urls": "https://example.org/a"}),
            json!({"mode": "reference", "urls": ["https://example.org/a"]}),
        ),
        (
            "berea_submit_import",
            json!({"mode": "ingest", "link_positions": "[1, \"2\"]", "include_figures": "false"}),
            json!({"mode": "ingest", "link_positions": [1, 2], "include_figures": false}),
        ),
        (
            "berea_create_web_domain",
            json!({"hosts": "www.example.gov", "rate_limit": "10", "rules": "[{\"url\": \"https://www.example.gov/a/\", \"kind\": \"pdf\", \"prefix\": \"true\"}]"}),
            json!({"hosts": ["www.example.gov"], "rate_limit": 10, "rules": [{"url": "https://www.example.gov/a/", "kind": "pdf", "prefix": true}]}),
        ),
        (
            "berea_create_web_domain",
            json!({
                "hosts": ["www.example.gov"],
                "rules": "[{\"url\": \"https://www.example.gov/data/\", \"kind\": \"supplement\", \"prefix\": \"true\", \"query\": \"true\", \"endpoint\": \"TRUE\"}]",
                "asset_rules": [{"url": "https://cdn.example.net/files/", "kind": "supplement", "via": "link", "prefix": "true", "query": "false"}],
            }),
            json!({
                "hosts": ["www.example.gov"],
                "rules": [{"url": "https://www.example.gov/data/", "kind": "supplement", "prefix": true, "query": true, "endpoint": true}],
                "asset_rules": [{"url": "https://cdn.example.net/files/", "kind": "supplement", "via": "link", "prefix": true, "query": false}],
            }),
        ),
        (
            "berea_update_web_domain",
            json!({"domain":"example.org", "expected_version":"3", "rules": r#"[{"url":"https://reports.example.org/render","kind":"xml","endpoint":"true","xml_profile":"jats-inert-v1"}]"#}),
            json!({"domain":"example.org", "expected_version":3, "rules": [{"url":"https://reports.example.org/render","kind":"xml","endpoint":true,"xml_profile":"jats-inert-v1"}]}),
        ),
        (
            "berea_update_web_domain",
            json!({"domain": "example.gov", "expected_version": "4", "asset_rules": "[]"}),
            json!({"domain": "example.gov", "expected_version": 4, "asset_rules": []}),
        ),
        (
            "berea_set_acquisition_quota",
            json!({"provider": "web", "bucket": "web:example.gov", "limit": "5", "expected_limit": "10"}),
            json!({"provider": "web", "bucket": "web:example.gov", "limit": 5, "expected_limit": 10}),
        ),
        (
            "berea_discover",
            json!({"query": "enrollment", "form": "supplement", "limit": "3"}),
            json!({"query": "enrollment", "form": "supplement", "limit": 3}),
        ),
        (
            "berea_search_evidence",
            json!({"document_identifier": r#"{"scheme":"doi","value":"10.9999/report.1"}"#, "kind":"xml", "identifier":"01"}),
            json!({"document_identifier": {"scheme":"doi","value":"10.9999/report.1"}, "kind":"xml", "identifier":"01"}),
        ),
        (
            "berea_search_evidence",
            json!({"query": "enrollment", "kind": "supplement"}),
            json!({"query": "enrollment", "kind": "supplement"}),
        ),
        (
            "berea_submit_import",
            json!({"mode": "ingest", "directory_revision_id": "rev_dir", "link_positions": "4"}),
            json!({"mode": "ingest", "directory_revision_id": "rev_dir", "link_positions": [4]}),
        ),
        (
            "berea_submit_import",
            json!({"mode": "reference", "urls": "https://www.example.gov/data/report.csv#query-sha256=ab"}),
            json!({"mode": "reference", "urls": ["https://www.example.gov/data/report.csv#query-sha256=ab"]}),
        ),
        (
            "berea_preview",
            json!({"revision_id": "r", "region": {"x": "0.5", "y": 0, "width": "0.25", "height": 1}}),
            json!({"revision_id": "r", "region": {"x": 0.5, "y": 0, "width": 0.25, "height": 1}}),
        ),
    ];
    for (tool, input, want) in cases {
        let (out, sent) = run(tool, input, reply());
        assert!(!out.is_error, "{tool}: {}", out.data);
        assert_eq!(sent["params"]["arguments"], want, "{tool}");
    }
}

#[test]
fn jats_submit_never_infers_a_profile_or_rewrites_the_returned_identity() {
    for (reader, profile) in [
        ("strict", None),
        ("v1", Some("jats-inert-v1")),
        ("v2", Some("jats-inert-v2")),
    ] {
        let mut input = json!({"mode":"ingest", "provider_id":"web", "target_id":"strict-target", "request_id":reader});
        let mut job =
            json!({"job_id":format!("job-{reader}"), "source_id":"strict-target", "kind":"xml"});
        if let Some(profile) = profile {
            input["xml_profile"] = json!(profile);
            job["source_id"] = json!(format!("source-{reader}"));
            job["xml_profile"] = json!(profile);
        }
        let data = json!({"items":[job]});
        let reply = sse(json!({"jsonrpc":"2.0", "id":1, "result":{"structuredContent":data}}));
        let (out, sent) = run("berea_submit_import", input.clone(), response(200, &reply));
        assert_eq!(sent["params"]["arguments"], input);
        assert!(!out.is_error);
        assert_eq!(serde_json::from_str::<Value>(&out.data).unwrap(), data);
    }
}

#[test]
fn rejects_uncoercible_arguments_without_a_request() {
    let cases = [
        (
            "berea_discover",
            json!({"limit": "many"}),
            "argument limit: expected an integer",
        ),
        (
            "berea_annotate",
            json!({"selector": "not json"}),
            "argument selector: expected a JSON object",
        ),
        (
            "berea_search_evidence",
            json!({"document_identifier": "10.9999/report.1"}),
            "argument document_identifier: expected a JSON object",
        ),
        (
            "berea_list_reconciliation",
            json!({"missing_only": "maybe"}),
            "expected true or false",
        ),
        (
            "berea_submit_import",
            json!({"provider_id":"web", "mode":"ingest", "target_id":"target", "xml_profile":null}),
            "xml_profile: expected a profile or omission",
        ),
        (
            "berea_update_web_domain",
            json!({"rules":r#"[{"kind":"xml","xml_profile":null}]"#}),
            "xml_profile: expected a profile or omission",
        ),
        (
            "berea_submit_import",
            json!({"mode": "reference", "urls": "https://www.example.gov/file?token=secret-q"}),
            "argument urls: query-bearing addresses are not accepted",
        ),
        (
            "berea_submit_import",
            json!({"mode": "ingest", "urls": ["https://www.example.gov/a.csv", "https://www.example.gov/b?x=secret-q"]}),
            "native /mcp",
        ),
        (
            "berea_inspect_web",
            json!({"url": "https://www.example.gov/list?page=secret-q"}),
            "argument url: query-bearing addresses are not accepted",
        ),
        (
            "berea_read_original",
            json!({"revision_id": "rev_x"}),
            "unknown tool berea_read_original",
        ),
        (
            "berea_export_original",
            json!({"revision_id": "rev_x"}),
            "unknown tool berea_export_original",
        ),
        ("berea_nope", json!({}), "unknown tool berea_nope"),
        ("discover", json!({}), "unknown tool discover"),
    ];
    for (tool, input, want) in cases {
        let out = call(&config(), tool, args(input), |_| {
            panic!("{tool} sent a request")
        });
        assert!(
            out.is_error && out.data.contains(want),
            "{tool}: {}",
            out.data
        );
        assert!(
            !out.data.contains("secret-q"),
            "address echoed: {}",
            out.data
        );
    }
}

#[test]
fn download_returns_the_structured_manifest_and_preserves_stale_pin_errors() {
    let input = json!({
        "revision_id": format!("rev_{}", "a".repeat(64)),
        "digest": format!("sha256:{}", "b".repeat(64)),
        "rendition": "exact-original",
    });
    let manifest = json!({
        "revision_id": input["revision_id"], "digest": input["digest"],
        "rendition": "exact-original", "content_type": "application/pdf",
        "url": "https://berea.example.test/fixture?expires=1&signature=synthetic",
        "ttl_seconds": 3600, "bytes": 12345, "sha256": "b".repeat(64),
    });
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [{"type":"text", "text":"human-readable instructions"}],
        "structuredContent": manifest,
    }}));
    let (out, sent) = run(
        "berea_create_download_url",
        input.clone(),
        response(200, &reply),
    );
    assert_eq!(sent["params"]["name"], "create_download_url");
    assert_eq!(sent["params"]["arguments"], input);
    assert!(!out.is_error && out.media.is_empty());
    assert_eq!(serde_json::from_str::<Value>(&out.data).unwrap(), manifest);

    let stale = json!({"error":{"code":"revision_changed"}});
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "isError": true, "content": [{"type":"text", "text":stale.to_string()}],
    }}));
    let (out, _) = run("berea_create_download_url", input, response(200, &reply));
    assert!(out.is_error && out.data.contains("revision_changed"));
}

#[test]
fn forwards_provider_capabilities_and_quotas_unchanged() {
    // Shape of Berea 57a13f4's list_providers web provider (local synthetic run).
    let structured = json!({"items": [{
        "id": "web", "enabled": true, "ready": true, "state": "ready",
        "kinds": ["html", "image", "supplement"],
        "configuration": {
            "approval": "registry",
            "query_identities": {"supported": true, "version": "berea-web-query/1", "requires_rule": "query",
                "identity": "source_id", "raw_query_public": false},
            "endpoint_kinds": {"supported": true, "requires_rule": "endpoint"},
            "supplements": {"supported": true, "kind": "supplement", "max_bytes": 25165824, "parsed": false,
                "executable": false, "export": "export_original"},
            "asset_hosts": {"supported": true, "kinds": ["image", "supplement"], "via": ["link", "redirect", "any"],
                "max_rules": 16, "max_redirects": 3},
        },
        "quotas": {"web:example.gov": {"maximum": 60, "limit": 10, "remaining": 9},
                   "web:example.net": {"maximum": 60, "limit": 60, "remaining": 60}},
        "actions": [{"id": "configure_quota", "operation": "set_acquisition_quota", "surfaces": ["http", "mcp"],
                     "enabled": true, "writes": true}],
    }], "total": 1});
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [{"type": "text", "text": structured.to_string()}],
        "structuredContent": structured,
    }}));
    let (out, sent) = run(
        "berea_list_providers",
        json!({"limit": "5"}),
        response(200, &reply),
    );
    assert!(!out.is_error);
    assert_eq!(
        sent["params"],
        json!({"name": "list_providers", "arguments": {"limit": 5}})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&out.data).unwrap(),
        structured
    );

    let change =
        json!({"provider": "web", "bucket": "web:example.gov", "limit": 5, "expected_limit": 10});
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [{"type": "text", "text": change.to_string()}],
        "structuredContent": change,
    }}));
    let (out, sent) = run(
        "berea_set_acquisition_quota",
        json!({"provider": "web", "bucket": "web:example.gov", "limit": "5", "expected_limit": 10}),
        response(200, &reply),
    );
    assert!(!out.is_error);
    assert_eq!(sent["params"]["arguments"], change);
    assert_eq!(serde_json::from_str::<Value>(&out.data).unwrap(), change);

    let stale =
        json!({"error": {"code": "revision_changed", "message": "The quota limit changed."}});
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "isError": true,
        "content": [{"type": "text", "text": stale.to_string()}],
        "structuredContent": stale,
    }}));
    let (out, _) = run(
        "berea_set_acquisition_quota",
        json!({"provider": "web", "bucket": "web:example.gov", "limit": 5, "expected_limit": 60}),
        response(200, &reply),
    );
    assert!(
        out.is_error && out.data.contains("revision_changed"),
        "{}",
        out.data
    );
}

#[test]
fn maps_failures_to_tool_errors() {
    let tool_error = json!({"error": {"code": "not_found", "message": "unknown revision"}});
    let cases = [
        (
            response(
                200,
                &sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
                    "isError": true,
                    "content": [{"type": "text", "text": tool_error.to_string()}],
                    "structuredContent": tool_error,
                }})),
            ),
            "not_found",
        ),
        (
            response(
                200,
                &sse(
                    json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32602, "message": "unknown tool"}}),
                ),
            ),
            "MCP error -32602: unknown tool",
        ),
        (
            response(401, "unauthorized"),
            "unauthorized — check api_key",
        ),
        (response(403, "forbidden"), "forbidden"),
        (
            response(502, &format!("bad gateway {KEY}")),
            "HTTP 502: bad gateway [redacted]",
        ),
        (response(200, "garbage"), "unreadable MCP response"),
        (
            Err(format!("dial tcp: timeout {KEY}")),
            "request failed: dial tcp: timeout [redacted]",
        ),
    ];
    for (reply, want) in cases {
        let (out, _) = run("berea_resolve", json!({"revision_id": "r"}), reply);
        assert!(
            out.is_error && out.data.contains(want),
            "want {want}: {}",
            out.data
        );
    }
}

#[test]
fn sse_skips_notifications_and_multiline_data() {
    let body = format!(
        "event: message\ndata: {}\n\nevent: message\ndata: {{\"jsonrpc\":\"2.0\",\ndata: \"id\":1,\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"ok\"}}]}}}}\r\n\r\n",
        json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {}})
    );
    let (out, _) = run("berea_source_status", json!({}), response(200, &body));
    assert!(!out.is_error);
    assert_eq!(out.data, "ok");
}

#[test]
fn image_content_becomes_media() {
    let citation = json!({"citation": {"revision_id": "img-1"}});
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [
            {"type": "image", "data": "/9j/AAAA", "mimeType": "image/jpeg"},
            {"type": "text", "text": citation.to_string()},
        ],
        "structuredContent": citation,
    }}));
    let (out, _) = run(
        "berea_preview",
        json!({"revision_id": "img-1"}),
        response(200, &reply),
    );
    assert!(!out.is_error);
    assert_eq!(out.media.len(), 1);
    assert_eq!(out.media[0].mime_type, "image/jpeg");
    assert_eq!(out.media[0].data, "/9j/AAAA");
    let encoded: Value = serde_json::from_str(&serde_json::to_string(&out).unwrap()).unwrap();
    assert_eq!(encoded["media"][0]["mime_type"], "image/jpeg");
    assert!(encoded.get("is_error").is_none());
}

#[test]
fn oversized_images_are_dropped_with_guidance() {
    let small = "A".repeat(4 * 1024);
    let large = "B".repeat(600 * 1024);
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [
            {"type": "image", "data": large, "mimeType": "image/jpeg"},
            {"type": "image", "data": small, "mimeType": "image/png"},
        ],
        "structuredContent": {"citation": {"revision_id": "img-1"}},
    }}));
    let (out, _) = run(
        "berea_preview",
        json!({"revision_id": "img-1"}),
        response(200, &reply),
    );
    assert!(!out.is_error);
    assert_eq!(out.media.len(), 1);
    assert_eq!(out.media[0].mime_type, "image/png");
    let data: Value = serde_json::from_str(&out.data).unwrap();
    assert_eq!(data["citation"]["revision_id"], "img-1");
    let note = data["media_omitted"].as_str().unwrap();
    assert!(
        note.contains("image/jpeg of about 450 KB") && note.contains("smaller region"),
        "{note}"
    );
    assert!(
        note.contains("berea_create_download_url") && note.contains("history"),
        "{note}"
    );
    let total = out.data.len()
        + out
            .media
            .iter()
            .map(|m| m.data.len() / 4 * 3)
            .sum::<usize>();
    assert!(total <= 50 * 1024);
}

#[test]
fn embedded_resources_become_text_or_named_media() {
    let reply = sse(json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [
            {"type": "resource", "resource": {"uri": "berea://x/notes", "mimeType": "text/plain", "text": "hello"}},
            {"type": "resource", "resource": {"uri": "berea://library/evidence/r/original/abc/bytes/0-3", "mimeType": "application/octet-stream", "blob": "AAEC"}},
            {"type": "resource", "resource": {"uri": "berea://big", "blob": "C".repeat(80 * 1024)}},
        ],
    }}));
    let (out, _) = run(
        "berea_inspect",
        json!({"revision_id": "r"}),
        response(200, &reply),
    );
    assert!(!out.is_error);
    assert_eq!(out.media.len(), 1);
    assert_eq!(out.media[0].name, "0-3");
    assert_eq!(out.media[0].mime_type, "application/octet-stream");
    assert!(out.data.starts_with("hello"));
    assert!(
        out.data
            .contains("Omitted application/octet-stream of about 60 KB"),
        "{}",
        out.data
    );
    assert!(!out.data.contains("smaller region"));
    let encoded: Value = serde_json::from_str(&serde_json::to_string(&out).unwrap()).unwrap();
    assert_eq!(encoded["media"][0]["name"], "0-3");
}
