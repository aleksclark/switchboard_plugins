# Berea

Switchboard plugin for Berea (`git.clark.team/aleksclark/berea`), the private library for people and agents. It forwards each tool call to Berea's **native MCP endpoint** (`POST /mcp`, Streamable HTTP) with the installation's pre-shared key, so Berea's operations — discover, explore, read, inspect, outline, annotate, collections, sources, imports, evidence, providers and quotas, and approved web domains with query, endpoint and asset-host rules — are available through Switchboard's `search`/`execute` as `berea_<operation>`.

Start with `berea_discover` (relevance-ranked inventory across referenced files and stored evidence), then pass a returned `revision_id` or `locator` to `berea_read`, `berea_inspect`, `berea_outline` or `berea_preview`.

## Credentials

| Key | Kind | Example |
| --- | --- | --- |
| `base_url` | plain text | `https://berea.fleet.clark.team` (or `http://127.0.0.1:8780` for a local `berea serve`) |
| `api_key` | secret | the installation's `BEREA_KEY` (fleet: `key` in the Nomad variable `nomad/jobs/berea`) |

`base_url` is the service origin; a trailing `/mcp` is accepted. Credentials, queries and fragments in the URL are rejected. The key is sent only as `Authorization: Bearer …` and redacted from any error text. `healthy()` checks local configuration only and makes no request.

## Find structured documents and assets

Check `berea_list_providers` → web → `configuration.structured_documents` for reader versions, supported identifier schemes and asset behavior. These are capabilities of the running Berea server, not guarantees made by the embedded schemas.

- **DOI lookup:** `berea_search_evidence` accepts `document_identifier` as a JSON object string, e.g. `{"scheme":"doi","value":"10.9999/report.1"}`. Use `kind: "xml"` or `"html"` to narrow results. The separate `identifier` filter is for an exact printed node identifier. Only document-scoped DOI claims match, not citations or mentions. Page through all matches; check `matched_document_identifier.sources`, `conflict` and `document_identifier_coverage` (indexed, legacy, unindexed). Missing coverage is not evidence of absence.
- **Inspect a pinned revision:** `berea_inspect_evidence` returns ordered blocks and, for structured documents, `claims` with source, scope and possible conflicts. Only `scope: "document"` describes this work. `blocked_assets` aggregates static observations such as host, path pattern, reason and count. These are not approved links, probes or fetch instructions. Use small `limit`/`offset` pages for large documents; the gateway's 50 KB limit still applies.
- **XML/JATS and selection:** XML requires an explicit `kind: "xml"` domain rule and does not schedule asset downloads. Use `berea_list_links` to find approved, selectable links on a captured HTML or XML revision, then `berea_submit_import` with `directory_revision_id` and `link_positions`. Do not submit private source addresses as tool arguments.

## Optional JATS reader: two explicit opt-ins

Check the running web provider's `configuration.structured_documents.xml_profiles` before changing registry rules. The two profiles are separate choices, **not** an automatic upgrade:

- `jats-inert-v1` → `berea-jats/1` retains the original restricted JATS behavior.
- `jats-inert-v2` → `berea-jats/2` additionally accepts supported XML declaration variants and treats processing instructions as inert. It does not interpret their payloads or fetch stylesheets.

A plugin catalog alone does not prove server support. Ordinary XML imports use the strict `berea-xml/1` reader. A refusal is **not** permission to change a registry rule or retry using another reader.

1. An authorized operator may set **one** `xml_profile` version on an exact `kind: "xml"` rule in `berea_create_web_domain` or `berea_update_web_domain`. The rule must be query-free and cannot use `prefix: true` or `query: true`. For an extensionless endpoint, also set `endpoint: true`. Preserve unrelated rules and supply the current `expected_version` on update. This is not an asset rule or a domain-wide default.
2. Check `berea_list_providers` → `items[id=web].targets[]`. Require the exact requested `xml_profile` and its `xml_profile_source_id` on the selected target. Use the advertised **strict `target_id`**, not the profile source ID, and a fresh request ID. For example, only if v2 is approved and requested, pass these arguments to `berea_submit_import`:

   ```json
   {
     "mode": "ingest",
     "provider_id": "web",
     "target_id": "<advertised target_id>",
     "xml_profile": "jats-inert-v2",
     "request_id": "<fresh request ID>"
   }
   ```

Do not combine the profile with URLs, directory selections, candidates, refresh or figure flags. Omitting `xml_profile` still requests strict XML, even on an eligible target. An explicit `null` is rejected, not treated as omission. Strict XML, v1 and v2 have distinct source, job and cache identities. An existing v1 job or revision stays on v1. Never reuse a request ID across readers.

Pass the returned `job_id` to `berea_get_job`. Check the requested `xml_profile`, XML kind and URL, and that `source_id` matches the advertised `xml_profile_source_id`. After completion, check the same source and the corresponding `reader_version` on `berea_inspect_evidence` for its `revision_id`. No reader fetches external declarations or schedules assets. Treat refusal codes as diagnostics, not a fallback trigger.

## Download an exact original

Use **`berea_create_download_url`** when the client can reach Berea directly. The plugin uses its configured key to mint the link. The downloading client does **not** need a Berea key.

**The returned `url` is a reusable bearer link valid for exactly one hour.** Anyone with it can fetch that file until `expires_at`. Switchboard can save arguments and result summaries in history and pin the full result before filtering or size checks. The URL can also appear in client transcripts. Expiry does not erase those records. Only call the tool where that exposure is acceptable. Otherwise mint privately through Berea's native API, or use native `export_original` for rasters and supplements.

1. Find the exact managed `revision_id` and stored original digest via `berea_inspect_evidence`, `berea_search_evidence` or `berea_discover`. Use the evidence `digest` for a full-resolution image/map or supplementary file (including PDF supplements). For a managed PDF original use **`original_digest`**; the normalized document digest fails with `revision_changed`.
2. Call `berea_create_download_url` with `revision_id`, `digest` (the chosen `sha256:…` pin) and `rendition: "exact-original"` to acknowledge unsanitized publisher bytes. The result includes `url`, `expires_at`, `filename`, `content_type`, `bytes`, `sha256` and provenance, not the file itself.
3. Fetch `url` directly in an HTTP client with a plain GET, **no Authorization header, cookies or redirects**. Stream to private storage and check length and SHA-256 against `bytes`, `sha256` and the original pin before use. Treat the file as untrusted. Do not copy the link into command lines, logs, prompts, tickets or subsequent tool arguments. Mint again if it expires.

Berea must have managed storage and signing enabled (`BEREA_DOWNLOAD_ORIGIN` for local service or `BEREA_FLEET_DOWNLOADS=yes` for the fleet books service). Discovery alone does not prove signing is enabled or the configured download origin is reachable. Signing an existing original does not ingest a source or authorize submitting a query-bearing address.

## How calls work

- **Tools** come from `catalog.json`, Berea's full-mode `tools/list` (name, description, input schema, annotations) embedded at build time. Descriptions end in `[read-only]`, `[write]` or `[write, destructive]` from Berea's annotations. Two operations are not exposed:
  - `read_original` — Berea marks it as an editor-import service capability, not a model browsing tool;
  - `export_original` — its original-byte chunks are at least 64 KiB embedded resources, larger than Switchboard's 50 KB response limit.
- **Never submit query-bearing addresses as Switchboard arguments.** Switchboard may persist tool arguments before the plugin runs, including for calls the plugin rejects, so the guard below does not make a sensitive query URL safe to send. Submit such addresses directly to Berea and afterwards refer to them only by `source_id`, revision or the public `…#query-sha256=<hex>` form. As a backstop, `berea_submit_import` (`urls`) and `berea_inspect_web` (`url`) refuse an address containing `?` before any request to Berea and never echo it. Supplementary files and query pages linked from a captured directory can still be selected through Switchboard with `directory_revision_id` + `link_positions`, because Berea replays the private request itself. Domain rules never contain a query: `query: true` on a rule or asset rule only opts that scope in.
- **Web capabilities and quotas**: gate query identities, endpoint kinds, supplements and asset hosts on `berea_list_providers` (`configuration.query_identities.version`, `endpoint_kinds`, `supplements`, `asset_hosts`) rather than on cached schemas. Its `quotas` list every `web:<domain>` bucket, including the asset-host buckets created with `asset_rules`; change one with `berea_set_acquisition_quota` (`provider: web`, `bucket`, `limit`, `expected_limit`), which bumps the domain's `version`.
- **Arguments** are coerced to the schema's types before sending — `"5"` → `5`, `"true"` → `true`, and JSON strings for object/array parameters (`selector`, `locator`, `region`, `document_identifier`, `entries`, `urls`, `link_positions`, `hosts`, `rules`, `asset_rules`). A plain string for a string array (e.g. one URL) becomes a one-element array. Berea validates everything else and returns its usual `{"error":{"code","message"}}` envelope as a tool error.
- **Transport**: one self-contained JSON-RPC `tools/call` POST per call with `MCP-Protocol-Version: 2025-06-18`; Berea's stateless endpoint needs no `initialize` or session. Both plain JSON and request-scoped SSE responses are accepted. Calls allow up to 120 s.
- **Results**: `data` is Berea's `structuredContent` JSON (falling back to text content). Image content (`preview`, `preview_evidence`) is returned as Switchboard media. Embedded resources become text (text resources) or named media (blobs). Switchboard caps a tool response at 50 KB including media, so larger media is omitted and `media_omitted` explains why; for images it suggests a smaller `region` crop (e.g. `{"x":0,"y":0,"width":0.25,"height":0.25}`) or `berea_create_download_url` for managed originals.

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

The catalog matches Berea `7f8c106` (schema 28; 44 operations, 42 exposed). Deploy the compatible server and schema before releasing and installing the rebuilt plugin. Rediscover the tools after updating.

## Tests

- `cargo test -p berea-wasm` — catalog (exclusions, new rule/asset/supplement schemas), config validation, argument coercion, query-address refusal, provider/quota pass-through, SSE parsing, error mapping, key redaction, embedded resources, media budget.
- `go -C tools/wasm-debug test -run Berea ./...` — the built WASM's real exports against a loopback fixture speaking Berea's MCP dialect, including signed URL forwarding, provider capabilities, quota edits, domain rules, supplement discovery and link selection, and refusals that never reach Berea (build with `RUSTFLAGS='-C link-arg=--allow-undefined' cargo build --target wasm32-wasip1 --release` first).
- `plugins/berea/scripts/local-berea.sh <berea-checkout> <rev> test` — the built WASM against a real offline Berea (see above): catalog freshness against the served `tools/list`, isolated HTML and XML parsing, exact DOI lookup with coverage and conflicts, scoped inspection, sanitized asset observations, XML link selection, a signed one-hour download of a generated CSV larger than 50 KB (unauthenticated GET, byte and hash comparison, stale pin refusal), list_providers capabilities and quotas, create/get/update/delete of a domain with query, endpoint and asset-host rules through Berea's real registry, `set_acquisition_quota` including a stale edit, supplement `discover`/`search_evidence` filters, a reference-mode supplement selection, refusals and a wrong key. An additional test binary uses Berea's real registry, queue, worker and isolated reader with an in-memory publisher transport. It checks profile eligibility, version mismatches, unchanged jobs and strict refusal. Synthetic fixtures cover v1 acceptance of the original article and v2-only acceptance of a variant with an inert processing instruction. Requires PostgreSQL server binaries, unprivileged user namespaces and Berea's Linux/amd64 reader sandbox; skipped by the plain `go test`.
