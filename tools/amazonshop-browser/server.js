import { randomBytes, timingSafeEqual } from 'node:crypto';
import { once } from 'node:events';
import { createServer } from 'node:http';

const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);

function validItem(item) {
  if (!object(item) || Object.keys(item).length !== 2 || typeof item.asin !== 'string'
      || !/^[A-Z0-9]{10}$/.test(item.asin) || !object(item.variant)) return false;
  const choices = Object.entries(item.variant);
  return choices.length <= 8 && choices.every(([key, value]) => /^[a-z_]{1,35}_name$/.test(key)
    && typeof value === 'string' && value.length > 0 && Buffer.byteLength(value) <= 100
    && value.trim() === value && !/\p{C}/u.test(value));
}

export async function listen(check) {
  const token = randomBytes(32).toString('hex');
  const auth = Buffer.from(`Bearer ${token}`);
  let busy = false;
  const server = createServer({ maxHeaderSize: 4096, requestTimeout: 5000 }, async (req, res) => {
    function end(code, data) {
      res.writeHead(code, { 'Cache-Control': 'no-store', Connection: 'close', 'Content-Type': 'application/json' });
      res.end(data ? JSON.stringify(data) : '{}');
    }
    const supplied = Buffer.from(req.headers.authorization ?? '');
    if (req.headers.host !== `127.0.0.1:${req.socket.localPort}` || 'origin' in req.headers
        || 'sec-fetch-site' in req.headers || supplied.length !== auth.length
        || !timingSafeEqual(supplied, auth)) return end(403);
    if (req.method !== 'POST' || req.url !== '/v1/availability') return end(404);
    if (req.headers['content-type'] !== 'application/json' || !(Number(req.headers['content-length']) <= 2048)) {
      return end(400);
    }
    let item;
    try {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      item = JSON.parse(Buffer.concat(chunks).toString());
      if (!validItem(item)) return end(400);
    } catch {
      return end(400);
    }
    // No queue of stale work, including when an HTTP client disconnects mid-check.
    if (busy) return end(409);
    busy = true;
    try {
      const result = await check(item);
      end(200, { asin: item.asin, observed_at: Math.floor(Date.now() / 1000), ...result });
    } catch {
      end(503);
    } finally {
      busy = false;
    }
  });
  server.maxConnections = 16;
  server.setTimeout(25000);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return { server, credentials: { companion_port: String(server.address().port), companion_token: token } };
}
