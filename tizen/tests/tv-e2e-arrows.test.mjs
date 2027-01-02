// End-to-end Chromium tests for Nightjar on Samsung Tizen TV with STRICT real-TV stubs:
//   - Main thread REFUSES `tizentvwasm.SocketsManager` and `SideThreadElementaryMediaTrack`
//     (throws immediately if anything calls them on the page thread).
//   - Dedicated Web Worker runs the entire `nightjar_tizen_wasm.wasm` runtime with
//     `webapis === undefined` and `tizen === undefined` (matching real Samsung TVs).
//   - Main-thread `ElementaryMediaStreamSource` opens asynchronously (`open-pending` -> `open`
//     + `sourceopen`), hands numeric `trackId`/`sessionId` to Worker; Worker `appendPacketSync`
//     enforces keyframe-first, non-SharedArrayBuffer, valid sessionId, and packet size limits.
//
// Proves:
//   1. Auto-discovery (`127.0.0.42:47989`, TV IP `127.0.0.1`) -> first picture in <= 8 presses.
//   2. Nothing-found + Manual typing (`127.0.0.` pre-filled + `42`) -> first picture in <= 25 presses
//      + remote number keys `0`-`9` + Backspace.
//   3. Instant non-blocking Cancel in the middle of: (a) network scan, (b) pairing handshake,
//      and (c) stream start.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import net from 'node:net';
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

/** Exposes Node's loopback `tizen-sockets-bridge` + EMSS append telemetry over sync HTTP for the Worker. */
function startSocketsHttpProxy(bridge) {
  const emssState = {
    tracks: new Map(),
    videoPackets: 0,
    audioPackets: 0,
    closed: 0,
    flushes: 0,
  };

  function resetEmss() {
    emssState.tracks.clear();
    emssState.videoPackets = 0;
    emssState.audioPackets = 0;
    emssState.closed = 0;
    emssState.flushes = 0;
  }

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
        if (body.op === 'emss_register_track') {
          emssState.tracks.set(body.trackId, {
            kind: body.kind,
            sessionId: body.sessionId,
            isOpen: false,
            expectsKeyframe: body.kind === 'video',
          });
        } else if (body.op === 'emss_set_open') {
          for (const t of emssState.tracks.values()) {
            t.isOpen = Boolean(body.open);
            if (body.open && t.kind === 'video') t.expectsKeyframe = true;
          }
          if (!body.open) emssState.closed += 1;
        } else if (body.op === 'emss_flush') {
          emssState.flushes += 1;
          for (const t of emssState.tracks.values()) {
            if (t.kind === 'video') t.expectsKeyframe = true;
          }
        } else if (body.op === 'emss_append') {
          const tr = emssState.tracks.get(body.trackId);
          if (!tr || !tr.isOpen) {
            res.end(JSON.stringify({ ok: false, errorName: 'AppendInvalidTrackStateError' }));
            return;
          }
          if (body.byteLength <= 0) {
            res.end(JSON.stringify({ ok: false, errorName: 'AppendNoPacketDataError' }));
            return;
          }
          if (body.byteLength > 4 * 1024 * 1024) {
            res.end(JSON.stringify({ ok: false, errorName: 'AppendInvalidDataSizeError' }));
            return;
          }
          if (tr.sessionId != null && body.sessionId != null && body.sessionId !== tr.sessionId) {
            res.end(JSON.stringify({ ok: false, errorName: 'AppendPacketError' }));
            return;
          }
          if (tr.kind === 'video') {
            if (tr.expectsKeyframe && !body.isKeyFrame) {
              res.end(JSON.stringify({ ok: false, errorName: 'AppendExpectsKeyframeError' }));
              return;
            }
            if (body.isKeyFrame) tr.expectsKeyframe = false;
            emssState.videoPackets += 1;
          } else {
            emssState.audioPackets += 1;
          }
        } else if (body.op === 'emss_stats') {
          out = {
            videoPackets: emssState.videoPackets,
            audioPackets: emssState.audioPackets,
            closed: emssState.closed,
            flushes: emssState.flushes,
          };
        } else if (body.op === 'create') {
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
    server.listen(0, '127.0.0.1', () => res({ server, port: server.address().port, emssState, resetEmss }));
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

/**
 * Builds the strict Worker-side `self.tizentvwasm` stub + `tizen-wasm-runtime.js` + `tizen-wasm-worker.js`
 * source for a genuine Chromium Web Worker (`webapis === undefined`, `tizen === undefined`).
 */
function buildWorkerBlobSource({ proxyPort, runtimeSrc, workerSrc }) {
  const workerStub = `
    (function () {
      'use strict';
      if (typeof window !== 'undefined' || typeof document !== 'undefined') {
        throw new Error('Worker stub loaded on main thread');
      }
      var lastErr = 0;
      function rpc(payload) {
        var xhr = new XMLHttpRequest();
        xhr.open('POST', 'http://127.0.0.1:${proxyPort}/sock', false);
        xhr.send(JSON.stringify(payload));
        var res = JSON.parse(xhr.responseText);
        if (!res.ok) {
          if (res.errorName) {
            var e = new Error(res.errorName);
            e.name = res.errorName;
            throw e;
          }
          lastErr = res.errno || 22;
          throw new Error('errno=' + lastErr);
        }
        lastErr = 0;
        return res;
      }
      self.tizentvwasm = {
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
        SideThreadElementaryMediaTrack: {
          appendPacketSync: function (trackId, packet, data) {
            if (!(data instanceof Uint8Array)) throw new TypeError('Packet data must be Uint8Array');
            if (typeof SharedArrayBuffer !== 'undefined' && data.buffer instanceof SharedArrayBuffer) {
              throw new TypeError('WebAPI rejects SharedArrayBuffer views');
            }
            rpc({
              op: 'emss_append',
              trackId: trackId,
              byteLength: data.byteLength,
              isKeyFrame: Boolean(packet && packet.isKeyFrame),
              sessionId: packet && typeof packet.sessionId === 'number' ? packet.sessionId : null,
            });
          },
        },
        SocketsManager: {
          create: function (f, ty, fl) { return rpc({ op: 'create', family: f, type: ty, flags: fl }).fd; },
          bind: function (fd, a) { rpc({ op: 'bind', fd: fd, family: a.family, bytes: Array.from(a.bytes), port: a.port }); },
          connect: function (fd, a) { rpc({ op: 'connect', fd: fd, family: a.family, bytes: Array.from(a.bytes), port: a.port }); },
          send: function (fd, d) { return rpc({ op: 'send', fd: fd, data: Array.from(d) }).n; },
          sendTo: function (fd, d, _fl, a) { return rpc({ op: 'sendTo', fd: fd, data: Array.from(d), family: a.family, bytes: Array.from(a.bytes), port: a.port }).n; },
          recv: function (fd, dest) { var r = rpc({ op: 'recv', fd: fd, maxLen: dest.length }); if (r.n > 0) dest.set(r.data, 0); return r.n; },
          recvFrom: function (fd, dest) {
            var r = rpc({ op: 'recvFrom', fd: fd, maxLen: dest.length });
            if (r.n > 0) dest.set(r.data, 0);
            return { bytesRead: r.n, peerAddress: { family: r.peer.family, bytes: new Uint8Array(r.peer.bytes), port: r.peer.port } };
          },
          poll: function (pfds, ms) {
            var req = pfds.map(function (p) { return { fd: p.fd, events: p.events }; });
            var r = rpc({ op: 'poll', pfds: req, timeoutMs: ms });
            for (var i = 0; i < pfds.length; i++) pfds[i].revents = (r.revents && r.revents[i]) || 0;
            return r.n;
          },
          setSockOpt: function (fd, level, option, value) {
            var cleanVal = value;
            if (value && value.multiaddr) {
              cleanVal = {
                multiaddr: Array.from(value.multiaddr.bytes || value.multiaddr),
                interface: Array.from((value.interface && value.interface.bytes) || value.interface || [0, 0, 0, 0]),
              };
            }
            rpc({ op: 'setSockOpt', fd: fd, level: level, option: option, value: cleanVal });
          },
          getSockOpt: function (fd, level, option) { return rpc({ op: 'getSockOpt', fd: fd, level: level, option: option }).value; },
          close: function (fd) { rpc({ op: 'close', fd: fd }); },
          getErrorCode: function () { return lastErr; },
        },
      };
    })();
  `;
  return workerStub + '\n' + runtimeSrc + '\n' + workerSrc;
}

function buildStubbedIndexHtml(origHtml, { wasmBase64, workerBlobSrc, proxyPort, tvIp, pin, discoveryOptions, configXml }) {
  const hasNetworkPublic = configXml.includes('http://developer.samsung.com/privilege/network.public');
  const stubScript = `<script>
    window.__nightjarTestPin = ${JSON.stringify(pin)};
    window.__nightjarDiscoveryOptions = ${JSON.stringify(discoveryOptions || {})};
    window.__nightjarWorkerBlobSource = ${JSON.stringify(workerBlobSrc)};
    // Use real Blob Worker so file:// headless Chromium runs an authentic OS-thread Web Worker.
    window.__nightjarCreateWorker = function () {
      var blob = new Blob([window.__nightjarWorkerBlobSource], { type: 'application/javascript' });
      return new Worker(URL.createObjectURL(blob));
    };
    window.webapis = {
      productinfo: { getDuid: function () { return 'STUB'; } },
      network: {
        getIp: function () {
          if (!${JSON.stringify(hasNetworkPublic)}) {
            throw new Error('SecurityError: missing network.public privilege in config.xml');
          }
          return ${JSON.stringify(tvIp)};
        },
      },
    };
    window.tizen = {
      tvinputdevice: { registerKey: function () {} },
      application: { getCurrentApplication: function () { return { exit: function () {} }; } },
    };
    (function () {
      var raw = atob(${JSON.stringify(wasmBase64)});
      var b = new Uint8Array(raw.length);
      for (var i = 0; i < raw.length; i++) b[i] = raw.charCodeAt(i);
      window.__nightjarWasmBytes = b;
    })();
    // STRICT main-thread stub: ElementaryMediaStreamSource lives on page thread (with async
    // open -> open-pending -> sourceopen -> open), while SocketsManager and
    // SideThreadElementaryMediaTrack THROW on the page thread!
    (function () {
      function mainRpc(payload) {
        var xhr = new XMLHttpRequest();
        xhr.open('POST', 'http://127.0.0.1:${proxyPort}/sock', false);
        xhr.send(JSON.stringify(payload));
        return JSON.parse(xhr.responseText);
      }
      var origCreateUrl = URL.createObjectURL.bind(URL);
      URL.createObjectURL = function (obj) {
        if (obj && obj.__isStubEmss) return 'blob:tizen-emss-stub';
        return origCreateUrl(obj);
      };
      var nextTid = 1;
      function refuseMainThread(name) {
        return function () {
          throw new Error('Tizen TV error: ' + name + ' cannot be called on the main thread; run in a Web Worker');
        };
      }
      window.tizentvwasm = {
        availableApis: [
          { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
          { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] },
        ],
        ElementaryMediaStreamSource: class {
          constructor() {
            this.__isStubEmss = true;
            this.readyState = 'closed';
            this.tracks = [];
            this._listeners = {};
          }
          addEventListener(name, fn) { this._listeners[name] = fn; }
          addVideoTrack(cfg) {
            if (this.readyState !== 'closed') throw new Error('Adding tracks allowed only in closed state');
            var t = { trackId: nextTid++, kind: 'video', sessionId: 1, cfg: cfg, addEventListener: function () {} };
            this.tracks.push(t);
            mainRpc({ op: 'emss_register_track', trackId: t.trackId, kind: 'video', sessionId: 1 });
            return t;
          }
          addAudioTrack(cfg) {
            if (this.readyState !== 'closed') throw new Error('Adding tracks allowed only in closed state');
            var t = { trackId: nextTid++, kind: 'audio', sessionId: 1, cfg: cfg, addEventListener: function () {} };
            this.tracks.push(t);
            mainRpc({ op: 'emss_register_track', trackId: t.trackId, kind: 'audio', sessionId: 1 });
            return t;
          }
          open() {
            if (this.tracks.length === 0) throw new Error('Cannot open with no tracks attached');
            var selfSrc = this;
            selfSrc.readyState = 'open-pending';
            return new Promise(function (resolve) {
              setTimeout(function () {
                selfSrc.readyState = 'open';
                mainRpc({ op: 'emss_set_open', open: true });
                if (typeof selfSrc._listeners.sourceopen === 'function') selfSrc._listeners.sourceopen();
                resolve();
              }, 8);
            });
          }
          flush() { mainRpc({ op: 'emss_flush' }); }
          close() {
            this.readyState = 'closed';
            mainRpc({ op: 'emss_set_open', open: false });
          }
          destroy() {}
        },
        SideThreadElementaryMediaTrack: {
          appendPacketSync: refuseMainThread('SideThreadElementaryMediaTrack.appendPacketSync'),
          appendPacketAsync: refuseMainThread('SideThreadElementaryMediaTrack.appendPacketAsync'),
        },
        SocketsManager: {
          create: refuseMainThread('SocketsManager.create'),
          bind: refuseMainThread('SocketsManager.bind'),
          connect: refuseMainThread('SocketsManager.connect'),
          send: refuseMainThread('SocketsManager.send'),
          recv: refuseMainThread('SocketsManager.recv'),
          poll: refuseMainThread('SocketsManager.poll'),
          close: refuseMainThread('SocketsManager.close'),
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

async function waitUntil(fn, timeoutMs = 10_000, intervalMs = 60) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = await fn();
    if (val) return val;
    await new Promise((r) => setTimeout(r, intervalMs));
  }
  return null;
}

/** Starts a deliberately stalled TCP server (accepts and never replies) to test mid-handshake & mid-launch cancel. */
function startStalledServer() {
  const sockets = new Set();
  const server = net.createServer((sock) => {
    sockets.add(sock);
    sock.on('close', () => sockets.delete(sock));
  });
  return new Promise((res) => {
    server.listen(0, '127.0.0.1', () => {
      res({
        port: server.address().port,
        async stop() {
          for (const s of sockets) s.destroy();
          await new Promise((r) => server.close(r));
        },
      });
    });
  });
}

test('dedicated-Worker app passes strict main-thread refusal, auto-discovery (<=8), manual typing (<=25), and mid-flight cancels', { timeout: 90_000 }, async (t) => {
  const chrome = findChromium();
  if (!chrome) {
    t.skip('No local Chromium found');
    return;
  }
  assert.ok(existsSync(HOST_BIN), `Missing ${HOST_BIN}`);

  const host = startTestHost();
  const stalled = await startStalledServer();
  const bridge = await createLoopbackSocketsManager();
  const proxy = await startSocketsHttpProxy(bridge);
  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-slice8-'));
  const wgtPath = join(temp, 'nightjar.wgt');
  const unpacked = join(temp, 'unpacked');

  try {
    const info = await host.ready;
    assert.equal(info.bindIp, HOST_IP);
    assert.equal(info.httpPort, HOST_HTTP_PORT);

    buildWgt({ version: '0.1.0', stageDir: join(temp, 'stage'), outPath: wgtPath });
    mkdirSync(unpacked, { recursive: true });
    let wasmBase64 = '';
    let runtimeSrc = '';
    let workerSrc = '';
    let configXml = '';
    for (const entry of readZipEntries(readFileSync(wgtPath))) {
      const dest = join(unpacked, entry.name);
      mkdirSync(dirname(dest), { recursive: true });
      writeFileSync(dest, entry.data);
      if (entry.name === 'nightjar_tizen_wasm.wasm') wasmBase64 = entry.data.toString('base64');
      if (entry.name === 'tizen-wasm-runtime.js') runtimeSrc = entry.data.toString('utf8');
      if (entry.name === 'tizen-wasm-worker.js') workerSrc = entry.data.toString('utf8');
      if (entry.name === 'config.xml') configXml = entry.data.toString('utf8');
    }
    assert.ok(wasmBase64.length > 0, 'nightjar_tizen_wasm.wasm must be bundled inside .wgt');
    assert.ok(runtimeSrc.length > 0 && workerSrc.length > 0);
    const origIndexHtml = readFileSync(join(unpacked, 'index.html'), 'utf8');
    const workerBlobSrc = buildWorkerBlobSource({ proxyPort: proxy.port, runtimeSrc, workerSrc });

    // =========================================================================
    // SCENARIO 1: Auto-discovery in dedicated Worker -> first picture in <= 8 presses
    // =========================================================================
    proxy.resetEmss();
    const autoIndex = join(unpacked, 'index-auto.html');
    writeFileSync(
      autoIndex,
      buildStubbedIndexHtml(origIndexHtml, {
        wasmBase64,
        workerBlobSrc,
        proxyPort: proxy.port,
        tvIp: '127.0.0.1',
        pin: info.pin,
        configXml,
        discoveryOptions: { http_port: HOST_HTTP_PORT, connect_timeout_ms: 150, batch_size: 16 },
      }),
    );

    const browser1 = await launchChromiumPage(chrome, join(temp, 'profile-auto'));
    try {
      const { cdp } = browser1;
      await cdp.send('Page.navigate', { url: pathToFileURL(autoIndex).href });

      // Confirm strict stubs actively refuse SocketsManager & SideThreadElementaryMediaTrack on main thread.
      const mainThreadGuard = await waitUntil(async () => {
        return cdp.eval(`(() => {
          if (!window.tizentvwasm) return null;
          let sockThrew = false;
          let emssThrew = false;
          try { window.tizentvwasm.SocketsManager.create('af_inet', 'sock_dgram', 0); } catch (e) { sockThrew = /main thread/i.test(e.message); }
          try { window.tizentvwasm.SideThreadElementaryMediaTrack.appendPacketSync(1, {}, new Uint8Array(1)); } catch (e) { emssThrew = /main thread/i.test(e.message); }
          return { sockThrew, emssThrew };
        })()`);
      }, 5_000);
      assert.deepEqual(mainThreadGuard, { sockThrew: true, emssThrew: true });

      const discState = await waitUntil(async () => {
        const s = await cdp.eval(`(() => {
          if (!window.NightjarTizenApp) return null;
          const st = window.NightjarTizenApp.getState();
          return {
            page: st.page,
            hosts: st.hosts.length,
            discovered: st.discoveredHosts,
            discoveryState: st.discoveryState,
            discoveryRuns: st.discoveryRuns,
            discoveryTotal: st.discoveryTotal,
            focusId: st.focusId,
          };
        })()`);
        return s && s.discovered.length >= 1 ? s : null;
      }, 10_000);

      assert.ok(discState, 'empty app must auto-discover test host in Worker without a press');
      assert.equal(discState.hosts, 0);
      assert.equal(discState.discoveryRuns, 1);
      assert.ok(discState.discoveryTotal <= 254);
      assert.equal(discState.discovered[0].host, HOST_IP);
      assert.equal(discState.focusId, 'disc-0');

      let autoKeys = 0;
      async function pressKey1(key) {
        autoKeys += 1;
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key });
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key });
      }

      // Press 1: OK on discovered PC -> pairs inside Worker -> Home!
      await pressKey1('Enter');
      const homeState = await waitUntil(async () => {
        const s = await cdp.eval(`(() => {
          const st = window.NightjarTizenApp.getState();
          return { page: st.page, hosts: st.hosts.length, apps: st.apps.length, err: st.modalError || st.error };
        })()`);
        if (s.err) throw new Error(`unexpected pairing error: ${s.err}`);
        return s.page === 'home' && s.apps > 0 ? s : null;
      }, 10_000);
      assert.ok(homeState);

      // Press 2: OK on focused game -> async EMSS open on page + UDP/ENet in Worker -> FIRST PICTURE!
      await pressKey1('Enter');
      assert.ok(autoKeys <= 8, `auto-discovery took ${autoKeys} presses (target <= 8)`);

      const firstPic1 = await waitUntil(async () => {
        const s = await cdp.eval(`({
          page: window.NightjarTizenApp.getState().page,
          active: window.NightjarTizenApp.getState().streamActive,
          err: window.NightjarTizenApp.getState().error,
          rawErr: window.__nightjarTizenState.lastError,
        })`);
        if (s.err) throw new Error(`unexpected stream error: ${s.err} (${s.rawErr})`);
        return proxy.emssState.videoPackets >= 1 && proxy.emssState.audioPackets >= 1 ? s : null;
      }, 10_000);
      assert.ok(firstPic1, 'did not reach first picture in Worker auto-discovery flow');
      assert.equal(firstPic1.page, 'stream');

      await cdp.eval(`window.NightjarTizenApp.handleAction('quit-game')`);
      await waitUntil(async () => !(await cdp.eval('window.NightjarTizenApp.getState().streamActive')), 5_000);

      console.log(
        `[SLICE 8 WORKER AUTO-DISCOVERY E2E] Empty app -> auto-found ${HOST_IP} -> pair -> first picture in ${autoKeys} presses (<=8), Worker EMSS video=${proxy.emssState.videoPackets}, audio=${proxy.emssState.audioPackets}`,
      );
    } finally {
      await browser1.close();
    }

    // =========================================================================
    // SCENARIO 2: Nothing-found + Manual typing (<= 25 presses) + remote digits
    // =========================================================================
    proxy.resetEmss();
    const manualIndex = join(unpacked, 'index-manual.html');
    writeFileSync(
      manualIndex,
      buildStubbedIndexHtml(origIndexHtml, {
        wasmBase64,
        workerBlobSrc,
        proxyPort: proxy.port,
        tvIp: '127.0.0.1',
        pin: info.pin,
        configXml,
        discoveryOptions: { http_port: HOST_HTTP_PORT, max_hosts: 0, mdns_enabled: false },
      }),
    );

    const browser2 = await launchChromiumPage(chrome, join(temp, 'profile-manual'));
    try {
      const { cdp } = browser2;
      await cdp.send('Page.navigate', { url: pathToFileURL(manualIndex).href });

      const nothingFound = await waitUntil(async () => {
        const s = await cdp.eval(`(() => {
          if (!window.NightjarTizenApp) return null;
          const st = window.NightjarTizenApp.getState();
          return {
            discoveryState: st.discoveryState,
            discoveryRuns: st.discoveryRuns,
            focusId: st.focusId,
            text: document.getElementById('app').innerText,
          };
        })()`);
        return s && s.discoveryState === 'done' ? s : null;
      }, 6_000);
      assert.ok(nothingFound);
      assert.ok(nothingFound.text.includes('Is Rubylight running on your PC? Both have to be in the same network.'));
      assert.equal(nothingFound.focusId, 'btn-search-again');
      await new Promise((r) => setTimeout(r, 300));
      assert.equal(await cdp.eval('window.NightjarTizenApp.getState().discoveryRuns'), 1);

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

      await pressKey2('ArrowRight');
      await pressKey2('Enter');
      assert.equal(await cdp.eval('window.NightjarTizenApp.getState().addressInput'), '127.0.0.');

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
          const st = window.NightjarTizenApp.getState();
          return { page: st.page, apps: st.apps.length, err: st.modalError || st.error };
        })()`);
        if (s.err) throw new Error(`unexpected manual pairing error: ${s.err}`);
        return s.page === 'home' && s.apps > 0 ? s : null;
      }, 10_000);
      assert.ok(home2);

      await pressKey2('Enter');
      assert.ok(manualKeys <= 25, `manual typing flow took ${manualKeys} presses (target <= 25)`);

      const firstPic2 = await waitUntil(async () => {
        const s = await cdp.eval(`({
          page: window.NightjarTizenApp.getState().page,
          err: window.NightjarTizenApp.getState().error,
          rawErr: window.__nightjarTizenState.lastError,
        })`);
        if (s.err) throw new Error(`unexpected manual stream error: ${s.err} (${s.rawErr})`);
        return proxy.emssState.videoPackets >= 1 && proxy.emssState.audioPackets >= 1 ? s : null;
      }, 10_000);
      assert.ok(firstPic2);

      // Verify remote number keys (0-9) + Backspace directly in modal.
      await cdp.eval(`window.NightjarTizenApp.handleAction('disconnect'); window.NightjarTizenApp.handleAction('open-add-pc');`);
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: '9', windowsVirtualKeyCode: 57, nativeVirtualKeyCode: 57 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: '9', windowsVirtualKeyCode: 57, nativeVirtualKeyCode: 57 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: '8', windowsVirtualKeyCode: 56, nativeVirtualKeyCode: 56 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: '8', windowsVirtualKeyCode: 56, nativeVirtualKeyCode: 56 });
      assert.equal(await cdp.eval('window.NightjarTizenApp.getState().addressInput'), '127.0.0.98');
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Backspace', windowsVirtualKeyCode: 8, nativeVirtualKeyCode: 8 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Backspace', windowsVirtualKeyCode: 8, nativeVirtualKeyCode: 8 });
      assert.equal(await cdp.eval('window.NightjarTizenApp.getState().addressInput'), '127.0.0.9');

      console.log(
        `[SLICE 8 WORKER MANUAL TYPING E2E] Pre-filled 127.0.0. + "42" -> first picture in ${manualKeys} presses (<=25); remote digits verified`,
      );
    } finally {
      await browser2.close();
    }

    // =========================================================================
    // SCENARIO 3: Non-blocking Cancel at ANY moment (scan, pairing, stream start)
    // =========================================================================
    const cancelIndex = join(unpacked, 'index-cancel.html');
    writeFileSync(
      cancelIndex,
      buildStubbedIndexHtml(origIndexHtml, {
        wasmBase64,
        workerBlobSrc,
        proxyPort: proxy.port,
        tvIp: '127.0.0.1',
        pin: info.pin,
        configXml,
        discoveryOptions: { http_port: stalled.port, connect_timeout_ms: 800, batch_size: 4, mdns_enabled: false },
      }),
    );

    const browser3 = await launchChromiumPage(chrome, join(temp, 'profile-cancel'));
    try {
      const { cdp } = browser3;
      await cdp.send('Page.navigate', { url: pathToFileURL(cancelIndex).href });

      // (a) Cancel in the middle of the scan (Back key while searching).
      await waitUntil(async () => {
        return cdp.eval('window.NightjarTizenApp && window.NightjarTizenApp.getState().discoveryState === "searching"');
      }, 5_000);
      const tScanCancel = Date.now();
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape' });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape' });
      const scanCancelled = await waitUntil(async () => {
        return cdp.eval('window.NightjarTizenApp.getState().discoveryState === "done"');
      }, 2_000);
      const scanCancelMs = Date.now() - tScanCancel;
      assert.ok(scanCancelled, 'mid-scan cancel must stop discovery immediately');

      // (b) Cancel in the middle of a stalled pairing handshake against `stalled.port`.
      await cdp.eval(`(() => {
        const app = window.NightjarTizenApp;
        app.handleAction('open-add-pc');
        const st = app.getState();
        st.addressInput = '127.0.0.1:${stalled.port}';
        app.handleAction('modal-key-14'); // 'Pair'
      })()`);
      await waitUntil(async () => {
        return cdp.eval('window.NightjarTizenApp.getState().modal === "pair-pin" && window.NightjarTizenApp.getState().modalBusy === true');
      }, 3_000);
      // Verify page thread is NOT frozen while Worker blocks on stalled TCP handshake!
      const tPairCancel = Date.now();
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape' });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape' });
      const pairCancelled = await waitUntil(async () => {
        return cdp.eval('window.NightjarTizenApp.getState().modal === null && window.NightjarTizenApp.getState().modalBusy === false');
      }, 2_000);
      const pairCancelMs = Date.now() - tPairCancel;
      assert.ok(pairCancelled, 'mid-pairing cancel must abort stalled handshake without blocking page');

      // (c) Cancel in the middle of stream start (stalled HTTPS port on saved host).
      await cdp.eval(`(() => {
        const st = window.NightjarTizenApp.getState();
        st.hosts = [{
          id: 'stalled',
          name: 'Stalled PC',
          host: '127.0.0.1',
          httpPort: ${stalled.port},
          httpsPort: ${stalled.port},
          serverCertPem: '-----BEGIN CERTIFICATE-----\\nMIIB\\n-----END CERTIFICATE-----',
          state: 'online',
          apps: [{ id: 1, title: 'Desktop' }],
        }];
        st.activeHostIndex = 0;
        st.apps = st.hosts[0].apps;
        st.selectedAppIndex = 0;
        window.NightjarTizenApp.navigate('home');
        window.NightjarTizenApp.handleAction('launch-selected');
      })()`);
      await waitUntil(async () => {
        return cdp.eval('window.NightjarTizenApp.getState().streamStarting === true');
      }, 3_000);
      const tStreamCancel = Date.now();
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape' });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape' });
      const streamCancelled = await waitUntil(async () => {
        return cdp.eval('window.NightjarTizenApp.getState().streamStarting === false && window.NightjarTizenApp.getState().streamActive === false');
      }, 2_000);
      const streamCancelMs = Date.now() - tStreamCancel;
      assert.ok(streamCancelled, 'mid-stream-start cancel must abort launch cleanly');

      // Prove Worker respawns cleanly after cancelAll() by running generateIdentity().
      const respawnId = await cdp.eval('window.NightjarTizenApp.getWorkerClient().generateIdentity()');
      assert.ok(respawnId && respawnId.unique_id && respawnId.certificate_pem.includes('BEGIN CERTIFICATE'));

      console.log(
        `[SLICE 8 CANCEL E2E] Mid-scan=${scanCancelMs}ms, Mid-pairing=${pairCancelMs}ms, Mid-stream-start=${streamCancelMs}ms; clean Worker respawn verified`,
      );
    } finally {
      await browser3.close();
    }
  } finally {
    await new Promise((r) => proxy.server.close(r));
    await stalled.stop();
    await host.stop();
    await bridge.shutdown();
    rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
