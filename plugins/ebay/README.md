# eBay — active listings

Two read-only tools for personal listing research, using eBay's official Browse
[search](https://developer.ebay.com/api-docs/buy/browse/resources/item_summary/methods/search)
and [getItem](https://developer.ebay.com/api-docs/buy/browse/resources/item/methods/getItem).
**These are asking prices or current bids, not sold prices.** No completed sales,
account data, purchase actions, browser sessions or scraping.

## Setup

1. Use an eBay Developers Program **production** keyset with Buy/Browse API
   access. Check eBay's [production requirements](https://developer.ebay.com/api-docs/buy/static/buy-requirements.html)
   and usage limits. An application token alone does not grant production access.
2. From the workspace root, with `wasm32-wasip1` and `protoc` available, build:

   ```sh
   RUSTFLAGS='-C link-arg=--allow-undefined' cargo build --locked --target wasm32-wasip1 --release
   ```

   The workspace discovers `plugins/ebay` automatically. Use
   `target/wasm32-wasip1/release/ebay_wasm.wasm` with a Switchboard ABI v1 host
   that allows HTTP to `https://api.ebay.com`. This is a local build, not a
   published marketplace release.
3. Set these fields in the host's plugin credentials, **not** in tool arguments:

   | Field | Value |
   | --- | --- |
   | `client_id` | Production App ID (Client ID) |
   | `client_secret` | Production Cert ID (Client Secret) |
   | `marketplace` | Optional default marketplace ID, e.g. `EBAY_GB`; default `EBAY_US` |

The plugin uses [application OAuth](https://developer.ebay.com/api-docs/static/oauth-client-credentials-grant.html)
(`client_credentials`, `https://api.ebay.com/oauth/api_scope`). No user consent,
refresh token, Dev ID or sandbox keys are needed. Configuration and health checks
are local. The first valid call requests a token. It is cached in the WASM
instance until 60 seconds before expiry; a Browse 401 forces one renewal and
retry. Reconfiguration clears the cache. Do not log HTTP headers or run the
verbose debug host with real credentials.

## Examples

`ebay_search`:

```json
{"query":"vintage atlas","marketplace":"EBAY_GB","condition":"USED","min_price":"5.00","max_price":30,"currency":"GBP","limit":10,"offset":0}
```

- Only `query` is required (1–100 characters). `condition` accepts `NEW`,
  `USED`, `UNSPECIFIED` or a numeric eBay condition ID **string**, e.g. `"3000"`.
- Either price bound can be omitted. Bounds are inclusive nonnegative item
  prices with up to two fractional digits, excluding shipping. `currency` is a
  three-letter price filter code, defaults to the site's currency and requires a
  bound. It does not convert returned prices.
- `marketplace` overrides the configured site on either tool. Supported site
  suffixes after `EBAY_`: US, GB, CA, AU, AT, BE, CH, DE, ES, FR, HK, IE, IT,
  MY, NL, PH, PL, SG. Canada uses English and Belgium uses Dutch. Actual
  marketplace access depends on eBay.
- Returns `items`, `marketplace`, `limit` (1–200, default 10), `offset` (default
  0), provider `total`, and `next_offset`. Repeat the same search with `offset`
  set to `next_offset` until null. Offsets must be multiples of `limit` below
  10,000. `total` precedes local availability checks and can change between calls.

`ebay_get_listing` — pass the full `items[].itemId` from search (including the
variation), not the legacy numeric ID or web URL. Use the same marketplace:

```json
{"item_id":"v1|123456789012|0","marketplace":"EBAY_GB"}
```

Returns `item` and `marketplace`. Both tools include `itemId`, `legacyItemId`,
`itemWebUrl`, `imageUrl`, title, condition, seller feedback, `buyingOptions`,
`price`, `currentBidPrice`, `shippingOptions`, `estimatedAvailabilities` and
`itemEndDate` where supplied. Monetary amounts retain eBay's `value` and
`currency`. Missing shipping or stock details mean **unknown**, not free shipping
or guaranteed availability. Delivery estimates are not personalized quotes.
Search skips listings reported ended or entirely out of stock; detail rejects
them. Recheck the item page before relying on a price or availability estimate.

Errors identify the failing API and HTTP status when available without echoing
provider bodies or tokens. Check production keys and access for 401/403; a 404
may indicate an ended listing. Back off on 429 or service errors.

## Local tests

After building the WASM artifact above, run from the workspace root:

```sh
cargo test --locked -p ebay-wasm
cargo fmt -p ebay-wasm --check
go -C tools/wasm-debug test -race -count=1 -run '^TestEbayWASM$' -v ./...
```

The smoke test loads the actual WASM exports in wazero with a fake clock,
fixture credentials and a scripted `host_http_request` for both OAuth and
Browse. It requires neither a running Switchboard instance nor network access
to any API. It does not load or write any Switchboard profile.
