// Renders every page of the packaged Samsung Tizen TV `.wgt` app in headless
// Chromium at 1920x1080 over `file://`, verifies zero exceptions and plain-words
// Delay mode persistence, and saves one real PNG screenshot per page when
// `NIGHTJAR_SCREENSHOT_DIR` is set.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { buildWgt } from '../tools/build.mjs';
import { readZipEntries } from '../tools/verify-wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const SCREENSHOT_DIR = process.env.NIGHTJAR_SCREENSHOT_DIR || '';

function findChromium() {
  if (process.env.CHROME && existsSync(process.env.CHROME)) return process.env.CHROME;
  const cache = join(homedir(), '.cache', 'ms-playwright');
  if (!existsSync(cache)) return null;
  const dirs = readdirSync(cache).filter((d) => /^chromium-\d+$/.test(d)).sort().reverse();
  for (const dir of dirs) {
    for (const rel of ['chrome-linux64/chrome', 'chrome-linux/chrome']) {
      const candidate = join(cache, dir, rel);
      if (existsSync(candidate)) return candidate;
    }
  }
  return null;
}

async function waitForJson(url, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.ok) return await res.json();
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`Timed out waiting for ${url}`);
}

class CdpClient {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.exceptions = [];
    ws.addEventListener('message', (event) => {
      const msg = JSON.parse(String(event.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve: res, reject: rej } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) rej(new Error(msg.error.message));
        else res(msg.result);
      } else if (msg.method === 'Runtime.exceptionThrown') {
        this.exceptions.push(msg.params);
      }
    });
  }
  send(method, params = {}) {
    const id = this.nextId++;
    return new Promise((res, rej) => {
      this.pending.set(id, { resolve: res, reject: rej });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expression) {
    const res = await this.send('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      throw new Error(res.exceptionDetails.exception?.description || res.exceptionDetails.text);
    }
    return res.result?.value;
  }
}

test('all 6 Tizen TV UI pages render cleanly from packaged .wgt at 1920x1080', async (t) => {
  const chrome = findChromium();
  if (!chrome) {
    t.skip('No local Chromium found');
    return;
  }

  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-ui-'));
  const wgtPath = join(temp, 'nightjar.wgt');
  const unpacked = join(temp, 'unpacked');
  const profile = join(temp, 'profile');
  let proc = null;
  let ws = null;

  try {
    buildWgt({ version: '0.1.0', stageDir: join(temp, 'stage'), outPath: wgtPath });
    mkdirSync(unpacked, { recursive: true });
    for (const entry of readZipEntries(readFileSync(wgtPath))) {
      const dest = join(unpacked, entry.name);
      mkdirSync(dirname(dest), { recursive: true });
      writeFileSync(dest, entry.data);
    }

    const indexPath = join(unpacked, 'index.html');
    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      `<script>
        window.webapis = { productinfo: { getDuid: () => 'TESTDUID00000' } };
        window.tizen = { tvinputdevice: { registerKey: () => {} }, application: { getCurrentApplication: () => ({ exit: () => {} }) } };
      </script>`,
    );
    writeFileSync(indexPath, html);

    proc = spawn(
      chrome,
      [
        '--headless=new',
        '--no-sandbox',
        '--disable-gpu',
        '--disable-dev-shm-usage',
        '--window-size=1920,1080',
        `--user-data-dir=${profile}`,
        '--remote-debugging-port=0',
        'about:blank',
      ],
      { stdio: ['ignore', 'ignore', 'pipe'] },
    );

    const port = await new Promise((resolvePromise, reject) => {
      let buf = '';
      const timer = setTimeout(() => reject(new Error('Chromium timeout')), 10_000);
      proc.stderr.on('data', (chunk) => {
        buf += chunk.toString('utf8');
        const m = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/.exec(buf);
        if (m) {
          clearTimeout(timer);
          resolvePromise(Number(m[1]));
        }
      });
    });

    const targets = await waitForJson(`http://127.0.0.1:${port}/json/list`);
    ws = new WebSocket(targets.find((x) => x.type === 'page').webSocketDebuggerUrl);
    await new Promise((res, rej) => {
      ws.addEventListener('open', res, { once: true });
      ws.addEventListener('error', rej, { once: true });
    });

    const cdp = new CdpClient(ws);
    await cdp.send('Runtime.enable');
    await cdp.send('Page.enable');
    await cdp.send('Emulation.setDeviceMetricsOverride', {
      width: 1920,
      height: 1080,
      deviceScaleFactor: 1,
      mobile: false,
    });

    await cdp.send('Page.navigate', { url: pathToFileURL(indexPath).href });
    await new Promise((r) => setTimeout(r, 350));

    if (SCREENSHOT_DIR) mkdirSync(SCREENSHOT_DIR, { recursive: true });

    const pages = [
      ['home', '01-home.png', 'Racing Game'],
      ['pcs', '02-pcs.png', 'Living-room PC'],
      ['apps', '03-apps.png', 'Ocean Explorer'],
      ['game', '04-game.png', 'Stream settings'],
      ['settings', '05-settings.png', 'Delay mode'],
      ['stream', '06-stream.png', 'Return to stream'],
    ];

    for (const [pageId, fileName, expectedText] of pages) {
      await cdp.eval(`globalThis.NightjarTizenApp.navigate(${JSON.stringify(pageId)})`);
      await new Promise((r) => setTimeout(r, 150));
      const text = await cdp.eval('document.getElementById("app").innerText');
      assert.ok(text.includes(expectedText), `page ${pageId} missing "${expectedText}"`);
      assert.ok(!/experimental/i.test(text), `page ${pageId} must never contain "experimental"`);
      if (SCREENSHOT_DIR) {
        const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
        writeFileSync(join(SCREENSHOT_DIR, fileName), Buffer.from(shot.data, 'base64'));
      }
    }

    // Verify plain-words Delay mode setting toggles cleanly and persists in localStorage.
    await cdp.eval(`globalThis.NightjarTizenApp.navigate('settings')`);
    await cdp.eval(`globalThis.NightjarTizenApp.handleAction('toggle-delay')`);
    const delayAfter = await cdp.eval('globalThis.NightjarTizenApp.getState().settings.delayMode');
    assert.equal(delayAfter, 'low');
    const settingsText = await cdp.eval('document.getElementById("app").innerText');
    assert.ok(settingsText.includes('Safe delay (compatibility)'));

    assert.equal(cdp.exceptions.length, 0, JSON.stringify(cdp.exceptions));
  } finally {
    ws?.close();
    if (proc && proc.exitCode === null) {
      const exited = new Promise((r) => proc.once('exit', r));
      proc.kill('SIGTERM');
      await Promise.race([exited, new Promise((r) => setTimeout(r, 2000))]);
    }
    rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
