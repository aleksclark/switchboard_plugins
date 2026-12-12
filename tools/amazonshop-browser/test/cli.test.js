import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmod, mkdtemp, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

test('initialization is private, refuses existing directories and never accepts a profile path', async t => {
  const home = await mkdtemp(join(tmpdir(), 'amazonshop-init-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const root = join(home, '.switchboard-amazonshop');
  const cli = fileURLToPath(new URL('../cli.js', import.meta.url));
  const run = (...args) => spawnSync(process.execPath, [cli, ...args], {
    env: { HOME: home, PLAYWRIGHT_BROWSERS_PATH: join(home, 'no-browsers') }, timeout: 5000,
  });
  assert.equal(run('init', home).status, 1);
  assert.equal(run('init').status, 0);
  assert.equal(run('init').status, 1);
  for (const path of [root, join(root, 'profile'), join(root, 'expected.json')]) {
    assert.equal((await stat(path)).mode & 0o077, 0);
  }
  await writeFile(join(root, 'expected.json'), 'PRIVATE-BROKEN-EXPECTATION');
  const failure = run('serve');
  assert.equal(failure.status, 1);
  assert.doesNotMatch(failure.stderr.toString(), /PRIVATE/);
  await chmod(root, 0o755);
  assert.equal(run('serve').status, 1);
});
