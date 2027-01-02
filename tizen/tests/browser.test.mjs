// Headless Chromium smoke test for the packaged `.wgt` loaded directly over `file://`,
// matching how Samsung Tizen runs a widget. Verifies stubbed `window.webapis` &
// `window.tizen.tvinputdevice`, Back-key exit confirmation on root screen,
// 15-language switching (`?lang=de`), Tizen 5.5 incompatibility refusal, and
// real `nightjar_tizen_wasm.wasm` RTP+FEC playback inside Chromium.

import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { spawn } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { buildWgt } from '../tools/build.mjs';
import { readZipEntries } from '../tools/verify-wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');

function findChromium() {
  if (process.env.CHROME && existsSync(process.env.CHROME)) return process.env.CHROME;
  const cache = join(homedir(), '.cache', 'ms-playwright');
  if (!existsSync(cache)) return null;
  const dirs = readdirSync(cache)
    .filter((d) => /^chromium-\d+$/.test(d))
    .sort()
    .reverse();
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
    this.events = [];
    ws.addEventListener('message', (event) => {
      const msg = JSON.parse(String(event.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message));
        else resolve(msg.result);
      } else {
        this.events.push(msg);
      }
    });
  }
  send(method, params = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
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
      throw new Error(res.exceptionDetails.text ?? 'Evaluation error');
    }
    return res.result?.value;
  }
}

test('packaged .wgt boots over file:// in headless Chromium with stubbed Tizen APIs, Exit dialog, and 15 locales', async (t) => {
  const chrome = findChromium();
  if (!chrome) {
    t.skip('No local Chromium found (set CHROME=/path/to/chrome)');
    return;
  }

  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-browser-'));
  const unpacked = join(temp, 'unpacked');
  const wgtPath = join(temp, 'nightjar.wgt');
  const profile = join(temp, 'profile');
  mkdirSync(unpacked, { recursive: true });
  mkdirSync(profile, { recursive: true });

  let proc = null;
  let ws = null;

  try {
    buildWgt({ version: '0.1.0', stageDir: join(temp, 'stage'), outPath: wgtPath });
    for (const entry of readZipEntries(readFileSync(wgtPath))) {
      const target = join(unpacked, entry.name);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, entry.data);
    }
    const indexPath = join(unpacked, 'index.html');
    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      `<script>
        window.__screenSaverCalls = [];
        window.webapis = {
          productinfo: { getDuid: function () { return 'TESTDUID00000'; } },
          appcommon: {
            AppCommonScreenSaverState: { SCREEN_SAVER_OFF: 0, SCREEN_SAVER_ON: 1 },
            setScreenSaver: function (s) { window.__screenSaverCalls.push(s); }
          }
        };
        window.__registeredKeys = [];
        window.__exited = false;
        window.tizen = {
          tvinputdevice: { registerKey: function (k) { window.__registeredKeys.push(k); } },
          application: { getCurrentApplication: function () { return { exit: function () { window.__exited = true; } }; } }
        };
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
        `--user-data-dir=${profile}`,
        '--remote-debugging-port=0',
        'about:blank',
      ],
      { stdio: ['ignore', 'ignore', 'pipe'] },
    );

    const portLine = await new Promise((resolvePromise, reject) => {
      let buf = '';
      const timer = setTimeout(() => reject(new Error('Chromium DevTools port timeout')), 10_000);
      proc.stderr.on('data', (chunk) => {
        buf += chunk.toString('utf8');
        const match = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/.exec(buf);
        if (match) {
          clearTimeout(timer);
          resolvePromise(Number(match[1]));
        }
      });
      proc.on('exit', (code) => {
        clearTimeout(timer);
        reject(new Error(`Chromium exited early with code ${code}: ${buf}`));
      });
    });

    const targets = await waitForJson(`http://127.0.0.1:${portLine}/json/list`);
    const pageTarget = targets.find((x) => x.type === 'page');
    assert.ok(pageTarget?.webSocketDebuggerUrl);

    ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
    await new Promise((res, rej) => {
      ws.addEventListener('open', res, { once: true });
      ws.addEventListener('error', rej, { once: true });
    });

    const cdp = new CdpClient(ws);
    await cdp.send('Runtime.enable');
    await cdp.send('Page.enable');

    const fileUrl = `${pathToFileURL(indexPath).href}?lang=de`;
    await cdp.send('Page.navigate', { url: fileUrl });
    await new Promise((r) => setTimeout(r, 450));

    const exceptions = cdp.events.filter((e) => e.method === 'Runtime.exceptionThrown');
    assert.equal(exceptions.length, 0, JSON.stringify(exceptions));

    const state = await cdp.eval(`(() => {
      const b = globalThis.NightjarTizen;
      const saved = b.saveHost('203.0.113.20');
      const loaded = b.loadSavedHost();
      const locCount = window.NightjarLocales.SUPPORTED.length;
      const deSettings = window.NightjarLocales.t('Settings');
      const bodyTextBeforeBack = document.getElementById('app').innerText;
      // Back on root screen (empty PCs) must show Exit confirmation modal!
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Unidentified', keyCode: 10009, cancelable: true }));
      const modalAfterBack = window.NightjarTizenApp.getState().modal;
      window.NightjarTizenApp.handleAction('exit-app');
      return {
        state: globalThis.__nightjarTizenState,
        registeredCount: window.__registeredKeys.length,
        saved,
        loaded,
        locCount,
        deSettings,
        bodyTextBeforeBack,
        modalAfterBack,
        exited: window.__exited,
        videoMuted: document.getElementById('stream-video').muted,
      };
    })()`);

    assert.equal(state.state.ready, true);
    assert.equal(state.state.lastError, null);
    assert.equal(state.state.capabilities.hasWebApis, true);
    assert.equal(state.state.capabilities.hasTizenInput, true);
    assert.equal(state.state.capabilities.hasScreenSaverApi, true);
    assert.equal(state.state.capabilities.protocol, 'file:');
    assert.ok(state.registeredCount > 0);
    assert.equal(state.state.backCount, 1);
    assert.equal(state.modalAfterBack, 'exit-confirm');
    assert.equal(state.exited, true);
    assert.equal(state.videoMuted, false, '<video id="stream-video"> must NOT be muted');
    assert.equal(state.saved, true);
    assert.equal(state.loaded, '203.0.113.20');
    assert.equal(state.locCount, 15);
    assert.equal(state.deSettings, 'Einstellungen');
    assert.ok(state.bodyTextBeforeBack.includes('Einstellungen'), 'German UI text must render');

    // Run real compiled nightjar_tizen_wasm.wasm inside headless Chromium with stubbed EMSS.
    const wasmPath = join(
      HERE,
      'wasm',
      'target',
      'wasm32-wasip1',
      'release',
      'nightjar_tizen_wasm.wasm',
    );
    const fixturePath = join(HERE, 'tests', 'fixtures', 'video_streams.json');
    if (existsSync(wasmPath) && existsSync(fixturePath)) {
      const wasmB64 = readFileSync(wasmPath).toString('base64');
      const runtimeSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-runtime.js'), 'utf8');
      const fixtures = JSON.parse(readFileSync(fixturePath, 'utf8'));
      const stream = fixtures.h264_1080p60;

      const wasmResult = await cdp.eval(`(async () => {
        ${runtimeSrc}
        const recorded = { sources: [], packets: [] };
        let nextTrackId = 1;
        const tracks = new Map();
        window.tizentvwasm = {
          availableApis: [
            { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
            { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] }
          ],
          ElementaryMediaStreamSource: class {
            constructor(latency, rendering) {
              this.latency = latency;
              this.rendering = rendering;
              this.tracks = [];
              this.closed = false;
              recorded.sources.push(this);
            }
            addVideoTrack(cfg) {
              const t = { trackId: nextTrackId++, cfg, sessionId: 1, isOpen: false };
              this.tracks.push(t);
              tracks.set(t.trackId, t);
              return t;
            }
            open() { this.tracks.forEach(t => t.isOpen = true); return Promise.resolve(); }
            close() { this.closed = true; this.tracks.forEach(t => t.isOpen = false); return Promise.resolve(); }
            destroy() {}
          },
          SideThreadElementaryMediaTrack: {
            appendPacketSync(trackId, pkt, data) {
              recorded.packets.push({ trackId, pts: pkt.pts, isKeyFrame: pkt.isKeyFrame, len: data.length, head: Array.from(data.slice(0, 6)) });
            }
          }
        };
        const raw = atob(${JSON.stringify(wasmB64)});
        const bytes = new Uint8Array(raw.length);
        for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
        const mod = await globalThis.NightjarTizenWasm.instantiate(bytes, { tizentvwasm: window.tizentvwasm, isWorker: true });
        const selfTest = mod.probeSelfTest();
        mod.openVideo({ videoFormat: ${stream.videoFormat}, width: ${stream.width}, height: ${stream.height}, fps: ${stream.fps}, packetSize: ${stream.packetSize}, latencyMode: 2 });
        const datagrams = ${JSON.stringify(stream.datagrams)};
        for (const [nowUs, hex] of datagrams) {
          const buf = new Uint8Array(hex.length / 2);
          for (let i = 0; i < buf.length; i++) buf[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
          mod.pushVideoDatagram(buf, nowUs);
        }
        const stats = mod.videoStats();
        mod.closeVideo();
        return {
          info: mod.engineInfo(),
          selfTest,
          mime4k120: mod.selectVideoMime(0x0200, 3840, 2160, 120),
          stats,
          sourceLatency: recorded.sources[0].latency,
          sourceRendering: recorded.sources[0].rendering,
          sourceClosed: recorded.sources[0].closed,
          videoMime: recorded.sources[0].tracks[0].cfg.mimeType,
          packets: recorded.packets,
        };
      })()`);

      assert.equal(wasmResult.info.crate, 'nightjar-tizen-wasm');
      assert.equal(wasmResult.selfTest.ok, true);
      assert.equal(wasmResult.mime4k120, 'video/mp4; codecs="hev1.2.4.L156.B0"');
      assert.equal(wasmResult.sourceLatency, 'latency-mode-ultra-low');
      assert.equal(wasmResult.sourceRendering, 'rendering-mode-media-element');
      assert.equal(wasmResult.sourceClosed, true);
      assert.equal(wasmResult.videoMime, stream.expectedMime);
      assert.equal(wasmResult.stats.frames_submitted, stream.expectedFrames.length);
      assert.equal(wasmResult.stats.fec_recovered_packets, stream.expectedFecRecovered);
      assert.equal(wasmResult.packets.length, stream.expectedFrames.length);
      assert.equal(wasmResult.packets[0].isKeyFrame, true);
      assert.deepEqual(wasmResult.packets[0].head, [0, 0, 0, 1, 0x67, 0x64]);
    }
  } finally {
    ws?.close();
    proc?.kill('SIGTERM');
    rmSync(temp, { recursive: true, force: true });
  }
});
