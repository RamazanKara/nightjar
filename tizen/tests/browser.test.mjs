// Headless Chromium smoke test for the packaged `.wgt` loaded directly over `file://`,
// matching how Samsung Tizen runs a widget. Injects stub `window.webapis` and
// `window.tizen.tvinputdevice`, verifies Back (keyCode 10009), visibilitychange,
// WebRTC/WebCrypto availability, localStorage round-trip, and a plain `ws://`
// signalling connection (no subprotocol, like `rust/host/webrtc/src/server.rs:399`)
// to a loopback mock server.

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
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

/** Minimal RFC 6455 mock signalling server that echoes no subprotocol and sends `auth-required`. */
function startMockSignalling() {
  const seen = { origins: [], protocols: [] };
  const server = createServer();
  server.on('upgrade', (req, socket) => {
    seen.origins.push(req.headers.origin ?? null);
    seen.protocols.push(req.headers['sec-websocket-protocol'] ?? null);
    const key = req.headers['sec-websocket-key'];
    const accept = createHash('sha1')
      .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest('base64');
    socket.write(
      'HTTP/1.1 101 Switching Protocols\r\n' +
        'Upgrade: websocket\r\n' +
        'Connection: Upgrade\r\n' +
        `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    const payload = Buffer.from(JSON.stringify({ version: 2, type: 'auth-required', nonce: 'test-nonce' }));
    const frame = Buffer.concat([Buffer.from([0x81, payload.length]), payload]);
    socket.write(frame);
    socket.end();
  });
  return new Promise((resolvePromise) => {
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      resolvePromise({ server, port, seen });
    });
  });
}

async function waitForJson(url, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.ok) return await res.json();
    } catch {
      // Browser not listening yet.
    }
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

test('packaged .wgt boots over file:// in headless Chromium with stubbed Tizen APIs', async (t) => {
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

  const mock = await startMockSignalling();
  let proc = null;
  let ws = null;

  try {
    buildWgt({ version: '0.1.0', stageDir: join(temp, 'stage'), outPath: wgtPath });
    for (const entry of readZipEntries(readFileSync(wgtPath))) {
      const target = join(unpacked, entry.name);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, entry.data);
    }
    // Replace the TV-only $WEBAPIS script reference with a stub during desktop browser test.
    const indexPath = join(unpacked, 'index.html');
    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      `<script>
        window.webapis = { productinfo: { getDuid: function () { return 'TESTDUID00000'; } } };
        window.__registeredKeys = [];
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

    const fileUrl = pathToFileURL(indexPath).href;
    await cdp.send('Page.navigate', { url: fileUrl });
    await new Promise((r) => setTimeout(r, 400));

    const exceptions = cdp.events.filter((e) => e.method === 'Runtime.exceptionThrown');
    assert.equal(exceptions.length, 0, JSON.stringify(exceptions));

    const state = await cdp.eval(`(() => {
      const b = globalThis.NightjarTizen;
      const saved = b.saveHost('192.168.1.20');
      const loaded = b.loadSavedHost();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Unidentified', keyCode: 10009, cancelable: true }));
      return {
        state: globalThis.__nightjarTizenState,
        registeredCount: window.__registeredKeys.length,
        saved,
        loaded,
      };
    })()`);

    assert.equal(state.state.ready, true);
    assert.equal(state.state.lastError, null);
    assert.equal(state.state.capabilities.hasWebApis, true);
    assert.equal(state.state.capabilities.hasTizenInput, true);
    assert.equal(state.state.capabilities.hasRtcPeerConnection, true);
    assert.equal(state.state.capabilities.protocol, 'file:');
    assert.ok(state.registeredCount > 0);
    assert.equal(state.state.backCount, 1);
    assert.equal(state.saved, true);
    assert.equal(state.loaded, '192.168.1.20');

    // Verify a widget page loaded from `file://` can open plain `ws://` without subprotocol.
    const msg = await cdp.eval(`new Promise((resolve, reject) => {
      const url = globalThis.NightjarTizen.signalUrlForHost('127.0.0.1:${mock.port}');
      const sock = new WebSocket(url);
      const timer = setTimeout(() => reject(new Error('ws timeout')), 5000);
      sock.onmessage = (e) => { clearTimeout(timer); resolve(JSON.parse(e.data)); };
      sock.onerror = () => { clearTimeout(timer); reject(new Error('ws error')); };
    })`);
    assert.equal(msg.type, 'auth-required');
    assert.equal(msg.nonce, 'test-nonce');
    assert.equal(mock.seen.protocols[0], null);

    // Also run the real compiled nightjar_tizen_wasm.wasm inside headless Chromium
    // with stubbed Samsung `window.tizentvwasm` EMSS objects and verify RTP+FEC playback.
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
          stats,
          sourceLatency: recorded.sources[0].latency,
          sourceRendering: recorded.sources[0].rendering,
          sourceClosed: recorded.sources[0].closed,
          videoMime: recorded.sources[0].tracks[0].cfg.mimeType,
          packets: recorded.packets,
        };
      })()`);

      assert.equal(wasmResult.info.crate, 'nightjar-tizen-wasm');
      assert.equal(wasmResult.sourceLatency, 'latency-mode-ultra-low');
      assert.equal(wasmResult.sourceRendering, 'rendering-mode-media-element');
      assert.equal(wasmResult.sourceClosed, true);
      assert.equal(wasmResult.videoMime, stream.expectedMime);
      assert.equal(wasmResult.stats.frames_submitted, stream.expectedFrames.length);
      assert.equal(wasmResult.stats.fec_recovered_packets, stream.expectedFecRecovered);
      assert.equal(wasmResult.packets.length, stream.expectedFrames.length);
      assert.equal(wasmResult.packets[0].isKeyFrame, true);
      assert.equal(wasmResult.packets[1].isKeyFrame, false);
      assert.equal(wasmResult.packets[2].isKeyFrame, false);
      assert.deepEqual(wasmResult.packets[0].head, [0, 0, 0, 1, 0x67, 0x64]);
    }
  } finally {
    ws?.close();
    proc?.kill('SIGTERM');
    await new Promise((r) => mock.server.close(r));
    rmSync(temp, { recursive: true, force: true });
  }
});
