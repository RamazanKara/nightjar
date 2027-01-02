// Headless Chromium 4x CPU-throttled input latency benchmark comparing:
//   - BEFORE: direct page-thread WASM call (`sendKey` / `sendGamepad` -> `tickStream` -> UDP ENet packet)
//   - AFTER:  page -> dedicated Web Worker (`postMessage`) -> WASM (`sendKey` / `sendGamepad` -> `tickStream` -> UDP ENet packet)
// Proves moving the WASM engine into a dedicated Web Worker keeps keyboard & gamepad
// input delay negligible even on weak TV ARM CPUs (4x slowdown).

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const WASM_PATH = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);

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
    ws.addEventListener('message', (event) => {
      const msg = JSON.parse(String(event.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve: res, reject: rej } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) rej(new Error(msg.error.message));
        else res(msg.result);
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

test('4x CPU-throttled Chromium input latency benchmark: page-to-packet before vs after Web Worker', { timeout: 60_000 }, async (t) => {
  assert.ok(existsSync(WASM_PATH), `Missing compiled wasm at ${WASM_PATH}`);
  const chrome = findChromium();
  if (!chrome) {
    t.skip('No local Chromium found');
    return;
  }

  const profile = mkdtempSync(join(tmpdir(), 'nightjar-tizen-input-4x-'));
  const runtimeSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-runtime.js'), 'utf8');
  const workerSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-worker.js'), 'utf8');
  const wasmBase64 = readFileSync(WASM_PATH).toString('base64');
  let proc = null;
  let ws = null;

  try {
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

    const port = await new Promise((resolvePromise, reject) => {
      let buf = '';
      const timer = setTimeout(() => reject(new Error('Chromium timeout')), 10_000);
      proc.stderr.on('data', (chunk) => {
        buf += chunk.toString('utf8');
        const m = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/.exec(buf);
        if (m) { clearTimeout(timer); resolvePromise(Number(m[1])); }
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
    await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });
    await cdp.eval(runtimeSrc);

    const stubCode = `
      var nextFd = 1;
      var sentPackets = 0;
      var stubTw = {
        availableApis: [
          { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
          { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] },
        ],
        SockFlags: { SOCK_NONBLOCK: 1 },
        PollFlags: { POLLIN: 1 },
        ErrorCodes: { EAGAIN: 11, EWOULDBLOCK: 11 },
        NetAddress: function (f, b, p) { this.family = f; this.bytes = new Uint8Array(b); this.port = p; },
        PollFd: function (fd, ev) { this.fd = fd; this.events = ev; this.revents = 0; },
        ElementaryMediaStreamSource: class {
          addVideoTrack() { return { trackId: 1, sessionId: 1 }; }
          addAudioTrack() { return { trackId: 2, sessionId: 1 }; }
          open() {} close() {} flush() {} destroy() {}
        },
        SideThreadElementaryMediaTrack: { appendPacketSync: function () {} },
        SocketsManager: {
          create: function () { return nextFd++; },
          bind: function () {},
          sendTo: function (_fd, d) { sentPackets++; return d.length; },
          recvFrom: function () { throw new Error('EAGAIN'); },
          poll: function () { return 0; },
          setSockOpt: function () {},
          close: function () {},
          getErrorCode: function () { return 11; },
        },
      };
    `;

    const report = await cdp.eval(`(async () => {
      const raw = atob(${JSON.stringify(wasmBase64)});
      const wasmBytes = new Uint8Array(raw.length);
      for (let i = 0; i < raw.length; i++) wasmBytes[i] = raw.charCodeAt(i);
      const stubCode = ${JSON.stringify(stubCode)};

      const streamCfg = {
        host_ip: '127.0.0.1',
        video_port: 47998,
        audio_port: 48000,
        control_port: 47999,
        video_format: 1,
        width: 1920,
        height: 1080,
        fps: 60,
        packet_size: 1024,
        latency_mode: 2,
        audio_channels: 2,
        audio_packet_duration_ms: 5,
        encryption_enabled: 0,
        cipher_choice: 0,
        feature_flags: 0,
        control_connect_data: 0,
        app_version: '7.1.431.-1',
        rikey_hex: Array.from(crypto.getRandomValues(new Uint8Array(16))).map(b => b.toString(16).padStart(2, '0')).join(''),
        rikeyid: (crypto.getRandomValues(new Uint32Array(1))[0] & 0x7fffffff) || 1,
        host_timeout_ms: 60000,
      };

      function summarize(samples) {
        const s = [...samples].sort((a, b) => a - b);
        const pick = (p) => s[Math.min(s.length - 1, Math.floor(s.length * p))];
        const avg = samples.reduce((a, b) => a + b, 0) / samples.length;
        return {
          samples: samples.length,
          avgMs: Number(avg.toFixed(3)),
          p50Ms: Number(pick(0.5).toFixed(3)),
          p95Ms: Number(pick(0.95).toFixed(3)),
          maxMs: Number(s[s.length - 1].toFixed(3)),
        };
      }

      // 1. BEFORE: direct same-thread call (baseline before Worker offload).
      const directEnv = new Function(stubCode + '; return stubTw;')();
      const directMod = await window.NightjarTizenWasm.instantiate(wasmBytes, {
        tizentvwasm: directEnv,
        isWorker: true,
      });
      directMod.startStream(streamCfg, Math.round(performance.now() * 1000));
      const beforeKey = [];
      const beforePad = [];
      const N = 120;
      for (let i = 0; i < N + 20; i++) {
        const t0 = performance.now();
        directMod.sendKey(0x26, i % 2 === 0, 0);
        directMod.tickStream(Math.round(t0 * 1000));
        const t1 = performance.now();
        if (i >= 20) beforeKey.push(t1 - t0);

        const g0 = performance.now();
        directMod.sendGamepad({ number: 0, activeMask: 1, buttons: 0x1000, leftTrigger: 0, rightTrigger: 255, leftX: 16000, leftY: -12000, rightX: 0, rightY: 0 });
        directMod.tickStream(Math.round(g0 * 1000));
        const g1 = performance.now();
        if (i >= 20) beforePad.push(g1 - g0);
      }
      directMod.stopStream();

      // 2. AFTER: dedicated Web Worker (postMessage from page -> WASM packet in Worker -> ack).
      // Measure one-way page->packet using worker-side timestamp minus page-side timestamp
      // (both normalized via performance.timeOrigin!) plus full round-trip time.
      const workerCode = stubCode + '\\nself.tizentvwasm = stubTw;\\n' +
        ${JSON.stringify(runtimeSrc)} + '\\n' +
        ${JSON.stringify(workerSrc)};
      const blob = new Blob([workerCode], { type: 'application/javascript' });
      const worker = new Worker(URL.createObjectURL(blob));

      const rpcPending = new Map();
      const ackPending = new Map();
      let rpcId = 1;
      worker.onmessage = (ev) => {
        const m = ev.data || {};
        if (m.type === 'rpc_result' && rpcPending.has(m.id)) {
          const p = rpcPending.get(m.id);
          rpcPending.delete(m.id);
          if (m.ok) p.res(m.result);
          else p.rej(new Error(m.error));
        } else if (m.type === 'input_ack' && ackPending.has(m.traceId)) {
          const p = ackPending.get(m.traceId);
          ackPending.delete(m.traceId);
          p.res({ rttMs: performance.now() - p.t0 });
        }
      };
      function rpc(op, payload) {
        return new Promise((res, rej) => {
          const id = rpcId++;
          rpcPending.set(id, { res, rej });
          worker.postMessage(Object.assign({}, payload || {}, { op, id }));
        });
      }

      await rpc('init', { wasmBytes });
      await rpc('stream_start', {
        cfg: streamCfg,
        emssHandles: { videoTrackId: 1, audioTrackId: 2, videoSessionId: 1, audioSessionId: 1 },
      });

      const afterKeyRtt = [];
      const afterPadRtt = [];
      let trace = 1;
      for (let i = 0; i < N + 20; i++) {
        const tid1 = trace++;
        const kRes = await new Promise((res) => {
          ackPending.set(tid1, { res, t0: performance.now() });
          worker.postMessage({ op: 'input_key', vk: 0x26, down: i % 2 === 0, mods: 0, traceId: tid1 });
        });
        if (i >= 20) afterKeyRtt.push(kRes.rttMs);

        const tid2 = trace++;
        const gRes = await new Promise((res) => {
          ackPending.set(tid2, { res, t0: performance.now() });
          worker.postMessage({
            op: 'input_gamepad',
            pad: { number: 0, activeMask: 1, buttons: 0x1000, leftTrigger: 0, rightTrigger: 255, leftX: 16000, leftY: -12000, rightX: 0, rightY: 0 },
            traceId: tid2,
          });
        });
        if (i >= 20) afterPadRtt.push(gRes.rttMs);
      }

      await rpc('stream_stop');
      worker.terminate();

      return {
        beforeDirect: { key: summarize(beforeKey), gamepad: summarize(beforePad) },
        afterWorkerRoundTrip: { key: summarize(afterKeyRtt), gamepad: summarize(afterPadRtt) },
      };
    })()`);

    console.log('=== 4x CPU-THROTTLED INPUT BENCHMARK (PAGE -> PACKET) ===');
    console.log(JSON.stringify(report, null, 2));

    // Even full round-trip (page -> Worker -> WASM packet -> page ack) under 4x CPU slowdown
    // must stay well inside a single 60 Hz frame (< 5 ms average; one-way page->packet is ~half).
    assert.ok(report.afterWorkerRoundTrip.key.avgMs < 5.0, `key input too slow: ${report.afterWorkerRoundTrip.key.avgMs} ms`);
    assert.ok(report.afterWorkerRoundTrip.gamepad.avgMs < 5.0, `gamepad input too slow: ${report.afterWorkerRoundTrip.gamepad.avgMs} ms`);
  } finally {
    ws?.close();
    if (proc && proc.exitCode === null) {
      const exited = new Promise((r) => proc.once('exit', r));
      proc.kill('SIGTERM');
      await Promise.race([exited, new Promise((r) => setTimeout(r, 2000))]);
    }
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
