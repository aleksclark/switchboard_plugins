import assert from 'node:assert/strict';
import http from 'node:http';
import test from 'node:test';
import { listen } from '../server.js';

const item = { asin: 'B00000TEST', variant: { color_name: 'Navy' } };

async function service(t, check) {
  const { server, credentials } = await listen(check);
  t.after(() => server.close());
  assert.equal(server.address().address, '127.0.0.1');
  return ({ path = '/v1/availability', method = 'POST', headers = {}, data = item } = {}) => {
    const body = JSON.stringify(data);
    return new Promise((resolve, reject) => {
      const req = http.request({
        host: '127.0.0.1', port: credentials.companion_port, path, method,
        headers: {
          'content-type': 'application/json', 'content-length': Buffer.byteLength(body),
          authorization: `Bearer ${credentials.companion_token}`, ...headers,
        },
      }, res => {
        assert.equal(res.headers['access-control-allow-origin'], undefined);
        assert.equal(res.headers['cache-control'], 'no-store');
        res.resume();
        resolve(res.statusCode);
      });
      req.on('error', reject);
      req.end(body);
    });
  };
}

test('reject requests outside the authenticated local product contract before opening a page', async t => {
  let called = false;
  const send = await service(t, () => { called = true; });
  for (const headers of [{ host: 'other' }, { authorization: '' }, { authorization: 'Bearer ' + '0'.repeat(64) },
    { origin: 'null' }, { 'sec-fetch-site': 'cross-site' }]) {
    assert.equal(await send({ headers }), 403);
  }
  assert.equal(await send({ method: 'GET' }), 404);
  assert.equal(await send({ path: '/v1/availability?url=bad' }), 404);
  assert.equal(await send({ headers: { 'content-type': 'text/plain' } }), 400);
  for (const data of [null, {}, { ...item, asin: '../invalid' }, { ...item, variant: [] },
    { ...item, url: 'bad' }, { ...item, variant: { script: 'bad' } }, 'a'.repeat(2049)]) {
    assert.equal(await send({ data }), 400);
  }
  assert.equal(called, false);
});

test('only one page may be open; release after failed check', async t => {
  const started = Promise.withResolvers();
  const release = Promise.withResolvers();
  let calls = 0;
  const send = await service(t, async () => {
    if (++calls === 1) {
      started.resolve();
      await release.promise;
      throw new Error('private');
    }
    return { status: 'unknown', stock: 'unknown' };
  });
  const first = send();
  await started.promise;
  assert.equal(await send(), 409);
  release.resolve();
  assert.equal(await first, 503);
  assert.equal(await send(), 200);
  assert.equal(calls, 2);
});
