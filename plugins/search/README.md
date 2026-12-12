# Search

`search` exports one tool, `search_web`. It tries configured providers **one at a time**, in cost order. By default the first provider with any usable hits wins. A short batch does not trigger another paid call just to fill the result limit.

## Setup and cost controls

In the plugin's Switchboard credentials, enter **at least one** of the following secret values. Leave other keys blank. Do not put keys in tool arguments.

| Credential | Provider | Default request |
| --- | --- | --- |
| `brave_api_key` | [Brave Search](https://brave.com/search/api/) | Standard web results only, no AI answer |
| `tavily_api_key` | [Tavily](https://docs.tavily.com/documentation/api-credits) | Basic search, no automatic upgrade, answer or raw pages |
| `exa_api_key` | [Exa](https://exa.ai/pricing) | Fast search, short highlights, no full text or generated summary |

Two optional **plain-text** settings control spending:

- `provider_order` defaults to `brave,tavily,exa`. This assumes inexpensive standard web queries first, then Tavily basic credits, reserving Exa search with content highlights for last. This is a heuristic, not a fixed price comparison. Plans, included credits and content fees vary. For example, set `tavily,brave` to use included Tavily credits first and exclude Exa entirely. Names are case-insensitive; unknown or repeated names are configuration errors.
- `max_calls` is a string integer from `1` to `3` (default `3`). Missing keys are skipped **before** applying the cap. `1` disables fallback. At least one listed provider must have a key. These settings cannot be overridden by a tool call.

There is at most one HTTP request per selected provider, with no retries or pagination. The synchronous ABI has no per-request timeout setting. The [Switchboard host at the locked SDK revision](https://github.com/daltoniam/switchboard/blob/0e8e72ff9384915ab1c524cf15e93c63b16445ca/wasm/host.go) enforces a 30-second HTTP timeout per call (up to 90 seconds of HTTP waits at the default cap, subject to the caller's deadline). Host timeouts count as transport errors. `healthy()` checks local configuration only; it spends nothing and does not verify key validity or quota.

## Usage

```json
{"tool_name":"search_web","args":{"query":"Rust WASI documentation","limit":5}}
```

- `query` (required): nonblank string, up to 400 characters and 50 words.
- `limit`: maximum returned hits, 1–10, default 5.
- `min_results`: stop after a batch brings the unique total to this number, 1–`limit`, default 1. Set it to e.g. `3` to combine providers **only if** a batch leaves fewer than three unique hits. Empty, failed or unusable replies also trigger fallback while budget remains.

`ToolResult.data` contains JSON for a completed search. Example after a rate limit:

```json
{
  "status": "partial",
  "results": [{"title":"WASI","url":"https://example.org/wasi","snippet":"Example result","source":"tavily"}],
  "attempts": [
    {"source":"brave","status":"http_error","http_status":429,"added":0},
    {"source":"tavily","status":"ok","added":1}
  ]
}
```

- `ok`: minimum reached without failures. `no_results`: all attempted providers returned valid empty searches.
- `partial`: usable hits, but the minimum was missed, an attempt failed, or malformed rows were discarded. These hits remain usable even if a fallback recovered the full count.
- `error` (`is_error: true`): no usable hits and at least one failure, even if another provider returned an empty list. Invalid configuration, arguments or tool names fail separately with a short message and no HTTP.

`attempts` records only providers actually called, in order, with `added` counting new unique results. Attempt statuses are `ok`, `empty`, `partial`, `invalid_response`, `http_error` or `transport_error`. Bodies over 1 MiB are rejected. Only HTTP(S) result URLs without embedded credentials are accepted (up to 2,048 bytes). The first hit wins, preserving its original URL and source. Comparison ignores scheme, host case, default ports, fragments, trailing slashes and common tracking parameters (`utm_*`, `gclid`, `fbclid`); meaningful query parameters remain distinct. Titles fall back to the URL and are capped at 240 characters. Snippets are at most 500 characters and may be empty.

Queries go to each attempted provider and may appear in HTTP logs. Do not search for secrets. The plugin uses fixed HTTPS endpoints and per-provider authentication headers, does not log, rejects queries or result fields containing configured keys, and never forwards raw errors or headers to callers. Use a trusted host; transport logging and redirects are host-controlled. Do not enable verbose HTTP debugging with credentials. Treat web content as untrusted data.

## Local verification

From the workspace root with the Rust WASI target and build prerequisites available:

```sh
cargo fmt -p search-wasm --check
cargo test -p search-wasm --locked
RUSTFLAGS='-C link-arg=--allow-undefined' cargo build --target wasm32-wasip1 --release --locked
go -C tools/wasm-debug test -race -count=1 -run '^TestSearchWASM$' ./...
```

The smoke test loads `target/wasm32-wasip1/release/search_wasm.wasm` in wazero, checks discovery and configuration, and routes HTTP to fake providers on ephemeral loopback, including a short test-host timeout. No Switchboard instance or real keys are needed. The manifest's version list stays empty until release automation publishes the artifact and calculates its metadata.
