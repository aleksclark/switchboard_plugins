use crate::{client::Client, params, Args};
use chrono::DateTime;
use serde_json::{json, Value};

const INVALID: &str = "ebay: invalid Browse listing";

fn entries(value: &Value) -> Result<&[Value], &'static str> {
    match value {
        Value::Null => Ok(&[]),
        Value::Array(items) if items.iter().all(Value::is_object) => Ok(items),
        _ => Err(INVALID),
    }
}

fn money(value: &Value) -> Value {
    if value.is_null() {
        Value::Null
    } else {
        json!({"value": value["value"], "currency": value["currency"]})
    }
}

// Browse search is for live inventory, but an item may end or sell out before
// getItem is called. Missing inventory details are unknown, not zero stock.
pub(super) fn listing(item: &Value, now: i64) -> Result<Option<Value>, &'static str> {
    if let Some(end) = item.get("itemEndDate") {
        let end =
            DateTime::parse_from_rfc3339(end.as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
        if end.timestamp() <= now {
            return Ok(None);
        }
    }
    let availability = entries(&item["estimatedAvailabilities"])?;
    if !availability.is_empty()
        && availability.iter().all(|a| {
            a["estimatedAvailabilityStatus"] == "OUT_OF_STOCK"
                || a["estimatedAvailableQuantity"] == 0
        })
    {
        return Ok(None);
    }
    for key in ["itemId", "title"] {
        if item[key].as_str().is_none_or(str::is_empty) {
            return Err(INVALID);
        }
    }
    let shipping: Vec<_> = entries(&item["shippingOptions"])?
        .iter()
        .map(|option| {
            json!({
                "shippingCost": money(&option["shippingCost"]),
                "shippingCostType": option["shippingCostType"],
                "shippingServiceCode": option["shippingServiceCode"],
                "shippingCarrierCode": option["shippingCarrierCode"],
                "minEstimatedDeliveryDate": option["minEstimatedDeliveryDate"],
                "maxEstimatedDeliveryDate": option["maxEstimatedDeliveryDate"],
            })
        })
        .collect();
    let stock: Vec<_> = availability
        .iter()
        .map(|a| {
            json!({
                "estimatedAvailabilityStatus": a["estimatedAvailabilityStatus"],
                "estimatedAvailableQuantity": a["estimatedAvailableQuantity"],
                "availabilityThreshold": a["availabilityThreshold"],
                "availabilityThresholdType": a["availabilityThresholdType"],
            })
        })
        .collect();
    let seller = &item["seller"];
    Ok(Some(json!({
        "itemId": item["itemId"],
        "legacyItemId": item["legacyItemId"],
        "title": item["title"],
        "itemWebUrl": item["itemWebUrl"],
        "imageUrl": item["image"]["imageUrl"],
        "listingMarketplaceId": item["listingMarketplaceId"],
        "condition": item["condition"],
        "conditionId": item["conditionId"],
        "price": money(&item["price"]),
        "currentBidPrice": money(&item["currentBidPrice"]),
        "buyingOptions": item["buyingOptions"],
        "itemEndDate": item["itemEndDate"],
        "shippingOptions": shipping,
        "estimatedAvailabilities": stock,
        "seller": {
            "username": seller["username"],
            "feedbackScore": seller["feedbackScore"],
            "feedbackPercentage": seller["feedbackPercentage"],
        }
    })))
}

pub fn search(client: &mut Client, args: &Args) -> Result<Value, String> {
    let marketplace = params::marketplace(args, client.marketplace())?;
    let params::Search {
        path,
        limit,
        offset,
    } = params::search(args, &marketplace)?;
    let (page, now) = client.get(&marketplace, &path)?;
    let total = page["total"]
        .as_i64()
        .filter(|t| *t >= 0)
        .ok_or("ebay: invalid Browse search total")?;
    let mut items = Vec::new();
    for summary in entries(&page["itemSummaries"])? {
        if let Some(item) = listing(summary, now)? {
            items.push(item);
        }
    }
    // Advance by the provider's page size, not the number of active items retained.
    let next = offset + limit;
    let next_offset = (next < total.min(10000)).then_some(next);
    Ok(json!({
        "marketplace": marketplace,
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset,
        "next_offset": next_offset,
    }))
}

pub fn get_listing(client: &mut Client, args: &Args) -> Result<Value, String> {
    let marketplace = params::marketplace(args, client.marketplace())?;
    let id = params::item_id(args)?;
    let (data, now) = client.get(&marketplace, &params::item_path(&id))?;
    if data["itemId"] != id {
        return Err("ebay: unexpected item ID from Browse".into());
    }
    let item = listing(&data, now)?.ok_or("ebay: listing has ended or is out of stock")?;
    Ok(json!({"marketplace": marketplace, "item": item}))
}
