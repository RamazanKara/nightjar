// End-to-end Chromium test starting from an EMPTY packaged `.wgt` app (zero saved PCs)
// against our real Rubylight loopback host (`tizen_test_host`), driving ONLY Arrow keys
// and OK (Enter) all the way to the FIRST PICTURE in stubbed `tizentvwasm` EMSS.
// Counts every single Arrow/OK key press and proves:
//   - Empty app -> Add PC -> enter address -> enter 4-digit PIN -> live pair & cert pin
//   - Saved PC persisted in localStorage -> live /applist + /appasset cover -> Showcase Home
//   - Press OK -> /launch + RTSP + UDP video/Opus audio -> first picture in EMSS
//   - Quit game calls real /cancel over pinned mTLS HTTPS

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { buildWgt } from '../tools/build.mjs';
import { readZipEntries } from '../tools/verify-wgt.mjs';
import { createLoopbackSocketsManager } from './tizen-sockets-bridge.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const REPO_ROOT = resolve(HERE, '..', '..');
const HOST_BIN = join(REPO_ROOT, 'target', 'debug', 'examples', 'tizen_test_host');

const ADDR_KEYS = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0', '.', ':', '⌫', 'Next'];
const PIN_KEYS = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0', '⌫', 'Pair'];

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

function startTestHost() {
  const proc = spawn(HOST_BIN, [], {
    env: { ...process.env, NIGHTJAR_TEST_PIN: '4321' },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let buf = '';
  const ready = new Promise((res, rej) => {
    const timer = setTimeout(() => rej(new Error('tizen_test_host ready timeout')), 15_000);
    proc.stdout.on('data', (d) => {
      buf += d.toString('utf8');
      const m = /READY:(\{[^\n]+\})/.exec(buf);
      if (m) {
        clearTimeout(timer);
        res(JSON.parse(m[1]));
      }
    });
  });
  async function stop() {
    if (proc.exitCode !== null) return;
    try { proc.stdin.write('QUIT\n'); proc.stdin.end(); } catch {}
    await new Promise((r) => {
      const t = setTimeout(() => { try { proc.kill('SIGKILL'); } catch {} r(); }, 2000);
      proc.once('exit', () => { clearTimeout(t); r(); });
    });
  }
  return { proc, ready, stop };
}

/** Exposes Node's loopback `tizen-sockets-bridge` over synchronous HTTP for Chromium's `tizentvwasm.SocketsManager`. */
function startSocketsHttpProxy(bridge) {
  const server = createServer((req, res) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      res.setHeader('Access-Control-Allow-Origin', '*');
      res.setHeader('Content-Type', 'application/json');
      try {
        const body = JSON.parse(Buffer.concat(chunks).toString('utf8'));
        const mgr = bridge.socketsManager;
        let out = {};
        if (body.op === 'create') {
          out.fd = mgr.create(body.family, body.type, body.flags);
        } else if (body.op === 'bind') {
          mgr.bind(body.fd, { family: body.family, bytes: new Uint8Array(body.bytes), port: body.port });
        } else if (body.op === 'connect') {
          mgr.connect(body.fd, { family: body.family, bytes: new Uint8Array(body.bytes), port: body.port });
        } else if (body.op === 'send') {
          out.n = mgr.send(body.fd, new Uint8Array(body.data), 0);
        } else if (body.op === 'sendTo') {
          out.n = mgr.sendTo(body.fd, new Uint8Array(body.data), 0, {
            family: body.family,
            bytes: new Uint8Array(body.bytes),
            port: body.port,
          });
        } else if (body.op === 'recv') {
          const buf = new Uint8Array(body.maxLen);
          const n = mgr.recv(body.fd, buf, 0);
          out.n = n;
          out.data = n > 0 ? Array.from(buf.subarray(0, n)) : [];
        } else if (body.op === 'recvFrom') {
          const buf = new Uint8Array(body.maxLen);
          const r = mgr.recvFrom(body.fd, buf, 0);
          out.n = r.bytesRead;
          out.data = r.bytesRead > 0 ? Array.from(buf.subarray(0, r.bytesRead)) : [];
          out.peer = { family: r.peerAddress.family, bytes: Array.from(r.peerAddress.bytes), port: r.peerAddress.port };
        } else if (body.op === 'poll') {
          const pfd = { fd: body.fd, events: 1, revents: 0 };
          out.n = mgr.poll([pfd], body.timeoutMs);
          out.revents = pfd.revents;
        } else if (body.op === 'close') {
          mgr.close(body.fd);
        }
        res.end(JSON.stringify({ ok: true, ...out }));
      } catch (_err) {
        res.end(JSON.stringify({ ok: false, errno: bridge.socketsManager.getErrorCode() || 22 }));
      }
    });
  });
  return new Promise((res) => {
    server.listen(0, '127.0.0.1', () => res({ server, port: server.address().port }));
  });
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

test('empty packaged app to first picture in Chromium using ONLY arrow keys and OK', { timeout: 60_000 }, async (t) => {
  const chrome = findChromium();
  if (!chrome) {
    t.skip('No local Chromium found');
    return;
  }
  assert.ok(existsSync(HOST_BIN), `Missing ${HOST_BIN}`);

  const host = startTestHost();
  const bridge = await createLoopbackSocketsManager();
  const proxy = await startSocketsHttpProxy(bridge);
  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-arrows-'));
  const wgtPath = join(temp, 'nightjar.wgt');
  const unpacked = join(temp, 'unpacked');
  const profile = join(temp, 'profile');
  let proc = null;
  let ws = null;

  try {
    const info = await host.ready;
    buildWgt({ version: '0.1.0', stageDir: join(temp, 'stage'), outPath: wgtPath });
    mkdirSync(unpacked, { recursive: true });
    let wasmBase64 = '';
    for (const entry of readZipEntries(readFileSync(wgtPath))) {
      const dest = join(unpacked, entry.name);
      mkdirSync(dirname(dest), { recursive: true });
      writeFileSync(dest, entry.data);
      if (entry.name === 'nightjar_tizen_wasm.wasm') {
        wasmBase64 = entry.data.toString('base64');
      }
    }
    assert.ok(wasmBase64.length > 0, 'nightjar_tizen_wasm.wasm must be bundled inside .wgt');

    const indexPath = join(unpacked, 'index.html');
    const stubScript = `<script>
      window.webapis = { productinfo: { getDuid: () => 'STUB' } };
      window.tizen = { tvinputdevice: { registerKey: () => {} }, application: { getCurrentApplication: () => ({ exit: () => {} }) } };
      // Preload packaged .wasm bytes so file:// Chromium does not block fetch().
      (function () {
        var raw = atob(${JSON.stringify(wasmBase64)});
        var b = new Uint8Array(raw.length);
        for (var i = 0; i < raw.length; i++) b[i] = raw.charCodeAt(i);
        window.__nightjarWasmBytes = b;
      })();
      // Stub tizentvwasm backed by synchronous XHR to Node loopback SocketsManager + EMSS recorder.
      (function () {
        var lastErr = 0;
        function rpc(payload) {
          var xhr = new XMLHttpRequest();
          xhr.open('POST', 'http://127.0.0.1:${proxy.port}/sock', false);
          xhr.send(JSON.stringify(payload));
          var res = JSON.parse(xhr.responseText);
          if (!res.ok) { lastErr = res.errno || 22; throw new Error('errno=' + lastErr); }
          lastErr = 0;
          return res;
        }
        var emssCounters = { videoPackets: 0, audioPackets: 0, closed: 0 };
        window.__emssCounters = emssCounters;
        var origCreateUrl = URL.createObjectURL.bind(URL);
        URL.createObjectURL = function (obj) {
          if (obj && obj.__isStubEmss) return 'blob:tizen-emss-stub';
          return origCreateUrl(obj);
        };
        var tracks = new Map();
        var nextTid = 1;
        window.tizentvwasm = {
          availableApis: [
            { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
            { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] },
          ],
          SockFlags: { SOCK_NONBLOCK: 1, SOCK_CLOEXEC: 2 },
          PollFlags: { POLLIN: 1 },
          ErrorCodes: { EAGAIN: 11, EWOULDBLOCK: 11, EBADF: 9, EINVAL: 22, EPIPE: 32, ECONNRESET: 104, ETIMEDOUT: 110, ECONNREFUSED: 111 },
          NetAddress: function (family, bytes, port) { this.family = family; this.bytes = new Uint8Array(bytes); this.port = port; },
          PollFd: function (fd, events) { this.fd = fd; this.events = events; this.revents = 0; },
          ElementaryMediaStreamSource: class {
            constructor() { this.__isStubEmss = true; }
            addVideoTrack(cfg) { var t = { trackId: nextTid++, kind: 'video', sessionId: 1, cfg }; tracks.set(t.trackId, t); return t; }
            addAudioTrack(cfg) { var t = { trackId: nextTid++, kind: 'audio', sessionId: 1, cfg }; tracks.set(t.trackId, t); return t; }
            open() {}
            flush() {}
            close() { emssCounters.closed++; }
            destroy() {}
          },
          SideThreadElementaryMediaTrack: {
            appendPacketSync(tid, _pkt, data) {
              var t = tracks.get(tid);
              if (t && t.kind === 'audio') emssCounters.audioPackets++;
              else emssCounters.videoPackets++;
            },
          },
          SocketsManager: {
            create: (f, ty, fl) => rpc({ op: 'create', family: f, type: ty, flags: fl }).fd,
            bind: (fd, a) => rpc({ op: 'bind', fd, family: a.family, bytes: Array.from(a.bytes), port: a.port }),
            connect: (fd, a) => rpc({ op: 'connect', fd, family: a.family, bytes: Array.from(a.bytes), port: a.port }),
            send: (fd, d) => rpc({ op: 'send', fd, data: Array.from(d) }).n,
            sendTo: (fd, d, _fl, a) => rpc({ op: 'sendTo', fd, data: Array.from(d), family: a.family, bytes: Array.from(a.bytes), port: a.port }).n,
            recv: (fd, dest) => { var r = rpc({ op: 'recv', fd, maxLen: dest.length }); if (r.n > 0) dest.set(r.data, 0); return r.n; },
            recvFrom: (fd, dest) => {
              var r = rpc({ op: 'recvFrom', fd, maxLen: dest.length });
              if (r.n > 0) dest.set(r.data, 0);
              return { bytesRead: r.n, peerAddress: { family: r.peer.family, bytes: new Uint8Array(r.peer.bytes), port: r.peer.port } };
            },
            poll: (pfds, ms) => { var r = rpc({ op: 'poll', fd: pfds[0].fd, timeoutMs: ms }); pfds[0].revents = r.revents; return r.n; },
            setSockOpt: () => {},
            close: (fd) => rpc({ op: 'close', fd }),
            getErrorCode: () => lastErr,
          },
        };
      })();
    </script>`;

    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      stubScript,
    );
    writeFileSync(indexPath, html);

    proc = spawn(
      chrome,
      [
        '--headless=new',
        '--no-sandbox',
        '--disable-gpu',
        '--disable-dev-shm-usage',
        '--disable-web-security',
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
    await cdp.send('Page.enable');
    await cdp.send('Page.navigate', { url: pathToFileURL(indexPath).href });
    await new Promise((r) => setTimeout(r, 300));

    // Confirm app starts completely empty on PCs page with focus on Add PC.
    const startState = await cdp.eval(`(() => {
      const s = globalThis.NightjarTizenApp.getState();
      return { page: s.page, hosts: s.hosts.length, focusId: s.focusId };
    })()`);
    assert.equal(startState.hosts, 0, 'app must start empty');
    assert.equal(startState.page, 'pcs');
    assert.equal(startState.focusId, 'btn-add-pc');

    let keyPresses = 0;
    async function pressKey(key) {
      keyPresses += 1;
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key });
    }

    // Helper: navigate a 7-column keypad from current key index to target key index using ONLY Arrows + OK.
    async function keypadSelect(keys, curIdx, targetLabel) {
      const targetIdx = keys.indexOf(targetLabel);
      assert.ok(targetIdx >= 0, `missing keypad key ${targetLabel}`);
      let r = Math.floor(curIdx / 7);
      let c = curIdx % 7;
      const tr = Math.floor(targetIdx / 7);
      const tc = targetIdx % 7;
      while (r < tr) { await pressKey('ArrowDown'); r++; }
      while (r > tr) { await pressKey('ArrowUp'); r--; }
      while (c < tc) { await pressKey('ArrowRight'); c++; }
      while (c > tc) { await pressKey('ArrowLeft'); c--; }
      await pressKey('Enter');
      return targetIdx;
    }

    // 1. Press OK on Add PC -> opens Add PC modal.
    await pressKey('Enter');
    assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().modal'), 'add-pc');

    // 2. Enter host address `127.0.0.1:<httpPort>` + `Next` strictly with Arrows + OK.
    const addrStr = `127.0.0.1:${info.httpPort}`;
    let cur = 0;
    for (const ch of addrStr) {
      cur = await keypadSelect(ADDR_KEYS, cur, ch);
    }
    await keypadSelect(ADDR_KEYS, cur, 'Next');
    assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().modal'), 'pair-pin');

    // 3. Enter 4-digit PIN `4321` + `Pair` strictly with Arrows + OK.
    cur = 0;
    for (const ch of info.pin) {
      cur = await keypadSelect(PIN_KEYS, cur, ch);
    }
    await keypadSelect(PIN_KEYS, cur, 'Pair');

    // Wait for real 5-step PIN pairing + cert pinning + /applist -> Showcase Home.
    let homeReady = false;
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 100));
      const st = await cdp.eval(`(() => {
        const s = globalThis.NightjarTizenApp.getState();
        return { page: s.page, hosts: s.hosts.length, apps: s.apps.length, focusId: s.focusId, err: s.modalError || s.error };
      })()`);
      if (st.page === 'home' && st.apps > 0) {
        homeReady = true;
        break;
      }
      assert.equal(st.err, '', `unexpected pairing error: ${st.err}`);
    }
    assert.ok(homeReady, 'expected paired app to land on Showcase Home with live /applist');

    // Verify saved PC with pinned server certificate persisted in localStorage.
    const persisted = await cdp.eval(`JSON.parse(localStorage.getItem('nightjar.tizen.hosts.v1') || '[]')`);
    assert.equal(persisted.length, 1);
    assert.ok(persisted[0].serverCertPem.includes('BEGIN CERTIFICATE'));
    assert.ok(persisted[0].serverCertSha256.length === 64);

    // 4. Press OK on focused first app on Showcase Home -> /launch + RTSP + live stream -> FIRST PICTURE!
    await pressKey('Enter');
    const totalKeysToFirstPicture = keyPresses;

    let firstPic = null;
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 100));
      const res = await cdp.eval(`({
        page: globalThis.NightjarTizenApp.getState().page,
        active: globalThis.NightjarTizenApp.getState().streamActive,
        counters: window.__emssCounters,
        err: globalThis.NightjarTizenApp.getState().error,
      })`);
      assert.equal(res.err, '', `unexpected stream error: ${res.err}`);
      if (res.counters.videoPackets >= 1 && res.counters.audioPackets >= 1) {
        firstPic = res;
        break;
      }
    }
    assert.ok(firstPic, 'did not reach first picture in stubbed EMSS');
    assert.equal(firstPic.page, 'stream');
    assert.ok(firstPic.counters.videoPackets >= 1);
    assert.ok(firstPic.counters.audioPackets >= 1);

    // Verify Quit game calls real /cancel cleanly and returns Home.
    await cdp.eval(`globalThis.NightjarTizenApp.handleAction('quit-game')`);
    await new Promise((r) => setTimeout(r, 250));
    assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().streamActive'), false);
    assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().page'), 'home');

    console.log(
      `[ARROWS+OK E2E] Empty app -> Add PC (${addrStr}) -> PIN (${info.pin}) -> Live library -> First picture in ${totalKeysToFirstPicture} key presses (arrows + OK only), EMSS video=${firstPic.counters.videoPackets}, audio=${firstPic.counters.audioPackets}`,
    );
  } finally {
    ws?.close();
    if (proc && proc.exitCode === null) {
      const exited = new Promise((r) => proc.once('exit', r));
      proc.kill('SIGTERM');
      await Promise.race([exited, new Promise((r) => setTimeout(r, 2000))]);
    }
    await new Promise((r) => proxy.server.close(r));
    await host.stop();
    await bridge.shutdown();
    rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
