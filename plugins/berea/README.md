# Berea

Switchboard plugin for Berea (`git.clark.team/aleksclark/berea`), the private library for people and agents. It forwards each tool call to Berea's **native MCP endpoint** (`POST /mcp`, Streamable HTTP) with the installation's pre-shared key, so Berea's operations — discover, explore, read, inspect, outline, annotate, collections, sources, imports, evidence, approved web domains and signed original downloads — are available through Switchboard's `search`/`execute` as `berea_<operation>`.

Start with `berea_discover` (relevance-ranked inventory across referenced files and stored evidence), then pass a returned `revision_id` or `locator` to `berea_read`, `berea_inspect`, `berea_outline` or `berea_preview`.

## Credentials

| Key | Kind | Example |
| --- | --- | --- |
| `base_url` | plain text | `https://berea.fleet.clark.team` (or `http://127.0.0.1:8780` for a local `berea serve`) |
| `api_key` | secret | the installation's `BEREA_KEY` (fleet: `key` in the Nomad variable `nomad/jobs/berea`) |

`base_url` is the service origin; a trailing `/mcp` is accepted. Credentials, queries and fragments in the URL are rejected. The key is sent only as `Authorization: Bearer …` and redacted from any error text. `healthy()` checks local configuration only and makes no request.

## How calls work

- **Tools** come from `catalog.json`, Berea's full-mode `tools/list` (name, description, input schema, annotations) embedded at build time. Descriptions end in `[read-only]`, `[write]` or `[write, destructive]` from Berea's annotations. Two operations are not exposed: `read_original` (Berea marks it as an editor-import service capability, not a model browsing tool) and `export_original` (its original-byte chunks are at least 64 KiB, so they can never fit Switchboard's 50 KB response limit). For an exact full-resolution original use `berea_create_download_url`, which returns a one-hour signed URL to fetch directly to disk; treat the URL as a bearer secret.
- **Arguments** are coerced to the schema's types before sending — `"5"` → `5`, `"true"` → `true`, and JSON strings for object/array parameters (`selector`, `locator`, `region`, `entries`, `urls`, `link_positions`, `hosts`, `rules`). A plain string for a string array (e.g. one URL) becomes a one-element array. Berea validates everything else and returns its usual `{"error":{"code","message"}}` envelope as a tool error.
- **Transport**: one self-contained JSON-RPC `tools/call` POST per call with `MCP-Protocol-Version: 2025-06-18`; Berea's stateless endpoint needs no `initialize` or session. Both plain JSON and request-scoped SSE responses are accepted. Calls allow up to 120 s.
- **Results**: `data` is Berea's `structuredContent` JSON (falling back to text content). Image content (`preview`, `preview_evidence`) is returned as Switchboard media. Embedded resources become text (text resources) or named media (blobs). Switchboard caps a tool response at 50 KB including media, so larger media is omitted and `media_omitted` explains why; for images it suggests a smaller `region` crop (e.g. `{"x":0,"y":0,"width":0.25,"height":0.25}`) or `berea_create_download_url`.

## Updating the catalog

When Berea's operations change, regenerate the catalog against a full-mode instance (the key comes from the environment, never argv or a URL):

```sh
BEREA_URL=https://berea.fleet.clark.team BEREA_KEY=… plugins/berea/scripts/update-catalog.py
cargo test -p berea-wasm
```

## Tests

- `cargo test -p berea-wasm` — catalog, config validation, argument coercion, SSE parsing, error mapping, key redaction, embedded resources, media budget.
- `go -C tools/wasm-debug test -run Berea ./...` — the built WASM's real exports against a loopback fixture speaking Berea's MCP dialect (build with `RUSTFLAGS='-C link-arg=--allow-undefined' cargo build --target wasm32-wasip1 --release` first).
