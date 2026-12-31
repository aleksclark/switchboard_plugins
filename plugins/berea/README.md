# Berea

Switchboard plugin for Berea (`git.clark.team/aleksclark/berea`), the private library for people and agents. It forwards each tool call to Berea's **native MCP endpoint** (`POST /mcp`, Streamable HTTP) with the installation's pre-shared key, so Berea's operations — discover, explore, read, inspect, outline, annotate, collections, sources, imports, evidence, providers and quotas, and approved web domains with query, endpoint and asset-host rules — are available through Switchboard's `search`/`execute` as `berea_<operation>`.

Start with `berea_discover` (relevance-ranked inventory across referenced files and stored evidence), then pass a returned `revision_id` or `locator` to `berea_read`, `berea_inspect`, `berea_outline` or `berea_preview`.

## Credentials

| Key | Kind | Example |
| --- | --- | --- |
| `base_url` | plain text | `https://berea.fleet.clark.team` (or `http://127.0.0.1:8780` for a local `berea serve`) |
| `api_key` | secret | the installation's `BEREA_KEY` (fleet: `key` in the Nomad variable `nomad/jobs/berea`) |

`base_url` is the service origin; a trailing `/mcp` is accepted. Credentials, queries and fragments in the URL are rejected. The key is sent only as `Authorization: Bearer …` and redacted from any error text. `healthy()` checks local configuration only and makes no request.

## How calls work

- **Tools** come from `catalog.json`, Berea's full-mode `tools/list` (name, description, input schema, annotations) embedded at build time. Descriptions end in `[read-only]`, `[write]` or `[write, destructive]` from Berea's annotations. Three operations are not exposed, because Switchboard caps tool responses at 50 KB and records tool calls and results:
  - `read_original` — Berea marks it as an editor-import service capability, not a model browsing tool;
  - `export_original` — its original-byte chunks are at least 64 KiB embedded resources, so they can never fit;
  - `create_download_url` — it returns a signed one-hour URL that is a bearer capability for the file, which must not land in a gateway's call history.
- **Exact originals** are transferred natively against Berea's own `/mcp` (or `berea mcp`, or `/v1`) with the installation key, never through Switchboard. Through Switchboard, use `berea_discover`, `berea_inspect_evidence`, `berea_search_evidence`, `berea_list_links` and `berea_get_job` only to find the `revision_id` and pinned digest, then hand them to a native client:
  - **Raster images, maps and supplementary files** (XLSX, DOCX, ZIP, CSV, TSV, TXT, TIFF, PDF supplements): `export_original` with the evidence `digest`, e.g. Berea's `scripts/export-original.py`. It reads the key from `BEREA_KEY`, checks each chunk and the whole-file SHA-256, and writes directly to disk. `export_original` does not serve managed PDF originals.
  - **Managed PDF originals** (web or offline upload): `create_download_url` called natively, pinned by the PDF's `original_digest` (its normalized `digest` is a stale pin and fails with `revision_changed`). The returned URL is a one-hour bearer capability. Handle it privately inside the client process: mint it and fetch it in the same program (for example with an HTTP library), stream the body to the output file, check the size and SHA-256 against `bytes` and `sha256`, then discard the URL. Never put it in a command line, shell history, environment, log, chat, prompt or ticket, and never send it back through Switchboard.
- **Query-bearing addresses must never be passed to Switchboard.** Switchboard may persist tool arguments before the plugin runs, including for calls the plugin rejects, so the guard below does not make a sensitive query URL safe to send. Submit such addresses directly to Berea and afterwards refer to them only by `source_id`, revision or the public `…#query-sha256=<hex>` form. As a backstop, `berea_submit_import` (`urls`) and `berea_inspect_web` (`url`) refuse an address containing `?` before any request to Berea and never echo it. Supplementary files and query pages linked from a captured directory can still be selected through Switchboard with `directory_revision_id` + `link_positions`, because Berea replays the private request itself. Domain rules never contain a query: `query: true` on a rule or asset rule only opts that scope in.
- **Web capabilities and quotas**: gate query identities, endpoint kinds, supplements and asset hosts on `berea_list_providers` (`configuration.query_identities.version`, `endpoint_kinds`, `supplements`, `asset_hosts`) rather than on cached schemas. Its `quotas` list every `web:<domain>` bucket, including the asset-host buckets created with `asset_rules`; change one with `berea_set_acquisition_quota` (`provider: web`, `bucket`, `limit`, `expected_limit`), which bumps the domain's `version`.
- **Arguments** are coerced to the schema's types before sending — `"5"` → `5`, `"true"` → `true`, and JSON strings for object/array parameters (`selector`, `locator`, `region`, `entries`, `urls`, `link_positions`, `hosts`, `rules`, `asset_rules`). A plain string for a string array (e.g. one URL) becomes a one-element array. Berea validates everything else and returns its usual `{"error":{"code","message"}}` envelope as a tool error.
- **Transport**: one self-contained JSON-RPC `tools/call` POST per call with `MCP-Protocol-Version: 2025-06-18`; Berea's stateless endpoint needs no `initialize` or session. Both plain JSON and request-scoped SSE responses are accepted. Calls allow up to 120 s.
- **Results**: `data` is Berea's `structuredContent` JSON (falling back to text content). Image content (`preview`, `preview_evidence`) is returned as Switchboard media. Embedded resources become text (text resources) or named media (blobs). Switchboard caps a tool response at 50 KB including media, so larger media is omitted and `media_omitted` explains why; for images it suggests a smaller `region` crop (e.g. `{"x":0,"y":0,"width":0.25,"height":0.25}`) or a native `export_original`.

## Updating the catalog

When Berea's operations change, regenerate the catalog from Berea's full-mode `tools/list` and rebuild. The preferred source is a local checkout, run offline by `local-berea.sh`: it exports the revision with `git archive` into a temp copy (the checkout is only read), builds it, and serves it with a fresh socket-only PostgreSQL, empty directories and a random synthetic key, inside a network namespace whose only interface is loopback:

```sh
plugins/berea/scripts/local-berea.sh ~/work/projects/berea <rev> catalog
cargo test -p berea-wasm
```

A running full-mode instance works too (the key comes from the environment, never argv or a URL):

```sh
BEREA_URL=http://127.0.0.1:8780 BEREA_KEY=… plugins/berea/scripts/update-catalog.py
```

The current catalog is Berea `57a13f4` (44 operations, 41 exposed). A deployed Switchboard keeps the old tool list until a release containing the new artifact is installed; until then the new `query`, `endpoint`, `asset_rules`, `form: supplement` and `kind: supplement` inputs are invisible there.

## Tests

- `cargo test -p berea-wasm` — catalog (exclusions, new rule/asset/supplement schemas), config validation, argument coercion, query-address refusal, provider/quota pass-through, SSE parsing, error mapping, key redaction, embedded resources, media budget.
- `go -C tools/wasm-debug test -run Berea ./...` — the built WASM's real exports against a loopback fixture speaking Berea's MCP dialect, including provider capabilities, quota edits, domain rules, supplement discovery and link selection, and refusals that never reach Berea (build with `RUSTFLAGS='-C link-arg=--allow-undefined' cargo build --target wasm32-wasip1 --release` first).
- `plugins/berea/scripts/local-berea.sh <berea-checkout> <rev> test` — the built WASM against a real offline Berea (see above): catalog freshness against the served `tools/list`, list_providers capabilities and quotas, create/get/update/delete of a domain with query, endpoint and asset-host rules through Berea's real registry, `set_acquisition_quota` including a stale edit, supplement `discover`/`search_evidence` filters, a reference-mode supplement selection, refusals and a wrong key. Requires PostgreSQL server binaries and unprivileged user namespaces; skipped by the plain `go test`.
