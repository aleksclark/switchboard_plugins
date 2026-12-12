import { lstat, mkdir, readFile, unlink, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright-core';
import { readProduct, validExpectation } from './product.js';
import { listen } from './server.js';

process.umask(0o077);
const root = join(homedir(), '.switchboard-amazonshop');
const profile = join(root, 'profile');
const expectation = join(root, 'expected.json');
const keys = join(root, 'companion.json');

async function requirePrivate(path, directory) {
  const stat = await lstat(path);
  if (!(directory ? stat.isDirectory() : stat.isFile()) || stat.uid !== process.getuid()
      || (stat.mode & 0o077)) throw new Error();
}

async function main(command) {
  if (process.argv.length !== 3 || !['init', 'signin', 'serve'].includes(command)) {
    console.error('Usage: node cli.js init|signin|serve');
    process.exitCode = 1;
    return;
  }
  if (command === 'init') {
    // Never adopt a pre-existing directory or a user-selected profile.
    await mkdir(root);
    await mkdir(profile);
    await writeFile(expectation, '{"greeting":"", "recipient":"", "destination":""}\n', { flag: 'wx' });
    console.log('Dedicated profile initialized. Follow the README for interactive sign-in.');
    return;
  }
  await requirePrivate(root, true);
  await requirePrivate(profile, true);
  await requirePrivate(expectation, false);
  const interactive = command === 'signin';
  const expected = JSON.parse(await readFile(expectation, 'utf8'));
  if (!interactive && !validExpectation(expected)) throw new Error();
  const context = await chromium.launchPersistentContext(profile, {
    channel: 'chromium', chromiumSandbox: true, headless: !interactive,
    // Keep normal browser safeguards in the profile used for interactive sign-in.
    ignoreDefaultArgs: ['--password-store=basic', '--use-mock-keychain', '--disable-popup-blocking',
      '--unsafely-disable-devtools-self-xss-warnings'],
    javaScriptEnabled: interactive, serviceWorkers: 'block', acceptDownloads: false,
    handleSIGINT: false, handleSIGTERM: false, handleSIGHUP: false,
  });
  for (const signal of ['SIGTERM', 'SIGINT', 'SIGHUP']) {
    process.once(signal, () => context.close().catch(() => {}));
  }
  try {
    const closed = context.waitForEvent('close', { timeout: 0 });
    if (interactive) {
      console.log('Sign in manually, confirm destination, then close the browser. No server is running.');
      await context.pages()[0].goto('https://www.amazon.com/', { waitUntil: 'domcontentloaded' });
      await closed;
      return;
    }
    // No other pages or subresources, even on navigation errors. Only readProduct
    // can handle the initial document of its own fresh page.
    await context.route('**/*', route => route.abort());
    const { server, credentials } = await listen(item =>
      readProduct(context, `https://www.amazon.com/dp/${item.asin}`, item, expected));
    try {
      await unlink(keys).catch(error => { if (error.code !== 'ENOENT') throw error; });
      await writeFile(keys, JSON.stringify(credentials), { flag: 'wx' });
      console.log('Ready. Use the new private companion.json values. Ctrl-C to stop.');
      await closed;
    } finally {
      server.close();
      await unlink(keys);
    }
  } finally {
    await context.close();
  }
}

main(process.argv[2]).catch(() => {
  console.error('Amazonshop companion stopped. Check initialization, private permissions, expected.json, and browser availability.');
  process.exitCode = 1;
});
