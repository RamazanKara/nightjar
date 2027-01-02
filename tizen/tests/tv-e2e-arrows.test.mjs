// End-to-end Chromium tests starting from an EMPTY packaged `.wgt` app (zero saved PCs)
// against our real Rubylight loopback host (`tizen_test_host`) bound on another loopback
// address (`127.0.0.42:47989`):
//   1. Auto-discovery (mDNS + bounded /24 `/serverinfo` scan): empty app finds the PC
//      automatically without a press -> first picture in <= 8 presses (arrows + OK only).
//   2. Nothing-found state: verifies exact plain-words message, Search again / Enter address,
//      and that one-shot discovery NEVER restarts in the background.
//   3. Manual typing fallback: pre-filled `127.0.0.` prefix + remote keypad (arrows + OK only)
//      to first picture in <= 25 presses, plus direct TV remote number-key (`0`-`9`) entry.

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
const HOST_IP = '127.0.0.42';
const HOST_HTTP_PORT = 47989;

// Compact 4-column keypad matching `tv-app.js` `ADDR_KEYS` (initial focus = index 5, digit '5').
const ADDR_GRID = [
  ['1', '2', '3', '⌫'],
  ['4', '5', '6', '.'],
  ['7', '8', '9', ':'],
  ['Clear', '0', 'Pair'],
];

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

function startTestHost(extraEnv = {}) {
  const proc = spawn(HOST_BIN, [], {
    env: {
      ...process.env,
      NIGHTJAR_TEST_PIN: '4321',
      NIGHTJAR_TEST_BIND_IP: HOST_IP,
      NIGHTJAR_TEST_HTTP_PORT: String(HOST_HTTP_PORT),
      ...extraEnv,
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let buf = '';
  let errBuf = '';
  proc.stderr.on('data', (d) => { errBuf += d.toString('utf8'); });
  const ready = new Promise((res, rej) => {
    const timer = setTimeout(() => rej(new Error(`tizen_test_host ready timeout: ${errBuf}`)), 15_000);
    proc.stdout.on('data', (d) => {
      buf += d.toString('utf8');
      const m = /READY:(\{[^\n]+\})/.exec(buf);
      if (m) {
        clearTimeout(timer);
        res(JSON.parse(m[1]));
      }
    });
    proc.once('exit', (code) => {
      clearTimeout(timer);
      rej(new Error(`tizen_test_host exited early (${code}): ${errBuf}`));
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
          const pfds = (body.pfds || [{ fd: body.fd, events: 1 }]).map((p) => ({
            fd: p.fd,
            events: p.events || 1,
            revents: 0,
          }));
          out.n = mgr.poll(pfds, body.timeoutMs);
          out.revents = pfds.map((p) => p.revents);
        } else if (body.op === 'setSockOpt') {
          mgr.setSockOpt(body.fd, body.level, body.option, body.value);
        } else if (body.op === 'getSockOpt') {
          out.value = mgr.getSockOpt(body.fd, body.level, body.option);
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

function buildStubbedIndexHtml(origHtml, { wasmBase64, proxyPort, tvIp, pin, discoveryOptions }) {
  const stubScript = `<script>
    window.__nightjarTestPin = ${JSON.stringify(pin)};
    window.__nightjarDiscoveryOptions = ${JSON.stringify(discoveryOptions || {})};
    window.webapis = {
      productinfo: { getDuid: () => 'STUB' },
      network: { getIp: () => ${JSON.stringify(tvIp)} },
    };
    window.tizen = {
      tvinputdevice: { registerKey: () => {} },
      application: { getCurrentApplication: () => ({ exit: () => {} }) },
    };
    (function () {
      var raw = atob(${JSON.stringify(wasmBase64)});
      var b = new Uint8Array(raw.length);
      for (var i = 0; i < raw.length; i++) b[i] = raw.charCodeAt(i);
      window.__nightjarWasmBytes = b;
    })();
    (function () {
      var lastErr = 0;
      function rpc(payload) {
        var xhr = new XMLHttpRequest();
        xhr.open('POST', 'http://127.0.0.1:${proxyPort}/sock', false);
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
        PollFlags: { POLLIN: 1, POLLOUT: 4, POLLERR: 8, POLLHUP: 16 },
        ErrorCodes: { EAGAIN: 11, EWOULDBLOCK: 11, EINPROGRESS: 115, EBADF: 9, EINVAL: 22, EPIPE: 32, ECONNRESET: 104, ETIMEDOUT: 110, ECONNREFUSED: 111, EOPNOTSUPP: 95 },
        NetAddress: function (family, bytes, port) { this.family = family; this.bytes = new Uint8Array(bytes); this.port = port; },
        InetAddress: function (bytes) { this.bytes = new Uint8Array(bytes); },
        IpMreq: function (multiaddr, iface) { this.multiaddr = multiaddr; this.interface = iface; },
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
          appendPacketSync(tid) {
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
          poll: (pfds, ms) => {
            var req = pfds.map((p) => ({ fd: p.fd, events: p.events }));
            var r = rpc({ op: 'poll', pfds: req, timeoutMs: ms });
            for (var i = 0; i < pfds.length; i++) pfds[i].revents = (r.revents && r.revents[i]) || 0;
            return r.n;
          },
          setSockOpt: (fd, level, option, value) => {
            var cleanVal = value;
            if (value && value.multiaddr) {
              cleanVal = {
                multiaddr: Array.from(value.multiaddr.bytes || value.multiaddr),
                interface: Array.from((value.interface && value.interface.bytes) || value.interface || [0, 0, 0, 0]),
              };
            }
            rpc({ op: 'setSockOpt', fd, level, option, value: cleanVal });
          },
          getSockOpt: (fd, level, option) => rpc({ op: 'getSockOpt', fd, level, option }).value,
          close: (fd) => rpc({ op: 'close', fd }),
          getErrorCode: () => lastErr,
        },
      };
    })();
  </script>`;
  return origHtml.replace('<script src="$WEBAPIS/webapis/webapis.js"></script>', stubScript);
}

async function launchChromiumPage(chrome, profileDir) {
  const proc = spawn(
    chrome,
    [
      '--headless=new',
      '--no-sandbox',
      '--disable-gpu',
      '--disable-dev-shm-usage',
      '--disable-web-security',
      '--window-size=1920,1080',
      `--user-data-dir=${profileDir}`,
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
  const ws = new WebSocket(targets.find((x) => x.type === 'page').webSocketDebuggerUrl);
  await new Promise((res, rej) => {
    ws.addEventListener('open', res, { once: true });
    ws.addEventListener('error', rej, { once: true });
  });
  const cdp = new CdpClient(ws);
  await cdp.send('Runtime.enable');
  await cdp.send('Page.enable');
  return {
    cdp,
    async close() {
      ws.close();
      if (proc.exitCode === null) {
        const exited = new Promise((r) => proc.once('exit', r));
        proc.kill('SIGTERM');
        await Promise.race([exited, new Promise((r) => setTimeout(r, 2000))]);
      }
    },
  };
}

async function waitUntil(fn, timeoutMs = 10_000, intervalMs = 80) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = await fn();
    if (val) return val;
    await new Promise((r) => setTimeout(r, intervalMs));
  }
  return null;
}

test('empty app auto-discovers PC on another loopback IP (<=8 presses) and manual typing fallback (<=25 presses)', { timeout: 60_000 }, async (t) => {
  const chrome = findChromium();
  if (!chrome) {
    t.skip('No local Chromium found');
    return;
  }
  assert.ok(existsSync(HOST_BIN), `Missing ${HOST_BIN}`);

  const host = startTestHost();
  const bridge = await createLoopbackSocketsManager();
  const proxy = await startSocketsHttpProxy(bridge);
  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-slice7-'));
  const wgtPath = join(temp, 'nightjar.wgt');
  const unpacked = join(temp, 'unpacked');

  try {
    const info = await host.ready;
    assert.equal(info.bindIp, HOST_IP);
    assert.equal(info.httpPort, HOST_HTTP_PORT);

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
    const origIndexHtml = readFileSync(join(unpacked, 'index.html'), 'utf8');

    // =========================================================================
    // SCENARIO 1: Auto-discovery on empty start -> first picture in <= 8 presses
    // =========================================================================
    const autoIndex = join(unpacked, 'index-auto.html');
    writeFileSync(
      autoIndex,
      buildStubbedIndexHtml(origIndexHtml, {
        wasmBase64,
        proxyPort: proxy.port,
        tvIp: '127.0.0.1',
        pin: info.pin,
        discoveryOptions: { http_port: HOST_HTTP_PORT, connect_timeout_ms: 150, batch_size: 16 },
      }),
    );

    const browser1 = await launchChromiumPage(chrome, join(temp, 'profile-auto'));
    try {
      const { cdp } = browser1;
      await cdp.send('Page.navigate', { url: pathToFileURL(autoIndex).href });

      // Without pressing ANY key, the empty app searches automatically and discovers 127.0.0.42!
      const discState = await waitUntil(async () => {
        const s = await cdp.eval(`(() => {
          if (!globalThis.NightjarTizenApp) return null;
          const st = globalThis.NightjarTizenApp.getState();
          return {
            page: st.page,
            hosts: st.hosts.length,
            discovered: st.discoveredHosts,
            discoveryState: st.discoveryState,
            discoveryRuns: st.discoveryRuns,
            discoveryScanned: st.discoveryScanned,
            discoveryTotal: st.discoveryTotal,
            focusId: st.focusId,
          };
        })()`);
        return s && s.discovered.length >= 1 ? s : null;
      }, 10_000);

      assert.ok(discState, 'empty app must auto-discover test host on 127.0.0.42 without a press');
      assert.equal(discState.hosts, 0);
      assert.equal(discState.discoveryRuns, 1);
      assert.ok(discState.discoveryTotal <= 254, 'subnet scan must never exceed 254 hosts');
      assert.equal(discState.discovered[0].host, HOST_IP);
      assert.ok(discState.discovered[0].name.length > 0, 'discovered PC must show its hostname');
      assert.equal(discState.focusId, 'disc-0', 'focus must land directly on discovered PC');

      let autoKeys = 0;
      async function pressKey1(key) {
        autoKeys += 1;
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key });
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key });
      }

      // Press 1: OK on discovered PC -> generates PIN, pairs, pins cert, loads /applist -> Home!
      await pressKey1('Enter');

      const homeState = await waitUntil(async () => {
        const s = await cdp.eval(`(() => {
          const st = globalThis.NightjarTizenApp.getState();
          return { page: st.page, hosts: st.hosts.length, apps: st.apps.length, focusId: st.focusId, err: st.modalError || st.error };
        })()`);
        if (s.err) throw new Error(`unexpected pairing error: ${s.err}`);
        return s.page === 'home' && s.apps > 0 ? s : null;
      }, 10_000);
      assert.ok(homeState, 'expected pairing to complete and land on Showcase Home');

      const persisted = await cdp.eval(`JSON.parse(localStorage.getItem('nightjar.tizen.hosts.v1') || '[]')`);
      assert.equal(persisted.length, 1);
      assert.equal(persisted[0].host, HOST_IP);
      assert.ok(persisted[0].serverCertPem.includes('BEGIN CERTIFICATE'));

      // Press 2: OK on focused game -> /launch + RTSP + UDP stream -> FIRST PICTURE!
      await pressKey1('Enter');
      assert.ok(autoKeys <= 8, `auto-discovery took ${autoKeys} presses (target <= 8)`);

      const firstPic1 = await waitUntil(async () => {
        const s = await cdp.eval(`({
          page: globalThis.NightjarTizenApp.getState().page,
          active: globalThis.NightjarTizenApp.getState().streamActive,
          counters: window.__emssCounters,
          err: globalThis.NightjarTizenApp.getState().error,
        })`);
        if (s.err) throw new Error(`unexpected stream error: ${s.err}`);
        return s.counters.videoPackets >= 1 && s.counters.audioPackets >= 1 ? s : null;
      }, 10_000);
      assert.ok(firstPic1, 'did not reach first picture in auto-discovery flow');
      assert.equal(firstPic1.page, 'stream');

      // Quit cleanly via real /cancel.
      await cdp.eval(`globalThis.NightjarTizenApp.handleAction('quit-game')`);
      await new Promise((r) => setTimeout(r, 200));
      assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().streamActive'), false);

      console.log(
        `[SLICE 7 AUTO-DISCOVERY E2E] Empty app -> auto-found ${HOST_IP} ("${discState.discovered[0].name}") -> pair -> first picture in ${autoKeys} key presses (target <= 8), EMSS video=${firstPic1.counters.videoPackets}, audio=${firstPic1.counters.audioPackets}`,
      );
    } finally {
      await browser1.close();
    }

    // =========================================================================
    // SCENARIO 2: Nothing-found state + Manual typing fallback (<= 25 presses)
    // =========================================================================
    // Simulate a network where auto-search finds 0 PCs (max_hosts: 0, mdns off) while
    // TV's own IP is 127.0.0.1 so "Enter address" pre-fills "127.0.0.".
    const manualIndex = join(unpacked, 'index-manual.html');
    writeFileSync(
      manualIndex,
      buildStubbedIndexHtml(origIndexHtml, {
        wasmBase64,
        proxyPort: proxy.port,
        tvIp: '127.0.0.1',
        pin: info.pin,
        discoveryOptions: { http_port: HOST_HTTP_PORT, max_hosts: 0, mdns_enabled: false },
      }),
    );

    const browser2 = await launchChromiumPage(chrome, join(temp, 'profile-manual'));
    try {
      const { cdp } = browser2;
      await cdp.send('Page.navigate', { url: pathToFileURL(manualIndex).href });

      const nothingFound = await waitUntil(async () => {
        const s = await cdp.eval(`(() => {
          if (!globalThis.NightjarTizenApp) return null;
          const st = globalThis.NightjarTizenApp.getState();
          return {
            discoveryState: st.discoveryState,
            discoveryRuns: st.discoveryRuns,
            focusId: st.focusId,
            text: document.getElementById('app').innerText,
          };
        })()`);
        return s && s.discoveryState === 'done' ? s : null;
      }, 6_000);

      assert.ok(nothingFound, 'one-shot discovery must finish cleanly when nothing is found');
      assert.ok(
        nothingFound.text.includes('Is Rubylight running on your PC? Both have to be in the same network.'),
        `missing required nothing-found sentence: ${nothingFound.text}`,
      );
      assert.ok(nothingFound.text.includes('Search again'));
      assert.ok(nothingFound.text.includes('Enter address'));
      assert.equal(nothingFound.focusId, 'btn-search-again');

      // Confirm one-shot search does NOT restart in the background.
      await new Promise((r) => setTimeout(r, 400));
      assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().discoveryRuns'), 1);

      let manualKeys = 0;
      async function pressKey2(key) {
        manualKeys += 1;
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key });
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key });
      }

      function findInGrid(label) {
        for (let r = 0; r < ADDR_GRID.length; r++) {
          const c = ADDR_GRID[r].indexOf(label);
          if (c >= 0) return [r, c];
        }
        throw new Error(`missing keypad label ${label}`);
      }

      // From `btn-search-again`, ArrowRight -> `btn-enter-address`, Enter -> open Add PC modal.
      await pressKey2('ArrowRight');
      await pressKey2('Enter');
      const modalInit = await cdp.eval(`({
        modal: globalThis.NightjarTizenApp.getState().modal,
        addressInput: globalThis.NightjarTizenApp.getState().addressInput,
        focusId: globalThis.NightjarTizenApp.getState().focusId,
      })`);
      assert.equal(modalInit.modal, 'add-pc');
      assert.equal(modalInit.addressInput, '127.0.0.', 'address box must pre-fill TV subnet prefix');
      assert.equal(modalInit.focusId, 'key-5');

      // Navigate 4-column keypad from center ('5' = row 1, col 1) to type "42" + "Pair" (arrows + OK ONLY).
      let [curR, curC] = [1, 1];
      for (const label of ['4', '2', 'Pair']) {
        const [tr, tc] = findInGrid(label);
        while (curR < tr) { await pressKey2('ArrowDown'); curR++; }
        while (curR > tr) { await pressKey2('ArrowUp'); curR--; }
        while (curC < tc) { await pressKey2('ArrowRight'); curC++; }
        while (curC > tc) { await pressKey2('ArrowLeft'); curC--; }
        await pressKey2('Enter');
      }

      const home2 = await waitUntil(async () => {
        const s = await cdp.eval(`(() => {
          const st = globalThis.NightjarTizenApp.getState();
          return { page: st.page, apps: st.apps.length, err: st.modalError || st.error };
        })()`);
        if (s.err) throw new Error(`unexpected manual pairing error: ${s.err}`);
        return s.page === 'home' && s.apps > 0 ? s : null;
      }, 10_000);
      assert.ok(home2, 'expected manual pairing to land on Showcase Home');

      // Launch game with OK -> FIRST PICTURE!
      await pressKey2('Enter');
      assert.ok(manualKeys <= 25, `manual typing flow took ${manualKeys} presses (target <= 25)`);

      const firstPic2 = await waitUntil(async () => {
        const s = await cdp.eval(`({
          page: globalThis.NightjarTizenApp.getState().page,
          counters: window.__emssCounters,
          err: globalThis.NightjarTizenApp.getState().error,
          rawErr: window.__nightjarTizenState.lastError,
        })`);
        if (s.err) throw new Error(`unexpected manual stream error: ${s.err} (raw: ${s.rawErr})`);
        return s.counters.videoPackets >= 1 && s.counters.audioPackets >= 1 ? s : null;
      }, 10_000);
      assert.ok(firstPic2, 'did not reach first picture in manual typing flow');

      // Also verify TV remote number keys (0-9) and Backspace type directly in the Add PC modal.
      await cdp.eval(`globalThis.NightjarTizenApp.handleAction('disconnect'); globalThis.NightjarTizenApp.handleAction('open-add-pc');`);
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: '9', windowsVirtualKeyCode: 57, nativeVirtualKeyCode: 57 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: '9', windowsVirtualKeyCode: 57, nativeVirtualKeyCode: 57 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: '8', windowsVirtualKeyCode: 56, nativeVirtualKeyCode: 56 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: '8', windowsVirtualKeyCode: 56, nativeVirtualKeyCode: 56 });
      assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().addressInput'), '127.0.0.98');
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Backspace', windowsVirtualKeyCode: 8, nativeVirtualKeyCode: 8 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Backspace', windowsVirtualKeyCode: 8, nativeVirtualKeyCode: 8 });
      assert.equal(await cdp.eval('globalThis.NightjarTizenApp.getState().addressInput'), '127.0.0.9');

      console.log(
        `[SLICE 7 MANUAL TYPING E2E] Empty app -> Nothing found -> Enter address (pre-filled 127.0.0. + "42") -> pair -> first picture in ${manualKeys} key presses (target <= 25, arrows + OK only); remote number keys verified`,
      );
    } finally {
      await browser2.close();
    }
  } finally {
    await new Promise((r) => proxy.server.close(r));
    await host.stop();
    await bridge.shutdown();
    rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
