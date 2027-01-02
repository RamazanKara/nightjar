// Tests for the two-minute Samsung TV Tester Kit probe package:
// builds the unsigned probe .wgt, validates INSTRUCTIONS.txt (10 plain lines),
// runs the unpacked probe in headless Chromium over file:// with stubbed tizentvwasm,
// and verifies the generated report contains zero personal data.

import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { spawn } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { buildProbeWgt } from '../tools/build-probe.mjs';
import { readZipEntries } from '../tools/verify-wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');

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
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message));
        else resolve(msg.result);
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
    if (res.exceptionDetails) throw new Error(res.exceptionDetails.text ?? 'Eval error');
    return res.result?.value;
  }
}

test('tester kit INSTRUCTIONS.txt has exactly 10 plain lines and no personal data', () => {
  const text = readFileSync(join(HERE, 'probe', 'INSTRUCTIONS.txt'), 'utf8').trim();
  const lines = text.split('\n');
  assert.equal(lines.length, 10);
  assert.ok(!/experimental/i.test(text));
  assert.ok(!/192\.168\.|10\.0\.|DUID[A-Z0-9]{6}/i.test(text));
});

test('probe .wgt builds cleanly, omits use.game.mode, and produces a redacted report in Chromium', async (t) => {
  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-probe-'));
  const wgtPath = join(temp, 'nightjar-tizen-probe.wgt');
  const unpacked = join(temp, 'unpacked');
  const profile = join(temp, 'profile');
  let proc = null;
  let ws = null;

  try {
    const built = buildProbeWgt({
      version: '0.1.0',
      stageDir: join(temp, 'stage'),
      outPath: wgtPath,
    });
    const entries = readZipEntries(readFileSync(wgtPath));
    assert.equal(entries[0].name, 'config.xml');
    const configXml = entries[0].data.toString('utf8');
    assert.ok(configXml.includes('ntjrProbe0.NightjarProbe'));
    assert.ok(configXml.includes('http://tizen.org/privilege/filesystem.read'));
    assert.ok(configXml.includes('http://tizen.org/privilege/filesystem.write'));
    assert.ok(configXml.includes('http://developer.samsung.com/privilege/network.public'));
    assert.ok(!configXml.includes('use.game.mode'), 'probe must not force Game Mode on Tizen 9/10');
    assert.ok(entries.some((e) => e.name === 'probe.js'));
    assert.ok(entries.some((e) => e.name === 'probe-worker.js'));
    assert.ok(built.bundledWasm, 'expected built nightjar_tizen_wasm.wasm bundled into probe');

    // Verify verifyWgtBuffer accepts the probe .wgt cleanly (including M69 & privacy checks).
    const { verifyWgtBuffer } = await import('../tools/verify-wgt.mjs');
    const verified = verifyWgtBuffer(readFileSync(wgtPath));
    assert.equal(verified.ok, true, verified.errors.join('; '));

    const chrome = findChromium();
    if (!chrome) {
      t.skip('No local Chromium found');
      return;
    }

    mkdirSync(unpacked, { recursive: true });
    let wasmBase64 = '';
    let runtimeSrc = '';
    let probeWorkerSrc = '';
    for (const entry of entries) {
      const dest = join(unpacked, entry.name);
      mkdirSync(dirname(dest), { recursive: true });
      writeFileSync(dest, entry.data);
      if (entry.name === 'nightjar_tizen_wasm.wasm') wasmBase64 = entry.data.toString('base64');
      if (entry.name === 'tizen-wasm-runtime.js') runtimeSrc = entry.data.toString('utf8');
      if (entry.name === 'probe-worker.js') probeWorkerSrc = entry.data.toString('utf8');
    }

    const workerBootstrap = `
      self.tizentvwasm = {
        SockFlags: { SOCK_NONBLOCK: 1 },
        PollFlags: { POLLIN: 1, POLLOUT: 4 },
        ErrorCodes: { EAGAIN: 11, EINPROGRESS: 115, ECONNREFUSED: 111 },
        NetAddress: function (f, b, p) { this.family = f; this.bytes = new Uint8Array(b); this.port = p; },
        InetAddress: function (b) { this.bytes = new Uint8Array(b); },
        IpMreq: function (g, i) { this.multiaddr = g; this.interface = i; },
        PollFd: function (fd, ev) { this.fd = fd; this.events = ev; this.revents = 0; },
        SideThreadElementaryMediaTrack: { appendPacketSync: function (tid, pkt, data) { if (!pkt.isKeyFrame || !data.byteLength) throw new Error('bad pkt'); } },
        SocketsManager: {
          create: function () { return 1; },
          bind: function () {},
          connect: function () { throw new Error('EINPROGRESS'); },
          poll: function () { return 1; },
          setSockOpt: function () {},
          getSockOpt: function () { return 111; },
          close: function () {},
          getErrorCode: function () { return 115; },
        },
      };
      ${runtimeSrc}
      ${probeWorkerSrc}
    `;

    const indexPath = join(unpacked, 'index.html');
    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      `<script>
        window.__nightjarCreateProbeWorker = () => new Worker(URL.createObjectURL(new Blob([${JSON.stringify(workerBootstrap)}], { type: 'application/javascript' })));
        window.fetch = async (url) => {
          if (String(url).includes('nightjar_tizen_wasm.wasm')) {
            const raw = atob(${JSON.stringify(wasmBase64)});
            const b = new Uint8Array(raw.length);
            for (let i = 0; i < raw.length; i++) b[i] = raw.charCodeAt(i);
            return { ok: true, arrayBuffer: async () => b.buffer };
          }
          throw new Error('blocked');
        };
        window.webapis = {
          network: { getIp: () => '203.0.113.42' },
          appcommon: {
            AppCommonScreenSaverState: { SCREEN_SAVER_OFF: 0, SCREEN_SAVER_ON: 1 },
            setScreenSaver: () => {},
          },
        };
        window.tizentvwasm = {
          availableApis: [
            { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
            { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] }
          ],
          ElementaryMediaStreamSource: class {
            constructor() { this.readyState = 'detached'; this._l = {}; this._tracks = []; }
            addEventListener(n, fn) { this._l[n] = fn; }
            addVideoTrackAsync(cfg) {
              if (this.readyState !== 'closed') return Promise.reject(new Error('not closed'));
              const t = { trackId: 1, sessionId: 1, isOpen: false, _l: {}, addEventListener(n, fn) { this._l[n] = fn; } };
              this._tracks.push(t);
              return Promise.resolve(t);
            }
            addAudioTrackAsync(cfg) {
              if (this.readyState !== 'closed') return Promise.reject(new Error('not closed'));
              const t = { trackId: 2, sessionId: 1, isOpen: false, _l: {}, addEventListener(n, fn) { this._l[n] = fn; } };
              this._tracks.push(t);
              return Promise.resolve(t);
            }
            open() {
              this.readyState = 'open-pending';
              if (this._l.sourceopenpending) this._l.sourceopenpending();
              return new Promise((res) => {
                setTimeout(() => {
                  this.readyState = 'open';
                  if (this._l.sourceopen) this._l.sourceopen();
                  for (const t of this._tracks) {
                    t.isOpen = true;
                    if (t._l.trackopen) t._l.trackopen();
                  }
                  res();
                }, 5);
              });
            }
            close() { this.readyState = 'closed'; return Promise.resolve(); }
            destroy() {}
          },
          ElementaryMediaTrack: {
            ValidateVideoConfig: () => 'ConfigSupported',
            ValidateAudioConfig: () => 'ConfigSupported',
          },
        };
        const origUrl = URL.createObjectURL.bind(URL);
        URL.createObjectURL = (obj) => {
          if (obj && obj.readyState === 'detached') {
            setTimeout(() => {
              obj.readyState = 'closed';
              if (obj._l && obj._l.sourceclosed) obj._l.sourceclosed();
            }, 5);
            return 'blob:probe-emss';
          }
          return origUrl(obj);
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
    await cdp.send('Page.enable');
    await cdp.send('Page.navigate', { url: pathToFileURL(indexPath).href });

    let report = null;
    for (let i = 0; i < 30; i++) {
      await new Promise((r) => setTimeout(r, 150));
      report = await cdp.eval('globalThis.__nightjarProbeReport || null');
      if (report) break;
    }
    assert.ok(report, 'probe did not publish __nightjarProbeReport');
    assert.equal(report.schema, 'nightjar.tizen.probe.v3');
    assert.equal(report.personalDataIncluded, false);
    assert.equal(report.hasTizenTvWasm, true);
    assert.equal(report.networkInfo.hasLocalIp, true);
    assert.equal(report.screenSaver.toggleOk, true);
    assert.equal(report.emssLive.ultraLow.ok, true);
    assert.equal(report.emssLive.ultraLow.ctorMode, 'construct-with-modes');
    assert.equal(report.emssLive.ultraLow.addMode, 'async');
    assert.ok(report.emssLive.ultraLow.transitions.includes('sourceclosed'));
    assert.ok(report.emssLive.ultraLow.transitions.includes('video.play'));
    assert.ok(report.emssLive.ultraLow.transitions.includes('trackopen:video'));
    assert.equal(report.emssLive.ultraLow.workerAppend.ok, true);
    assert.equal(report.emssLive.low.ok, true);
    assert.equal(report.emssLive.low.workerAppend.ok, true);
    assert.equal(report.workerProbe.pureMvpWasmOk, true);
    assert.equal(report.workerProbe.engineWasmInstantiated, true);
    assert.equal(report.workerProbe.wasiClockAndRandom.ok, true);
    assert.equal(report.workerProbe.bind5353Ok, true);
    assert.equal(report.workerProbe.multicastJoinOk, true);
    assert.equal(report.validators.video.hevc_4k60_hdr10, 'ConfigSupported');
    assert.equal(report.validators.audio.pcm_5_1_48k, 'ConfigSupported');

    // Verify top summary fits visibly above the fold on 1080p TVs.
    const summaryBottom = await cdp.eval('document.getElementById("summary").getBoundingClientRect().bottom');
    assert.ok(summaryBottom < 1000, `probe summary overflows 1080p screen (${summaryBottom}px)`);

    // Redaction check: report JSON must contain zero personal identifiers or addresses.
    const serialized = JSON.stringify(report);
    assert.ok(!/duid|serial|mac|192\.168\.|10\.0\.|127\.0\.0\.1|203\.0\.113\.42/i.test(serialized), serialized);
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
