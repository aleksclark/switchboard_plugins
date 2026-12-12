import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { listen } from '../server.js';
import { fixtures, inStock, item, offer, outOfStock } from './fixtures.js';

const target = new URL('../../../target/', import.meta.url);
const host = fileURLToPath(new URL('local/wasm-debug', target));
const wasm = fileURLToPath(new URL('wasm32-wasip1/release/amazonshop_wasm.wasm', target));
const tool = 'amazonshop_check_availability';

test('wasm-debug -> WASM exports -> authenticated companion -> synthetic local product page', async t => {
  const f = await fixtures(t);
  const { server, credentials } = await listen(f.check);
  t.after(() => server.close());
  async function call(...args) {
    // wasm-debug run uses argv: only ever use the throwaway fixture credentials.
    const { stdout, stderr } = await promisify(execFile)(host, [wasm, ...args], { env: {}, timeout: 30000 });
    assert.equal(stderr, '');
    assert.ok(!stdout.includes(credentials.companion_token));
    assert.doesNotMatch(stdout, /ExampleUser|ExamplePerson|FixtureCity|\b00000\b/);
    return args[0] === 'name' ? stdout.trim() : JSON.parse(stdout);
  }
  assert.equal(await call('name'), 'amazonshop');
  const meta = await call('metadata');
  assert.equal(meta.name, 'amazonshop');
  assert.deepEqual(meta.plain_text_keys, ['companion_port']);
  const tools = await call('tools');
  assert.deepEqual(tools.map(x => x.name), [tool]);
  const args = { asin: item.asin, variant: JSON.stringify(item.variant) };
  const run = (input = args, config = credentials) =>
    call('run', JSON.stringify(config), tool, JSON.stringify(input));
  assert.equal((await run({ ...args, script: 'bad' })).is_error, true);
  assert.equal((await run(args, { ...credentials, companion_token: '0'.repeat(64) })).is_error, true);
  assert.equal(f.requests.length, 0);
  const before = Math.floor(Date.now() / 1000);
  for (const [html, input, expected] of [
    [inStock, args, offer],
    [outOfStock, args, { status: 'observed', stock: 'out_of_stock' }],
    [inStock, { ...args, variant: '{}' }, { status: 'unknown', stock: 'unknown' }],
    [inStock.replace('FixtureCity', 'Elsewhere'), args, { status: 'action_required', stock: 'unknown' }],
  ]) {
    f.html = html;
    const { observed_at, ...data } = JSON.parse((await run(input)).data);
    assert.ok(observed_at >= before && observed_at <= Math.floor(Date.now() / 1000));
    assert.deepEqual(data, {
      asin: item.asin, product_url: `https://www.amazon.com/dp/${item.asin}`,
      price: null, seller: null, delivery: null, ...expected,
    });
    t.diagnostic(`${tool}: ${JSON.stringify({ ...data, observed_at })}`);
  }
  assert.deepEqual(f.requests, Array(4).fill(`GET /dp/${item.asin}`));
});
