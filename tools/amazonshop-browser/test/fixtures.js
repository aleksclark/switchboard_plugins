import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, relative } from 'node:path';
import { chromium } from 'playwright-core';
import { readProduct } from '../product.js';

export const expected = {
  greeting: 'Hello, ExampleUser', recipient: 'Deliver to ExamplePerson', destination: 'FixtureCity 00000',
};
export const item = { asin: 'B00000TEST', variant: { color_name: 'Navy', size_name: 'Large' } };
export const offer = { status: 'observed', stock: 'in_stock', seller: 'Fixture Shop', price: '$19.95', delivery: 'Friday, June 12' };
export const header = `<!doctype html><title>Test product</title>
  <span id="nav-link-accountList-nav-line-1">Hello, ExampleUser</span><a id="nav-item-signout">Sign Out</a>
  <span id="glow-ingress-line1">Deliver to ExamplePerson</span><span id="glow-ingress-line2">FixtureCity 00000</span>`;
export const variations = `<div id="twister">
  <div id="variation_color_name"><span class="selection">Navy</span></div>
  <div id="variation_size_name"><span class="selection">Large</span></div></div>`;
export const product = `${header}<div id="dp"><span id="productTitle">Sample product</span>
  <input type="hidden" id="ASIN" name="ASIN" value="B00000TEST">${variations}`;
export const inStock = `${product}<div id="availability">In Stock.</div>
  <div id="corePriceDisplay_desktop_feature_div"><div class="a-price priceToPay"><span class="a-offscreen">$19.95</span></div></div>
  <a id="sellerProfileTriggerId" href="/sp?seller=FIXTURE">Fixture Shop</a>
  <div id="mir-layout-DELIVERY_BLOCK-slot-PRIMARY_DELIVERY_MESSAGE_LARGE">FREE delivery
    <span class="a-text-bold">Friday, June 12</span> to ExamplePerson, FixtureCity 00000</div>
  <script>location.replace('/must-not-run')</script><img src="/must-not-load"></div>`;
export const outOfStock = `${product}<div id="availability">Currently unavailable.</div></div>`;

export async function fixtures(t) {
  const home = await mkdtemp(join(tmpdir(), 'amazonshop-test-'));
  let context;
  t.after(async () => {
    await context?.close();
    await rm(home, { recursive: true, force: true });
  });
  context = await chromium.launchPersistentContext(join(home, 'profile'), {
    // Hosted Ubuntu permits sandboxed user namespaces for its packaged Chrome,
    // not for Playwright's browser downloaded under the runner's home directory.
    channel: process.env.AMAZONSHOP_TEST_CHANNEL === 'chrome' ? 'chrome' : 'chromium',
    headless: true, chromiumSandbox: true,
    javaScriptEnabled: false, serviceWorkers: 'block', acceptDownloads: false,
    // Keep Chromium's Unix singleton socket path short even in a deep worktree.
    env: { HOME: home, TMPDIR: home.length > 55 ? relative(process.cwd(), home) : home, PATH: process.env.PATH },
    args: ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1', '--disable-background-networking'],
  });
  await context.route('**/*', route => route.abort());
  const requests = [];
  const fixture = { html: inStock, requests };
  const local = createServer((req, res) => {
    requests.push(`${req.method} ${req.url}`);
    if (fixture.html === 'reset') return req.socket.destroy();
    if (fixture.html === 'redirect') res.writeHead(302, { location: '/must-not-follow' });
    else res.writeHead(200, { 'Content-Type': 'text/html' });
    res.end(fixture.html);
  });
  local.listen(0, '127.0.0.1');
  await once(local, 'listening');
  t.after(() => local.close());
  const base = `http://127.0.0.1:${local.address().port}`;
  fixture.check = it => readProduct(context, `${base}/dp/${it.asin}`, it, expected);
  return fixture;
}
