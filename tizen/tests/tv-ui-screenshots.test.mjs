// Renders every page of the packaged Samsung Tizen TV `.wgt` app in headless
// Chromium at 1920x1080 over `file://`, checks all 5 UI invariants:
//   1. Unified Android TV Showcase ShellBar on every menu page
//   2. Home focus ring strictly on the cover (never cutting through the title below)
//   3. Clean player-facing Settings wording (no developer/Samsung blurbs)
//   4. Consistent >=5% overscan safe area (left=64, top=36 on 1280x720 canvas)
//   5. Stream page shows zero live numbers unless Stats is enabled
// Saves 6 individual PNGs and stitches all 6 into one 2-column `sheet.png`.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { buildWgt } from '../tools/build.mjs';
import { readZipEntries, verifyWgtBuffer } from '../tools/verify-wgt.mjs';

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

test('all 6 unified Showcase TV pages pass layout/safe-area/wording checks and stitch sheet.png', async (t) => {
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
    const verified = verifyWgtBuffer(readFileSync(wgtPath));
    assert.equal(verified.ok, true, verified.errors.join('; '));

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
        window.webapis = { productinfo: { getDuid: () => 'STUB_DEVICE' } };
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

    await cdp.send('Page.navigate', { url: `${pathToFileURL(indexPath).href}?preview=1&lang=en` });
    await new Promise((r) => setTimeout(r, 350));

    // Verify pasted https://...:47990 URL parsing.
    const parsedHttps = await cdp.eval(`globalThis.NightjarTizenApp.parsePcAddress('https://203.0.113.10:47990')`);
    assert.deepEqual(parsedHttps, { host: '203.0.113.10', httpPort: 47989, httpsPort: 47984 });

    if (SCREENSHOT_DIR) mkdirSync(SCREENSHOT_DIR, { recursive: true });

    const pages = [
      ['home', '01-home.png', 'Library', true],
      ['pcs', '02-pcs.png', 'Living-room PC', true],
      ['apps', '03-apps.png', 'Ocean Explorer', true],
      ['game', '04-game.png', 'Stream settings', true],
      ['settings', '05-settings.png', 'Delay mode', true],
      ['stream', '06-stream.png', 'Return to stream', false],
    ];

    const shotDataUrls = [];

    for (const [pageId, fileName, expectedText, hasHeader] of pages) {
      await cdp.eval(`globalThis.NightjarTizenApp.navigate(${JSON.stringify(pageId)})`);
      await new Promise((r) => setTimeout(r, 150));

      const metrics = await cdp.eval(`(() => {
        const app = document.getElementById('app');
        const header = app.querySelector('header');
        const hr = header ? header.getBoundingClientRect() : null;
        const fx = app.querySelector('.fx');
        const fxRect = fx ? fx.getBoundingClientRect() : null;
        const cap = fx && fx.parentElement ? fx.parentElement.querySelector('.cap') : null;
        const capRect = cap ? cap.getBoundingClientRect() : null;
        return {
          text: app.innerText,
          headerLeft: hr ? Math.round(hr.left) : null,
          headerTop: hr ? Math.round(hr.top) : null,
          headerRightGap: hr ? Math.round(1920 - hr.right) : null,
          navLabels: header ? Array.from(header.querySelectorAll('.tab')).map(t => t.innerText.trim()) : [],
          fxBottom: fxRect ? fxRect.bottom : null,
          capTop: capRect ? capRect.top : null,
        };
      })()`);

      assert.ok(metrics.text.includes(expectedText), `page ${pageId} missing "${expectedText}"`);
      assert.ok(!/experimental/i.test(metrics.text), `page ${pageId} contains forbidden word`);

      if (hasHeader) {
        // Unified ShellBar on every page, exact 5% TV overscan safe area (96px left/right, 54px top on 1920x1080).
        assert.deepEqual(metrics.navLabels, ['Games', 'PCs', 'Settings'], `page ${pageId} must use unified ShellBar`);
        assert.ok(metrics.headerLeft >= 95, `page ${pageId} left margin ${metrics.headerLeft}px < 5% (96px)`);
        assert.ok(metrics.headerTop >= 53, `page ${pageId} top margin ${metrics.headerTop}px < 5% (54px)`);
        assert.ok(metrics.headerRightGap >= 95, `page ${pageId} right margin ${metrics.headerRightGap}px < 5%`);
      }

      if (pageId === 'home') {
        // Focus ring on cover only: title sits cleanly below cover with zero overlap.
        assert.ok(metrics.fxBottom !== null && metrics.capTop !== null);
        assert.ok(metrics.capTop > metrics.fxBottom, `home focus ring (${metrics.fxBottom}) overlaps title (${metrics.capTop})`);
      }

      if (pageId === 'settings') {
        // No developer/Samsung blurbs in Settings.
        assert.ok(!/Samsung TV|Native Engine|48 kHz|PCM/i.test(metrics.text), `settings leaked dev words: ${metrics.text}`);
      }

      if (pageId === 'stream') {
        // No live FPS/ms HUD numbers when Stats is Off (default).
        assert.ok(!/LIVE|5 ms|HEVC HDR/i.test(metrics.text), `stream showed live HUD numbers while Stats is Off: ${metrics.text}`);
      }

      const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
      shotDataUrls.push({ label: pageId, dataUrl: 'data:image/png;base64,' + shot.data });
      if (SCREENSHOT_DIR) {
        writeFileSync(join(SCREENSHOT_DIR, fileName), Buffer.from(shot.data, 'base64'));
      }
    }

    // Stitch all 6 screenshots into one 2-column x 3-row `sheet.png` using Chromium's canvas.
    if (SCREENSHOT_DIR) {
      const sheetB64 = await cdp.eval(`(async () => {
        const items = ${JSON.stringify(shotDataUrls)};
        const cw = 960, ch = 540, pad = 24;
        const canvas = document.createElement('canvas');
        canvas.width = cw * 2 + pad * 3;
        canvas.height = ch * 3 + pad * 4;
        const ctx = canvas.getContext('2d');
        ctx.fillStyle = '#08080c';
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        for (let i = 0; i < items.length; i++) {
          const img = new Image();
          await new Promise((res, rej) => { img.onload = res; img.onerror = rej; img.src = items[i].dataUrl; });
          const col = i % 2;
          const row = Math.floor(i / 2);
          const x = pad + col * (cw + pad);
          const y = pad + row * (ch + pad);
          ctx.drawImage(img, x, y, cw, ch);
          ctx.strokeStyle = 'rgba(255,255,255,0.14)';
          ctx.lineWidth = 2;
          ctx.strokeRect(x, y, cw, ch);
        }
        return canvas.toDataURL('image/png').replace(/^data:image\\/png;base64,/, '');
      })()`);
      writeFileSync(join(SCREENSHOT_DIR, 'sheet.png'), Buffer.from(sheetB64, 'base64'));
    }

    // Verify plain-words Delay mode toggle persists in localStorage.
    await cdp.eval(`globalThis.NightjarTizenApp.navigate('settings')`);
    await cdp.eval(`globalThis.NightjarTizenApp.handleAction('toggle-delay')`);
    assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().settings.delayMode'), 'low');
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
