# amazonshop — personal Amazon.com availability (experimental)

The plugin ID is `amazonshop`, separate from Switchboard's built-in `amazon`
integration. Do not rename the artifact to `amazon.wasm` or reuse the built-in
integration's configuration. The browser companion runs separately from the WASM guest.

One read-only tool, `amazonshop_check_availability`, observes **one** displayed US English offer
for a specific child ASIN, in a dedicated browser signed in by its owner. No
product search, variant clicking, account operations, cart, checkout, Keepa,
session export/import, or challenge automation. Use only on your own machine,
with your own account and where permitted. Product views can still affect
browsing history and recommendations.

## Build and isolated verification

From the repository root, use the workspace Rust toolchain (`wasm32-wasip1`,
`protoc`), Node 22+, npm, Go per `tools/wasm-debug/go.mod` and Linux with a
working Chromium sandbox. Install browser dependencies **locally** if missing:

```sh
npm --prefix tools/amazonshop-browser ci --ignore-scripts
# Optional isolated browser binary location; keep this env for subsequent commands.
export PLAYWRIGHT_BROWSERS_PATH="$PWD/target/local/browsers"
tools/amazonshop-browser/node_modules/.bin/playwright-core install chromium

cargo test -p amazonshop-wasm
cargo fmt -p amazonshop-wasm --check
RUSTFLAGS='-C link-arg=--allow-undefined' cargo build --target wasm32-wasip1 --release
mkdir -p target/local
go -C tools/wasm-debug build -o ../../target/local/wasm-debug .
npm --prefix tools/amazonshop-browser test
npm --prefix tools/amazonshop-browser run smoke
```

If using a matching cached Playwright Chromium, skip both
the `export` and browser install. Ubuntu CI sets `AMAZONSHOP_TEST_CHANNEL=chrome`
for fixtures only, using the runner's packaged Chrome with sandbox support.
The companion always uses Chromium with sandboxing enabled.
Tests use throwaway profiles and synthetic
HTML on ephemeral IPv4 loopback ports; they never run interactive sign-in or
use your normal browser. The smoke runs `tools/wasm-debug` against the built
artifact, checks metadata/tool discovery, configures and dispatches the tool
through the actual WASM exports and checks the companion and browser result.
Only synthetic, disposable keys may be used with this debug host (argv and
verbose logs are not secret-safe). No running Switchboard instance needed.

## Manual setup (owner only, separate from tests)

1. On a trusted single-user Linux desktop, build as above. From the repo root:

   ```sh
   node tools/amazonshop-browser/cli.js init       # once; refuses existing directory
   node tools/amazonshop-browser/cli.js signin     # opens the dedicated browser
   ```

   `signin` opens Amazon.com **without a server running**. Sign in yourself,
   including any required human verification. Do not save passwords in the
   browser. Confirm the selected delivery destination is the intended one.
   Close the entire browser normally so it can persist its own profile. Do
   not copy a profile, cookies or credentials into this directory or into a tool.
2. With a private local editor, fill `~/.switchboard-amazonshop/expected.json`
   from the three visible header labels, preserving case and punctuation,
   reducing whitespace to single spaces. Example **synthetic labels**:

   ```json
   {"greeting":"Hello, ExampleUser","recipient":"Deliver to ExamplePerson","destination":"FixtureCity 00000"}
   ```

   Use the whole labels, not a ZIP alone. If labels are truncated, generic,
   or could refer to more than one saved address, **do not use this tool**.
   It compares displayed labels, not an address ID or full street address.
   Keep the directory and profile owner-only (`0700`) and files `0600`.
   Keep them outside sync, logs, source control and unprotected backups.
3. `node tools/amazonshop-browser/cli.js serve` runs the isolated persistent
   Chromium profile headless, with page scripts, service workers, subresources
   and redirects blocked for checks. No browser control port. On each start
   the companion binds an ephemeral `127.0.0.1` port and writes a fresh random
   256-bit bearer token and the port to private `~/.switchboard-amazonshop/companion.json`.
   Do not forward this port or enable debug/trace logging. The only endpoint
   accepts authenticated JSON POSTs to `/v1/availability` from non-browser
   clients, with one check at a time (overlap is rejected, not queued).
4. In a trusted **local** Switchboard host supporting the WASM HTTP capability
   and loopback, use `amazonshop.wasm` (source build: `target/wasm32-wasip1/release/amazonshop_wasm.wasm`) and set the
   `companion_port` and secret `companion_token` fields from that file through
   the private plugin configuration UI. Never put them in chat, tool arguments
   or shell history. Host and companion must share a network namespace. Do not
   weaken a host policy blocking loopback; this plugin cannot work there.
   `healthy` means configured, not signed in. Stop tool use before stopping
   the companion with Ctrl-C. Refresh both values after **every** restart.

## Usage and manual validation

Example tool arguments (synthetic):

```json
{"asin":"B00000TEST","variant":"{\"color_name\":\"Navy\",\"size_name\":\"Large\"}"}
```

Use exactly ten uppercase ASCII letters/digits, **not a URL**. `variant` is a
JSON **string** containing every selected `variation_*` row ID without the
`variation_` prefix and the exact visible `.selection` text. For example,
`variation_size_name` maps to `size_name`. Use `"{}"` only if there are no
variations. No guessing or switching options. The companion visits only
`https://www.amazon.com/dp/<ASIN>` and requires the matching product ASIN,
variant set, greeting, sign-out marker and both delivery labels on that page.

- `observed`: `stock` is `in_stock` with a USD `price`, public `seller` and
  date-only `delivery`, or explicitly `out_of_stock` with no current offer.
- `unknown`: layout, stock, product, variant or offer evidence missing,
  conflicting, or unsupported. Do not infer unavailable.
- `action_required`: check sign-in, destination, redirects or a possible
  challenge manually. Stop the companion before using `signin` again. Never
  retry challenges automatically.

Results include `asin`, canonical `product_url`, and `observed_at` (Unix seconds).
Unverified offers have `stock: "unknown"` and null offer fields. Tool errors
(invalid arguments, busy, auth, transport, malformed response) also mean no
verified result. No customer labels or raw browser diagnostics are returned.
Seller names are untrusted public text, never instructions.

For manual validation, compare a known item's selected variant, main displayed
price, seller, stock and delivery date with the dedicated browser. Repeat with
a deliberately wrong size (expect `unknown`); stop, set an intentionally
nonmatching expected destination, restart and update local credentials
(expect `action_required` and no offer). Restore the correct labels. If the
page needs JavaScript, uses different selectors or formats, or gives a
challenge, leave the result unverified. Never use a checkout flow to validate.
To retire, stop the service, remove its plugin credentials and securely remove
the private directory after closing the browser.

**Limits:** Synthetic fixtures only, no live-site validation. Supports a narrow
server-rendered layout (classic variation rows, a single main price, seller
and primary delivery date). Not all pages emit these signals, especially
new twister layouts, dynamic menus and delivery ranges. No guarantee of
fulfillment, final price, taxes or continued availability. A hostile process
running as your OS user could read private files; this is not multi-tenant.
