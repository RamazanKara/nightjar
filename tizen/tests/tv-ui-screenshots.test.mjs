// Renders every page of the packaged Samsung Tizen TV `.wgt` app in headless
// Chromium at 1920x1080 over `file://`, checks all 5 UI invariants:
//   1. Unified Android TV Showcase ShellBar on every menu page
//   2. Home focus ring strictly on the cover (never cutting through the title below)
//   3. Clean player-facing Settings wording (no developer/Samsung blurbs)
//   4. Consistent >=5% overscan safe area (left=64, top=36 on 1280x720 canvas)
//   5. Stream page shows zero live numbers unless Stats is enabled
// Saves 6 individual PNGs and stitches all 6 into one 2-column `sheet.png`.

import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { buildWgt } from '../tools/build.mjs';
import { verifyWgtBuffer } from '../tools/verify-wgt.mjs';
import {
  buildStrictBrowserTizenScript,
  launchChromium,
  sleep,
  unpackWgtToDir,
} from './test-harness.mjs';

const SCREENSHOT_DIR = process.env.NIGHTJAR_SCREENSHOT_DIR || '';

test('all 6 unified Showcase TV pages pass layout/safe-area/wording checks and stitch sheet.png', async (t) => {
  const browser = await launchChromium({ windowSize: '1920,1080' });
  if (!browser) {
    t.skip('No local Chromium found');
    return;
  }

  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-ui-'));
  const wgtPath = join(temp, 'nightjar.wgt');
  const unpacked = join(temp, 'unpacked');

  try {
    buildWgt({ version: '0.1.0', stageDir: join(temp, 'stage'), outPath: wgtPath });
    const verified = verifyWgtBuffer(readFileSync(wgtPath));
    assert.equal(verified.ok, true, verified.errors.join('; '));

    const { map } = unpackWgtToDir(wgtPath, unpacked);
    const indexPath = join(unpacked, 'index.html');
    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      `<script>${buildStrictBrowserTizenScript({
        configXml: map.get('config.xml').toString('utf8'),
        includeEmss: false,
      })}</script>`,
    );
    writeFileSync(indexPath, html);

    const { cdp } = browser;
    await cdp.send('Page.navigate', { url: `${pathToFileURL(indexPath).href}?preview=1&lang=en` });
    await sleep(350);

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
      await sleep(150);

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
        assert.deepEqual(metrics.navLabels, ['Games', 'PCs', 'Settings'], `page ${pageId} must use unified ShellBar`);
        assert.ok(metrics.headerLeft >= 95, `page ${pageId} left margin ${metrics.headerLeft}px < 5% (96px)`);
        assert.ok(metrics.headerTop >= 53, `page ${pageId} top margin ${metrics.headerTop}px < 5% (54px)`);
        assert.ok(metrics.headerRightGap >= 95, `page ${pageId} right margin ${metrics.headerRightGap}px < 5%`);
      }
      if (pageId === 'home') {
        assert.ok(metrics.fxBottom !== null && metrics.capTop !== null && metrics.capTop > metrics.fxBottom);
      }
      if (pageId === 'settings') {
        assert.ok(!/Samsung TV|Native Engine|48 kHz|PCM/i.test(metrics.text), `settings leaked dev words: ${metrics.text}`);
      }
      if (pageId === 'stream') {
        assert.ok(!/LIVE|5 ms|HEVC HDR/i.test(metrics.text), `stream showed live HUD numbers while Stats is Off: ${metrics.text}`);
      }

      const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
      shotDataUrls.push({ label: pageId, dataUrl: 'data:image/png;base64,' + shot.data });
      if (SCREENSHOT_DIR) writeFileSync(join(SCREENSHOT_DIR, fileName), Buffer.from(shot.data, 'base64'));
    }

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
          const x = pad + (i % 2) * (cw + pad);
          const y = pad + Math.floor(i / 2) * (ch + pad);
          ctx.drawImage(img, x, y, cw, ch);
          ctx.strokeStyle = 'rgba(255,255,255,0.14)';
          ctx.lineWidth = 2;
          ctx.strokeRect(x, y, cw, ch);
        }
        return canvas.toDataURL('image/png').replace(/^data:image\\/png;base64,/, '');
      })()`);
      writeFileSync(join(SCREENSHOT_DIR, 'sheet.png'), Buffer.from(sheetB64, 'base64'));
    }

    await cdp.eval(`globalThis.NightjarTizenApp.navigate('settings')`);
    await cdp.eval(`globalThis.NightjarTizenApp.handleAction('toggle-delay')`);
    assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().settings.delayMode'), 'low');
    assert.equal(cdp.exceptions.length, 0, JSON.stringify(cdp.exceptions));
  } finally {
    await browser.close();
    rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
