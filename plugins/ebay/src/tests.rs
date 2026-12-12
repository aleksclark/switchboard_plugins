use crate::{browse::listing, client::Client, params, Args};
use serde_json::{json, Value};

fn args(data: Value) -> Args {
    serde_json::from_value(data).unwrap()
}

#[test]
fn configuration_is_local_and_validated() {
    let config =
        Client::configure(br#"{"client_id":"example-id","client_secret":"example-secret"}"#)
            .unwrap();
    assert_eq!(config.marketplace(), "EBAY_US");
    for invalid in [
        r#"{"client_secret":"example-secret"}"#,
        r#"{"client_id":"example-id","client_secret":" "}"#,
        r#"{"client_id":"example-id","client_secret":"example-secret","marketplace":"EBAY_US\r\nextra"}"#,
        r#"{"client_id":"example-id","client_secret":{"example-secret":true}}"#,
    ] {
        let error = Client::configure(invalid.as_bytes()).err().unwrap();
        assert!(!error.contains("example"));
    }
}

#[test]
fn search_encodes_keywords_and_open_ended_filters() {
    let search = |values| params::search(&args(values), "EBAY_DE").unwrap();
    let page = search(json!({"query":"Bücher & #5+?", "condition":"3000", "max_price":"12.3"}));
    assert_eq!(page.path, "/item_summary/search?q=B%C3%BCcher%20%26%20%235%2B%3F&limit=10&offset=0&filter=conditionIds%3A%7B3000%7D%2Cprice%3A%5B..12.30%5D%2CpriceCurrency%3AEUR");
    let page =
        search(json!({"query":"paper", "min_price":0.01, "currency":"usd", "offset":"9990"}));
    assert!(page
        .path
        .ends_with("offset=9990&filter=price%3A%5B0.01..%5D%2CpriceCurrency%3AUSD"));
    assert_eq!(
        search(json!({"query":"paper"})).path,
        "/item_summary/search?q=paper&limit=10&offset=0"
    );
}

#[test]
fn invalid_filters_and_pagination_are_not_silently_ignored() {
    for bad in [
        json!({"query":"  "}),
        json!({"query":"x".repeat(101)}),
        json!({"min_price":-1}),
        json!({"max_price":"1.234"}),
        json!({"min_price":"1.10", "max_price":1.09}),
        json!({"currency":"USD"}),
        json!({"min_price":1,"currency":"USD,sellers:{other}"}),
        json!({"max_price":"1],priceCurrency:USD"}),
        json!({"min_price":true}),
        json!({"condition":"USED},sellers:{other"}),
        json!({"condition":"unknown"}),
        json!({"limit":0}),
        json!({"limit":201}),
        json!({"limit":2.5}),
        json!({"offset":-1}),
        json!({"offset":10000}),
        json!({"offset":3,"limit":2}),
    ] {
        let mut input = args(json!({"query":"book"}));
        input.extend(args(bad.clone()));
        assert!(params::search(&input, "EBAY_US").is_err(), "{bad}");
    }
}

#[test]
fn item_id_is_a_single_browse_path_segment() {
    for id in ["12345", "v1|123|0/../", "v1|123|0?x", "v1||0", "v1|3|5|6"] {
        assert!(params::item_id(&args(json!({"item_id":id}))).is_err());
    }
    let id = params::item_id(&args(json!({"item_id":"v1|123|456"}))).unwrap();
    assert_eq!(params::item_path(&id), "/item/v1%7C123%7C456");
}

#[test]
fn exclude_ended_and_unavailable_but_never_invent_stock_or_shipping() {
    let mut item =
        json!({"itemId":"v1|123|0", "title":"Book", "itemEndDate":"2025-01-01T01:00:00.000+01:00"});
    let end = 1735689600;
    let active = listing(&item, end - 1).unwrap().unwrap();
    assert_eq!(active["shippingOptions"], json!([]));
    assert_eq!(active["estimatedAvailabilities"], json!([]));
    assert!(listing(&item, end).unwrap().is_none());
    item["itemEndDate"] = json!("bad date");
    assert!(listing(&item, end).is_err());
    item.as_object_mut().unwrap().remove("itemEndDate");
    item["estimatedAvailabilities"] =
        json!([{"estimatedAvailabilityStatus":"OUT_OF_STOCK"},{"estimatedAvailableQuantity":0}]);
    assert!(listing(&item, end).unwrap().is_none());
    item["estimatedAvailabilities"][1]["estimatedAvailableQuantity"] = json!(1);
    assert!(listing(&item, end).unwrap().is_some());
}
