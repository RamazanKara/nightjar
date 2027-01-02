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
function buildWorkerBlobSource({ proxyPort, quirksSrc, runtimeSrc, workerSrc }) {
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
  return quirksSrc + '\n' + workerStub + '\n' + runtimeSrc + '\n' + workerSrc;
}

function buildStubbedIndexHtml(
  origHtml,
  { wasmBase64, workerBlobSrc, proxyPort, tvIp, pin, discoveryOptions, configXml, disableAv1 = false },
) {
  const hasNetworkPublic = configXml.includes('http://developer.samsung.com/privilege/network.public');
  const stubScript = `<script>
    window.__nightjarTestPin = ${JSON.stringify(pin)};
    window.__nightjarDiscoveryOptions = ${JSON.stringify(discoveryOptions || {})};
    window.__nightjarWorkerBlobSource = ${JSON.stringify(workerBlobSrc)};
    window.__screenSaverCalls = [];
    window.__exitCalled = false;
    window.__emssTransitions = [];
    window.__emssErrors = [];
    // Use real Blob Worker so file:// headless Chromium runs an authentic OS-thread Web Worker.
    window.__nightjarCreateWorker = function () {
      var blob = new Blob([window.__nightjarWorkerBlobSource], { type: 'application/javascript' });
      return new Worker(URL.createObjectURL(blob));
    };
    window.webapis = {
      productinfo: { getDuid: function () { return 'STUB'; } },
      appcommon: {
        AppCommonScreenSaverState: { SCREEN_SAVER_OFF: 0, SCREEN_SAVER_ON: 1 },
        setScreenSaver: function (state) { window.__screenSaverCalls.push(state); },
      },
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
      application: {
        getCurrentApplication: function () {
          return { exit: function () { window.__exitCalled = true; } };
        },
      },
    };
    (function () {
      var raw = atob(${JSON.stringify(wasmBase64)});
      var b = new Uint8Array(raw.length);
      for (var i = 0; i < raw.length; i++) b[i] = raw.charCodeAt(i);
      window.__nightjarWasmBytes = b;
    })();
    // STRICT main-thread Samsung EMSS stub matching library_tizen_emss.js:1577-1591,1925-1937:
    //   detached -> video.src = createObjectURL(source) -> sourceclosed ('closed')
    //   -> addAudioTrackAsync / addVideoTrackAsync (validates real MIME/level!)
    //   -> source.open() -> 'open-pending' + sourceopenpending
    //   -> video.play() -> 'open' + sourceopen + trackopen
    //   -> async close() -> destroy() (throws CloseInProgressError if premature!)
    // Main-thread SocketsManager and SideThreadElementaryMediaTrack THROW immediately!
    (function () {
      var disableAv1Flag = ${JSON.stringify(Boolean(disableAv1))};
      function mainRpc(payload) {
        var xhr = new XMLHttpRequest();
        xhr.open('POST', 'http://127.0.0.1:${proxyPort}/sock', false);
        xhr.send(JSON.stringify(payload));
        return JSON.parse(xhr.responseText);
      }
      var urlToSrc = new Map();
      var origCreateUrl = URL.createObjectURL.bind(URL);
      var urlSeq = 1;
      URL.createObjectURL = function (obj) {
        if (obj && obj.__isStubEmss) {
          var u = 'blob:tizen-emss-stub-' + (urlSeq++);
          urlToSrc.set(u, obj);
          return u;
        }
        return origCreateUrl(obj);
      };
      // Hook HTMLMediaElement.prototype.src and .play so strict EMSS transitions require real <video> attach & play().
      var srcDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'src');
      var origPlay = HTMLMediaElement.prototype.play;
      Object.defineProperty(HTMLMediaElement.prototype, 'src', {
        configurable: true,
        get: function () { return this.__stubEmssUrl || srcDesc.get.call(this); },
        set: function (val) {
          var s = urlToSrc.get(val);
          if (s) {
            this.__stubEmssUrl = val;
            this.__stubEmssSource = s;
            s._attachToVideo();
          } else {
            this.__stubEmssUrl = '';
            this.__stubEmssSource = null;
            srcDesc.set.call(this, val);
          }
        },
      });
      HTMLMediaElement.prototype.play = function () {
        if (this.__stubEmssSource) {
          this.__stubEmssSource._onVideoPlay();
          return Promise.resolve();
        }
        return origPlay.apply(this, arguments);
      };

      function validateVideoConfig(cfg) {
        if (!cfg || !cfg.mimeType || !cfg.width || !cfg.height || !cfg.framerateNum) return 'ConfigInvalidConfigError';
        var m = String(cfg.mimeType);
        if (m === 'video/av1' || /codecs="hvc1\\./i.test(m)) return 'ConfigInvalidCodecError';
        if (disableAv1Flag && /av01\\./i.test(m)) return 'ConfigInvalidCodecError';
        if (/avc1\\.640028/i.test(m) && (cfg.width > 1920 || cfg.framerateNum > 30)) return 'ConfigInvalidCodecError';
        if (/hev1\\..*L153/i.test(m) && cfg.width >= 3840 && cfg.framerateNum > 60) return 'ConfigInvalidCodecError';
        if (!/codecs="(avc1\\.|hev1\\.|av01\\.)/.test(m)) return 'ConfigInvalidCodecError';
        return 'ConfigSupported';
      }

      var nextTid = 1;
      function refuseMainThread(name) {
        return function () {
          throw new Error('Tizen TV error: ' + name + ' cannot be called on the main thread; run in a Web Worker');
        };
      }
      function StubTrack(kind, cfg) {
        this.trackId = nextTid++;
        this.kind = kind;
        this.sessionId = 1;
        this.cfg = cfg;
        this.isOpen = false;
        this._listeners = {};
      }
      StubTrack.prototype.addEventListener = function (name, fn) {
        if (!this._listeners[name]) this._listeners[name] = [];
        this._listeners[name].push(fn);
      };
      StubTrack.prototype._emit = function (name, ev) {
        var fns = this._listeners[name] || [];
        for (var i = 0; i < fns.length; i++) fns[i](ev || {});
      };
      StubTrack.ValidateVideoConfig = validateVideoConfig;
      StubTrack.ValidateAudioConfig = function () { return 'ConfigSupported'; };

      window.tizentvwasm = {
        availableApis: [
          { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
          { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] },
        ],
        ElementaryMediaTrack: StubTrack,
        ElementaryMediaStreamSource: class {
          constructor() {
            this.__isStubEmss = true;
            this.readyState = 'detached';
            this.tracks = [];
            this._listeners = {};
            this._closing = false;
            this._playReceived = false;
            this._openResolve = null;
          }
          addEventListener(name, fn) {
            if (!this._listeners[name]) this._listeners[name] = [];
            this._listeners[name].push(fn);
          }
          _emit(name, ev) {
            window.__emssTransitions.push(name);
            var fns = this._listeners[name] || [];
            for (var i = 0; i < fns.length; i++) fns[i](ev || {});
          }
          _attachToVideo() {
            var selfSrc = this;
            if (selfSrc.readyState === 'detached') {
              setTimeout(function () {
                if (selfSrc.readyState === 'detached') {
                  selfSrc.readyState = 'closed';
                  selfSrc._emit('sourceclosed');
                }
              }, 3);
            }
          }
          _onVideoPlay() {
            this._playReceived = true;
            if (this.readyState === 'open-pending' && this._openResolve) {
              var done = this._openResolve;
              this._openResolve = null;
              var selfSrc = this;
              setTimeout(function () {
                selfSrc.readyState = 'open';
                mainRpc({ op: 'emss_set_open', open: true });
                for (var i = 0; i < selfSrc.tracks.length; i++) selfSrc.tracks[i].isOpen = true;
                selfSrc._emit('sourceopen');
                for (var j = 0; j < selfSrc.tracks.length; j++) selfSrc.tracks[j]._emit('trackopen');
                done();
              }, 4);
            }
          }
          _addTrack(kind, cfg) {
            if (this.readyState !== 'closed') {
              var err = new Error("Adding new tracks is allowed only in 'closed' state (currently " + this.readyState + ")");
              window.__emssErrors.push(err.message);
              throw err;
            }
            if (kind === 'video') {
              var v = validateVideoConfig(cfg);
              if (v !== 'ConfigSupported') {
                var ce = new Error('EMSS rejected video config: ' + v + ' (' + cfg.mimeType + ')');
                ce.name = v;
                window.__emssErrors.push(ce.message);
                throw ce;
              }
            }
            var t = new StubTrack(kind, cfg);
            this.tracks.push(t);
            mainRpc({ op: 'emss_register_track', trackId: t.trackId, kind: kind, sessionId: 1 });
            return t;
          }
          addVideoTrackAsync(cfg) {
            var selfSrc = this;
            return new Promise(function (resolve, reject) {
              setTimeout(function () {
                try { resolve(selfSrc._addTrack('video', cfg)); } catch (e) { reject(e); }
              }, 2);
            });
          }
          addAudioTrackAsync(cfg) {
            var selfSrc = this;
            return new Promise(function (resolve, reject) {
              setTimeout(function () {
                try { resolve(selfSrc._addTrack('audio', cfg)); } catch (e) { reject(e); }
              }, 2);
            });
          }
          open() {
            if (this.tracks.length === 0) throw new Error('Cannot open with no tracks attached');
            var selfSrc = this;
            selfSrc.readyState = 'open-pending';
            selfSrc._emit('sourceopenpending');
            return new Promise(function (resolve) {
              selfSrc._openResolve = resolve;
              if (selfSrc._playReceived) selfSrc._onVideoPlay();
            });
          }
          flush() { mainRpc({ op: 'emss_flush' }); }
          close() {
            var selfSrc = this;
            for (var i = 0; i < selfSrc.tracks.length; i++) selfSrc.tracks[i].isOpen = false;
            mainRpc({ op: 'emss_set_open', open: false });
            selfSrc._closing = true;
            return new Promise(function (resolve) {
              setTimeout(function () {
                selfSrc._closing = false;
                selfSrc.readyState = 'closed';
                selfSrc._emit('sourceclosed');
                resolve();
              }, 4);
            });
          }
          destroy() {
            if (this._closing) {
              var err = new Error('CloseInProgressError');
              err.name = 'CloseInProgressError';
              window.__emssErrors.push('CloseInProgressError');
              throw err;
            }
          }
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
    let quirksSrc = '';
    let runtimeSrc = '';
    let workerSrc = '';
    let configXml = '';
    for (const entry of readZipEntries(readFileSync(wgtPath))) {
      const dest = join(unpacked, entry.name);
      mkdirSync(dirname(dest), { recursive: true });
      writeFileSync(dest, entry.data);
      if (entry.name === 'nightjar_tizen_wasm.wasm') wasmBase64 = entry.data.toString('base64');
      if (entry.name === 'tizen-tv-quirks.js') quirksSrc = entry.data.toString('utf8');
      if (entry.name === 'tizen-wasm-runtime.js') runtimeSrc = entry.data.toString('utf8');
      if (entry.name === 'tizen-wasm-worker.js') workerSrc = entry.data.toString('utf8');
      if (entry.name === 'config.xml') configXml = entry.data.toString('utf8');
    }
    assert.ok(wasmBase64.length > 0, 'nightjar_tizen_wasm.wasm must be bundled inside .wgt');
    assert.ok(quirksSrc.length > 0 && runtimeSrc.length > 0 && workerSrc.length > 0);
    const origIndexHtml = readFileSync(join(unpacked, 'index.html'), 'utf8');
    const workerBlobSrc = buildWorkerBlobSource({ proxyPort: proxy.port, quirksSrc, runtimeSrc, workerSrc });

    // =========================================================================
    // SCENARIO 1: Auto-discovery in dedicated Worker -> first picture in <= 8 presses
    //             + Video Visibility Screenshot Pixel Proof + Pause/Resume + 10x Stop/Start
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
        discoveryOptions: { http_port: HOST_HTTP_PORT, connect_timeout_ms: 150, batch_size: 16, allow_loopback: true },
      }),
    );

    const browser1 = await launchChromiumPage(chrome, join(temp, 'profile-auto'));
    try {
      const { cdp } = browser1;
      await cdp.send('Page.navigate', { url: `${pathToFileURL(autoIndex).href}?lang=en` });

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

      // --- VIDEO VISIBILITY & UNMUTED SCREENSHOT PROOF (REVIEW-TIZEN.md Critical #1) ---
      // Paint a bright green surface on #stream-video (simulating decoded TV hardware video
      // plane), verify #stream-video is unmuted, visible, unoccluded by #app, and that a
      // real Chromium PNG screenshot actually shows the green video pixels at viewport center!
      const visCheck = await cdp.eval(`(() => {
        const vid = document.getElementById('stream-video');
        const app = document.getElementById('app');
        const streamRoot = document.querySelector('.stream-root');
        vid.style.background = '#00e640';
        const appBg = getComputedStyle(app).backgroundColor;
        const rootBg = streamRoot ? getComputedStyle(streamRoot).backgroundColor : '';
        const stack = document.elementsFromPoint(960, 540).map(e => e.id || e.className || e.tagName);
        return {
          muted: vid.muted,
          display: getComputedStyle(vid).display,
          appBg,
          rootBg,
          stack,
          screenSaverCalls: window.__screenSaverCalls.slice(),
          emssErrors: window.__emssErrors.slice(),
          transitions: window.__emssTransitions.slice(),
          codecNotice: window.NightjarTizenApp.getState().codecNotice,
        };
      })()`);
      assert.equal(visCheck.muted, false, '<video> must be unmuted during live stream');
      assert.equal(visCheck.display, 'block', '<video> must be display:block');
      assert.ok(visCheck.appBg === 'rgba(0, 0, 0, 0)' || visCheck.appBg === 'transparent', `#app must be transparent during stream, got ${visCheck.appBg}`);
      assert.ok(visCheck.rootBg === 'rgba(0, 0, 0, 0)' || visCheck.rootBg === 'transparent', `.stream-root must be transparent, got ${visCheck.rootBg}`);
      assert.ok(visCheck.stack.includes('stream-video'), `stream-video missing from hit stack: ${visCheck.stack}`);
      assert.equal(visCheck.emssErrors.length, 0, `unexpected EMSS errors: ${visCheck.emssErrors}`);
      assert.ok(visCheck.transitions.includes('sourceclosed') && visCheck.transitions.includes('sourceopenpending') && visCheck.transitions.includes('sourceopen'));
      assert.equal(visCheck.screenSaverCalls[visCheck.screenSaverCalls.length - 1], 0, 'screensaver must be OFF during stream');
      assert.ok(visCheck.codecNotice && visCheck.codecNotice.includes('Using '), `expected plain-words codec notice, got ${visCheck.codecNotice}`);

      // Capture real PNG from Chromium and decode center pixel (960, 540) to prove video isn't occluded!
      const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
      const pngBuf = Buffer.from(shot.data, 'base64');
      // Verify the rendered center pixel via an in-page 2D canvas draw of the captured PNG!
      const centerRgb = await cdp.eval(`new Promise((resolve, reject) => {
        const img = new Image();
        img.onload = () => {
          const c = document.createElement('canvas');
          c.width = img.width; c.height = img.height;
          const ctx = c.getContext('2d');
          ctx.drawImage(img, 0, 0);
          const px = ctx.getImageData(Math.floor(img.width / 2), Math.floor(img.height / 2), 1, 1).data;
          resolve([px[0], px[1], px[2], px[3]]);
        };
        img.onerror = reject;
        img.src = 'data:image/png;base64,' + ${JSON.stringify(shot.data)};
      })`);
      assert.ok(
        centerRgb[1] > 180 && centerRgb[0] < 40,
        `Captured screenshot center pixel MUST show green video plane (not opaque purple overlay!), got RGBA=${JSON.stringify(centerRgb)}`,
      );

      // --- REAL WORKER PAUSE / RESUME (visibilitychange hidden -> visible) ---
      const vBeforePause = proxy.emssState.videoPackets;
      await cdp.eval(`(() => {
        Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' });
        document.dispatchEvent(new Event('visibilitychange'));
      })()`);
      await waitUntil(async () => proxy.emssState.closed >= 1, 5_000);
      assert.equal(
        await cdp.eval('window.__screenSaverCalls[window.__screenSaverCalls.length - 1]'),
        1,
        'screensaver must be restored ON when app is hidden',
      );
      await cdp.eval(`(() => {
        Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' });
        document.dispatchEvent(new Event('visibilitychange'));
      })()`);
      const resumedOk = await waitUntil(async () => proxy.emssState.videoPackets > vBeforePause + 1, 8_000);
      assert.ok(resumedOk, 'Worker + EMSS must resume video packets cleanly after visibilitychange hidden->visible');
      assert.equal(
        await cdp.eval('window.__emssErrors.length'),
        0,
        'zero EMSS/CloseInProgress errors after pause/resume',
      );
      assert.equal(
        await cdp.eval('window.__screenSaverCalls[window.__screenSaverCalls.length - 1]'),
        0,
        'screensaver must be OFF again after visibility resume',
      );

      // --- 10x STOP / START CYCLES THROUGH REAL WORKER + STRICT ASYNC EMSS ---
      for (let cycle = 1; cycle <= 10; cycle++) {
        await cdp.eval(`window.NightjarTizenApp.handleAction('disconnect')`);
        await waitUntil(async () => !(await cdp.eval('window.NightjarTizenApp.getState().streamActive')), 5_000);
        const beforeCycle = proxy.emssState.videoPackets;
        await cdp.eval(`window.NightjarTizenApp.handleAction('launch-selected')`);
        const cycleOk = await waitUntil(async () => {
          const st = await cdp.eval(`({ active: window.NightjarTizenApp.getState().streamActive, err: window.NightjarTizenApp.getState().error })`);
          if (st.err) throw new Error(`cycle ${cycle} error: ${st.err}`);
          return st.active && proxy.emssState.videoPackets > beforeCycle ? st : null;
        }, 10_000);
        assert.ok(cycleOk, `stop/start cycle ${cycle}/10 failed to deliver video packets`);
      }
      assert.equal(await cdp.eval('window.__emssErrors.length'), 0, 'zero EMSS errors across 10x stop/start cycles');

      // --- >14 GAMES PAGINATION + REMOVE PC + BACK EXIT CONFIRM ---
      await cdp.eval(`window.NightjarTizenApp.handleAction('quit-game')`);
      await waitUntil(async () => !(await cdp.eval('window.NightjarTizenApp.getState().streamActive')), 5_000);
      const uxChecks = await cdp.eval(`(() => {
        const app = window.NightjarTizenApp;
        const st = app.getState();
        // Inject 20 games and verify pagination past 14 works cleanly.
        const twenty = [];
        for (let i = 1; i <= 20; i++) twenty.push({ id: i, title: 'Game ' + i });
        st.apps = twenty;
        app.navigate('apps');
        const page0Text = document.getElementById('app').innerText;
        app.handleAction('apps-next');
        const page1Text = document.getElementById('app').innerText;
        // Test Remove PC on PCs page.
        app.navigate('pcs');
        const hostsBefore = st.hosts.length;
        app.handleAction('ask-remove-pc');
        const removeModal = st.modal;
        app.handleAction('remove-confirm');
        const hostsAfter = st.hosts.length;
        // Test Back on root screen shows exit confirmation and Quit triggers tizen.application.exit().
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', keyCode: 27, cancelable: true }));
        const exitModal = st.modal;
        app.handleAction('exit-app');
        return {
          page0Has14: page0Text.includes('Game 14'),
          page1Has20: page1Text.includes('Game 20'),
          hostsBefore,
          removeModal,
          hostsAfter,
          exitModal,
          exitCalled: window.__exitCalled,
        };
      })()`);
      assert.equal(uxChecks.page0Has14, true);
      assert.equal(uxChecks.page1Has20, true, 'Library must paginate beyond 14 games');
      assert.equal(uxChecks.hostsBefore, 1);
      assert.equal(uxChecks.removeModal, 'remove-pc');
      assert.equal(uxChecks.hostsAfter, 0, 'Remove PC must remove saved PC');
      assert.equal(uxChecks.exitModal, 'exit-confirm');
      assert.equal(uxChecks.exitCalled, true);

      console.log(
        `[STEP B WORKER E2E] Auto-discovery (${autoKeys} presses <=8), video-visible PNG RGB=${JSON.stringify(centerRgb)}, pause/resume, 10x stop/start, screensaver, >14 games, Remove PC, Back exit all PASSED (video=${proxy.emssState.videoPackets}, audio=${proxy.emssState.audioPackets})`,
      );
    } finally {
      await browser1.close();
    }

    // =========================================================================
    // SCENARIO 1B: 2021 TV WITHOUT AV1 (ValidateVideoConfig rejects AV1)
    //              - Pinned AV1 MUST fail with clear message (NO silent H.264 fallback!)
    //              - Automatic MUST drop AV1 cleanly and show plain-words codec notice!
    // =========================================================================
    proxy.resetEmss();
    const noAv1Index = join(unpacked, 'index-no-av1.html');
    writeFileSync(
      noAv1Index,
      buildStubbedIndexHtml(origIndexHtml, {
        wasmBase64,
        workerBlobSrc,
        proxyPort: proxy.port,
        tvIp: '127.0.0.1',
        pin: info.pin,
        configXml,
        disableAv1: true,
        discoveryOptions: { http_port: HOST_HTTP_PORT, connect_timeout_ms: 150, batch_size: 16, allow_loopback: true },
      }),
    );
    const browserNoAv1 = await launchChromiumPage(chrome, join(temp, 'profile-no-av1'));
    try {
      const { cdp } = browserNoAv1;
      await cdp.send('Page.navigate', { url: `${pathToFileURL(noAv1Index).href}?lang=en` });
      await waitUntil(async () => (await cdp.eval('window.NightjarTizenApp && window.NightjarTizenApp.getState().discoveredHosts.length >= 1')), 8_000);
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter' });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter' });
      await waitUntil(async () => (await cdp.eval('window.NightjarTizenApp.getState().page === "home" && window.NightjarTizenApp.getState().apps.length > 0')), 10_000);

      // Pin AV1 on a TV without AV1 hardware -> MUST refuse immediately, zero silent H.264 fallback!
      await cdp.eval(`(() => {
        const st = window.NightjarTizenApp.getState();
        st.settings.codec = 'AV1';
        window.NightjarTizenApp.handleAction('launch-selected');
      })()`);
      const av1Refused = await waitUntil(async () => {
        const s = await cdp.eval('({ starting: window.NightjarTizenApp.getState().streamStarting, active: window.NightjarTizenApp.getState().streamActive, err: window.NightjarTizenApp.getState().error })');
        return !s.starting && s.err ? s : null;
      }, 6_000);
      assert.ok(av1Refused, 'Pinned AV1 on non-AV1 TV must refuse with clear error');
      assert.equal(av1Refused.active, false);
      assert.match(av1Refused.err, /does not support AV1/i);

      // Switch to Automatic -> probes ValidateVideoConfig, drops AV1, streams cleanly with notice!
      await cdp.eval(`(() => {
        const st = window.NightjarTizenApp.getState();
        st.settings.codec = 'Automatic';
        window.NightjarTizenApp.handleAction('launch-selected');
      })()`);
      const autoOk = await waitUntil(async () => {
        const s = await cdp.eval('({ active: window.NightjarTizenApp.getState().streamActive, codecNotice: window.NightjarTizenApp.getState().codecNotice, err: window.NightjarTizenApp.getState().error })');
        if (s.err) throw new Error(`unexpected Auto error on no-AV1 TV: ${s.err}`);
        return s.active && proxy.emssState.videoPackets >= 1 ? s : null;
      }, 10_000);
      assert.ok(autoOk);
      assert.match(autoOk.codecNotice, /AV1 not supported/i);
      await cdp.eval(`window.NightjarTizenApp.handleAction('quit-game')`);
      await waitUntil(async () => !(await cdp.eval('window.NightjarTizenApp.getState().streamActive')), 5_000);
      console.log(`[STEP B NO-AV1 TV E2E] Pinned AV1 refused cleanly; Automatic streamed with notice: "${autoOk.codecNotice}"`);
    } finally {
      await browserNoAv1.close();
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
      await cdp.send('Page.navigate', { url: `${pathToFileURL(manualIndex).href}?lang=en` });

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
      await cdp.send('Page.navigate', { url: `${pathToFileURL(cancelIndex).href}?lang=en` });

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
