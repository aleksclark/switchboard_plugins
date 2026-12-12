use std::collections::HashMap;
use switchboard_guest_sdk::ToolDefinition;

pub fn tool_definitions() -> Vec<ToolDefinition> {
    let marketplace = (
        "marketplace".into(),
        "eBay site ID, e.g. EBAY_GB. Defaults to the configured site or EBAY_US.".into(),
    );
    vec![
        ToolDefinition {
            name: "ebay_search".into(),
            description: "Search active eBay listings. Asking prices and current bids only, NOT sold prices. Returns items with itemId, URLs, seller, condition, price/currency and shipping or stock when supplied. Use next_offset with the same filters to continue.".into(),
            parameters: HashMap::from([
                ("query".into(), "Search keywords, 1–100 characters".into()),
                marketplace.clone(),
                ("condition".into(), "NEW, USED, UNSPECIFIED or one numeric eBay condition ID as a string (e.g. 3000)".into()),
                ("min_price".into(), "Inclusive minimum item price, nonnegative decimal (up to two decimal places)".into()),
                ("max_price".into(), "Inclusive maximum item price, nonnegative decimal (up to two decimal places)".into()),
                ("currency".into(), "Three-letter price filter currency, e.g. USD. Requires a price bound; defaults to the marketplace currency.".into()),
                ("limit".into(), "Page size 1–200, default 10".into()),
                ("offset".into(), "Zero-based multiple of limit below 10000, default 0".into()),
            ]),
            required: vec!["query".into()],
        },
        ToolDefinition {
            name: "ebay_get_listing".into(),
            description: "Get one active eBay listing, including asking price, seller, shipping and estimated availability where supplied. Not a sold-price lookup.".into(),
            parameters: HashMap::from([
                ("item_id".into(), "Full Browse itemId from ebay_search, e.g. v1|123456789012|0 (not legacyItemId)".into()),
                marketplace,
            ]),
            required: vec!["item_id".into()],
        },
    ]
}
