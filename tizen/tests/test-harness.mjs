// Shared test harness for Samsung Tizen TV Node + headless Chromium tests.
// Centralizes Chromium CDP launching, `tizen_test_host` lifecycle, VM runtime
// loading, and ONE strict Samsung TV WebAPI / EMSS / Sockets browser stand-in
// derived from Samsung's Emscripten 1.39.4.7 SDK and Tizen 6.0-9.0 Web API docs.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { readZipEntries } from '../tools/verify-wgt.mjs';

export const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const REPO_ROOT = resolve(HERE, '..', '..');
export const WASM_PATH = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);
export const HOST_BIN =
  process.env.NIGHTJAR_TIZEN_TEST_HOST && existsSync(process.env.NIGHTJAR_TIZEN_TEST_HOST)
    ? process.env.NIGHTJAR_TIZEN_TEST_HOST
    : join(REPO_ROOT, 'target', 'debug', 'examples', 'tizen_test_host');

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export function findChromium() {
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

export async function waitForJson(url, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.ok) return await res.json();
    } catch {}
    await sleep(100);
  }
  throw new Error(`Timed out waiting for ${url}`);
}

export async function waitUntil(fn, timeoutMs = 10_000, intervalMs = 50, { throwOnTimeout = true } = {}) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = await fn();
    if (val) return val;
    await sleep(intervalMs);
  }
  if (throwOnTimeout) throw new Error(`waitUntil timed out after ${timeoutMs}ms`);
  return null;
}

export class CdpClient {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.events = [];
    this.exceptions = [];
    ws.addEventListener('message', (event) => {
      const msg = JSON.parse(String(event.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve: res, reject: rej } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) rej(new Error(msg.error.message));
        else res(msg.result);
      } else {
        this.events.push(msg);
        if (msg.method === 'Runtime.exceptionThrown') this.exceptions.push(msg.params);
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
      const desc = res.exceptionDetails.exception?.description || res.exceptionDetails.text;
      throw new Error(`Chromium eval error: ${desc}`);
    }
    return res.result?.value;
  }
}

export async function launchChromium({
  chrome = findChromium(),
  profileDir = null,
  windowSize = null,
  cpuThrottlingRate = null,
  disableWebSecurity = false,
  enablePage = true,
} = {}) {
  if (!chrome) return null;
  const ownProfile = !profileDir;
  const dir = profileDir || mkdtempSync(join(tmpdir(), 'nightjar-tizen-chrome-'));
  mkdirSync(dir, { recursive: true });
  const args = [
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--disable-dev-shm-usage',
    ...(disableWebSecurity ? ['--disable-web-security'] : []),
    ...(windowSize ? [`--window-size=${windowSize}`] : []),
    `--user-data-dir=${dir}`,
    '--remote-debugging-port=0',
    'about:blank',
  ];
  const proc = spawn(chrome, args, { stdio: ['ignore', 'ignore', 'pipe'] });
  let ws = null;
  try {
    const port = await new Promise((resolvePromise, reject) => {
      let buf = '';
      const timer = setTimeout(() => reject(new Error('Chromium DevTools port timeout')), 10_000);
      proc.stderr.on('data', (chunk) => {
        buf += chunk.toString('utf8');
        const m = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/.exec(buf);
        if (m) {
          clearTimeout(timer);
          resolvePromise(Number(m[1]));
        }
      });
      proc.once('exit', (code) => {
        clearTimeout(timer);
        reject(new Error(`Chromium exited early (${code}): ${buf}`));
      });
    });

    const targets = await waitForJson(`http://127.0.0.1:${port}/json/list`);
    const pageTarget = targets.find((x) => x.type === 'page');
    if (!pageTarget?.webSocketDebuggerUrl) throw new Error('No Chromium page target found');

    ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
    await new Promise((res, rej) => {
      ws.addEventListener('open', res, { once: true });
      ws.addEventListener('error', rej, { once: true });
    });

    const cdp = new CdpClient(ws);
    await cdp.send('Runtime.enable');
    if (enablePage) await cdp.send('Page.enable');
    if (windowSize) {
      const [width, height] = windowSize.split(',').map(Number);
      await cdp.send('Emulation.setDeviceMetricsOverride', {
        width,
        height,
        deviceScaleFactor: 1,
        mobile: false,
      });
    }
    if (cpuThrottlingRate) {
      await cdp.send('Emulation.setCPUThrottlingRate', { rate: cpuThrottlingRate });
    }

    async function close() {
      ws?.close();
      if (proc.exitCode === null) {
        const exited = new Promise((r) => proc.once('exit', r));
        proc.kill('SIGTERM');
        await Promise.race([exited, sleep(2000)]);
      }
      if (ownProfile) rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
    }
    return { cdp, proc, ws, close };
  } catch (err) {
    ws?.close();
    try { proc.kill('SIGKILL'); } catch {}
    if (ownProfile) rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
    throw err;
  }
}

export function unpackWgtToDir(wgtPath, destDir) {
  mkdirSync(destDir, { recursive: true });
  const entries = readZipEntries(readFileSync(wgtPath));
  const map = new Map();
  for (const entry of entries) {
    const dest = join(destDir, entry.name);
    mkdirSync(dirname(dest), { recursive: true });
    writeFileSync(dest, entry.data);
    map.set(entry.name, entry.data);
  }
  return { entries, map };
}

export function startTestHost(extraEnv = {}) {
  const proc = spawn(HOST_BIN, [], {
    cwd: REPO_ROOT,
    env: { ...process.env, NIGHTJAR_TEST_PIN: '4321', ...extraEnv },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let stderr = '';
  let buf = '';
  const lineWaiters = [];
  proc.stderr.on('data', (d) => { stderr += d.toString('utf8'); });
  proc.stdout.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    let nl;
    while ((nl = buf.indexOf('\n')) !== -1) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      for (let i = 0; i < lineWaiters.length; i++) {
        if (lineWaiters[i].match(line)) {
          const [w] = lineWaiters.splice(i, 1);
          w.resolve(line);
          break;
        }
      }
    }
  });
  proc.once('exit', (code) => {
    while (lineWaiters.length > 0) {
      const w = lineWaiters.shift();
      w.reject(new Error(`tizen_test_host exited (${code}). stderr:\n${stderr}`));
    }
  });

  function waitLine(prefix, timeoutMs = 20_000) {
    return new Promise((res, rej) => {
      const timer = setTimeout(() => {
        rej(new Error(`Timed out waiting for ${prefix} from tizen_test_host\nstderr:\n${stderr}`));
      }, timeoutMs);
      lineWaiters.push({
        match: (line) => line.startsWith(prefix),
        resolve: (line) => { clearTimeout(timer); res(line.slice(prefix.length)); },
        reject: (err) => { clearTimeout(timer); rej(err); },
      });
    });
  }

  return {
    proc,
    getStderr: () => stderr,
    ready: async () => JSON.parse(await waitLine('READY:')),
    stats: async () => {
      const p = waitLine('STATS:', 5000);
      proc.stdin.write('STATS\n');
      return JSON.parse(await p);
    },
    triggerRumble: async () => {
      const p = waitLine('RUMBLE:', 5000);
      proc.stdin.write('RUMBLE\n');
      return Number(await p);
    },
    stop: async (killSignal = null) => {
      if (proc.exitCode !== null) return;
      if (killSignal) {
        proc.kill(killSignal);
      } else {
        try { proc.stdin.write('QUIT\n'); proc.stdin.end(); } catch {}
      }
      await new Promise((r) => {
        const t = setTimeout(() => { try { proc.kill('SIGKILL'); } catch {} r(); }, 3000);
        proc.once('exit', () => { clearTimeout(t); r(); });
      });
    },
  };
}

export function loadTizenScriptsInVm(files, overrides = {}) {
  const sandbox = {
    globalThis: null,
    console,
    TextDecoder,
    TextEncoder,
    Uint8Array,
    Uint32Array,
    DataView,
    BigInt,
    Map,
    Array,
    Object,
    Math,
    Date,
    Error,
    TypeError,
    Promise,
    WebAssembly,
    setTimeout,
    clearTimeout,
    crypto: 'crypto' in overrides ? overrides.crypto : globalThis.crypto,
    performance: globalThis.performance,
    URL: {
      createObjectURL: () => 'blob:tizen-stub/emss-0',
      revokeObjectURL: () => {},
    },
    ...overrides,
  };
  sandbox.globalThis = sandbox;
  for (const rel of files) {
    const abs = resolve(HERE, rel);
    vm.runInNewContext(readFileSync(abs, 'utf8'), sandbox, { filename: abs });
  }
  return sandbox;
}

/**
 * Generates an inline browser `<script>` implementing Samsung's documented TV WebAPIs
 * and strict EMSS state machine (enforcing 3-arg ValidateVideoConfig, 1-arg
 * ValidateAudioConfig, async closed->open-pending ignoring early video.play(),
 * CloseInProgressError, mandatory-key refusal on registerKey, and privilege checks).
 */
export function buildStrictBrowserTizenScript({
  configXml = '',
  tvIp = '203.0.113.42',
  omitWebApisNetwork = false,
  systemInfoIp = null,
  includeEmss = true,
  proxyPort = null,
  disableAv1 = false,
  rejectUltraLowVideo = false,
  rejectSurroundAudio = false,
  includeFilesystem = false,
} = {}) {
  const hasNetPriv = !configXml || configXml.includes('http://developer.samsung.com/privilege/network.public');
  const hasInputPriv = !configXml || configXml.includes('http://tizen.org/privilege/tv.inputdevice');
  const hasFsRead = configXml.includes('http://tizen.org/privilege/filesystem.read');
  const hasFsWrite = configXml.includes('http://tizen.org/privilege/filesystem.write');

  return `
    window.__screenSaverCalls = [];
    window.__registeredKeys = [];
    window.__exitCalled = false;
    window.__emssTransitions = [];
    window.__emssErrors = [];
    window.__savedFiles = {};
    (function () {
      function makeWebApiErr(name, msg) {
        var e = new Error(msg || name);
        e.name = name;
        return e;
      }
      var MANDATORY_KEYS = ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Enter', 'Back', 'Return'];
      window.webapis = {
        productinfo: { getDuid: function () { return 'STUB_TV_DUID'; } },
        appcommon: {
          AppCommonScreenSaverState: { SCREEN_SAVER_OFF: 0, SCREEN_SAVER_ON: 1 },
          setScreenSaver: function (state, onSuccess, onError) {
            if (arguments.length < 1 || (state !== 0 && state !== 1)) {
              throw makeWebApiErr('TypeMismatchError', 'setScreenSaver requires AppCommonScreenSaverState 0 or 1');
            }
            window.__screenSaverCalls.push(state);
            if (typeof onSuccess === 'function') onSuccess();
          },
        },
      };
      if (!${JSON.stringify(omitWebApisNetwork)}) {
        window.webapis.network = {
          getIp: function () {
            if (!${JSON.stringify(hasNetPriv)}) {
              throw makeWebApiErr('SecurityError', 'Missing network.public privilege in config.xml');
            }
            if (!${JSON.stringify(tvIp)}) {
              throw makeWebApiErr('InvalidStateError', 'No active network connection');
            }
            return ${JSON.stringify(tvIp)};
          },
        };
      }
      window.tizen = {
        tvinputdevice: {
          registerKey: function (keyName) {
            if (arguments.length < 1 || typeof keyName !== 'string' || !keyName) {
              throw makeWebApiErr('InvalidValuesError', 'registerKey requires a non-empty keyName string');
            }
            if (!${JSON.stringify(hasInputPriv)}) {
              throw makeWebApiErr('SecurityError', 'Missing tv.inputdevice privilege');
            }
            if (MANDATORY_KEYS.indexOf(keyName) !== -1) {
              throw makeWebApiErr('InvalidValuesError', 'Cannot register mandatory key: ' + keyName);
            }
            window.__registeredKeys.push(keyName);
          },
        },
        systeminfo: {
          getPropertyValue: function (prop, onSuccess, onError) {
            if (arguments.length < 2 || typeof prop !== 'string' || typeof onSuccess !== 'function') {
              throw makeWebApiErr('TypeMismatchError', 'getPropertyValue requires (property, successCallback)');
            }
            var sysIp = ${JSON.stringify(systemInfoIp)};
            setTimeout(function () {
              if ((prop === 'ETHERNET_NETWORK' || prop === 'WIFI_NETWORK') && sysIp) {
                onSuccess({ ipAddress: sysIp, status: 'CONNECTED' });
              } else if (typeof onError === 'function') {
                onError(makeWebApiErr('NotSupportedError', 'No IP for ' + prop));
              }
            }, 10);
          },
        },
        application: {
          getCurrentApplication: function () {
            return { exit: function () { window.__exitCalled = true; } };
          },
        },
      };
      if (${JSON.stringify(includeFilesystem)}) {
        window.tizen.filesystem = {
          resolve: function (loc, onSuccess, onError, mode) {
            if (arguments.length < 2 || typeof loc !== 'string' || typeof onSuccess !== 'function') {
              throw makeWebApiErr('TypeMismatchError', 'filesystem.resolve requires (location, onsuccess)');
            }
            if (!${JSON.stringify(hasFsRead)} || ((mode === 'rw' || mode === 'w') && !${JSON.stringify(hasFsWrite)})) {
              if (typeof onError === 'function') onError(makeWebApiErr('SecurityError', 'Missing filesystem privilege'));
              return;
            }
            var dir = {
              resolve: function (name) {
                if (!(name in window.__savedFiles)) throw makeWebApiErr('NotFoundError', name);
                return {
                  openStream: function (m, ok, err) {
                    if (arguments.length < 2) throw makeWebApiErr('TypeMismatchError', 'openStream requires mode+cb');
                    ok({ write: function (t) { window.__savedFiles[name] = t; }, close: function () {} });
                  },
                };
              },
              createFile: function (name) {
                window.__savedFiles[name] = '';
                return dir.resolve(name);
              },
            };
            setTimeout(function () { onSuccess(dir); }, 5);
          },
        };
      }
      if (!${JSON.stringify(includeEmss)}) return;

      var proxyPort = ${JSON.stringify(proxyPort)};
      var disableAv1Flag = ${JSON.stringify(Boolean(disableAv1))};
      var rejectUltraLowFlag = ${JSON.stringify(Boolean(rejectUltraLowVideo))};
      var rejectSurroundFlag = ${JSON.stringify(Boolean(rejectSurroundAudio))};
      var VALID_LATENCY = ['latency-mode-normal', 'latency-mode-low', 'latency-mode-ultra-low'];
      var VALID_RENDER = ['rendering-mode-media-element', 'rendering-mode-video-texture'];

      function mainRpc(payload) {
        if (!proxyPort) return { ok: true };
        var xhr = new XMLHttpRequest();
        xhr.open('POST', 'http://127.0.0.1:' + proxyPort + '/sock', false);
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

      function validateVideo(cfg, latencyMode, renderingMode) {
        if (arguments.length < 3) {
          throw new TypeError("Failed to execute 'ValidateVideoConfig': 3 arguments required, got " + arguments.length);
        }
        if (VALID_LATENCY.indexOf(latencyMode) === -1) throw new TypeError('Invalid latencyMode: ' + latencyMode);
        if (VALID_RENDER.indexOf(renderingMode) === -1) throw new TypeError('Invalid renderingMode: ' + renderingMode);
        if (rejectUltraLowFlag && latencyMode === 'latency-mode-ultra-low') return 'ConfigInvalidCodecError';
        if (!cfg || !cfg.mimeType || !cfg.width || !cfg.height || !cfg.framerateNum) return 'ConfigInvalidConfigError';
        var m = String(cfg.mimeType);
        if (m === 'video/av1') return 'ConfigInvalidMimeTypeError';
        if (/codecs="hvc1\\./i.test(m)) return 'ConfigInvalidCodecError';
        if (disableAv1Flag && /av01\\./i.test(m)) return 'ConfigInvalidCodecError';
        if (/av01\\./i.test(m) && cfg.framerateNum > 60) return 'ConfigInvalidFramerateError';
        if (/avc1\\.640028/i.test(m) && (cfg.width > 1920 || cfg.framerateNum > 30)) return 'ConfigInvalidCodecError';
        if (/hev1\\..*L153/i.test(m) && cfg.width >= 3840 && cfg.framerateNum > 60) return 'ConfigInvalidCodecError';
        if (!/codecs="(avc1\\.|hev1\\.|av01\\.)/.test(m)) return 'ConfigInvalidCodecError';
        return 'ConfigSupported';
      }
      function validateAudio(cfg) {
        if (arguments.length < 1 || !cfg || typeof cfg !== 'object') {
          throw new TypeError("Failed to execute 'ValidateAudioConfig': 1 argument required");
        }
        if (cfg.sampleFormat !== 'SampleFormatS16') return 'ConfigInvalidSampleFormatError';
        if (rejectSurroundFlag && cfg.channelLayout !== 'ChannelLayoutStereo') return 'ConfigInvalidChannelLayoutError';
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
      StubTrack.ValidateVideoConfig = validateVideo;
      StubTrack.ValidateAudioConfig = validateAudio;

      window.tizentvwasm = {
        availableApis: [
          { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
          { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] },
        ],
        ElementaryMediaTrack: StubTrack,
        ElementaryMediaStreamSource: class {
          constructor(latencyMode, renderingMode) {
            if (arguments.length < 1) throw new TypeError('EMSS constructor requires mode');
            this.__isStubEmss = true;
            this.latencyMode = latencyMode;
            this.renderingMode = renderingMode || 'rendering-mode-media-element';
            this.readyState = 'detached';
            this.tracks = [];
            this._listeners = {};
            this._opening = false;
            this._closing = false;
            this._destroyed = false;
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
            // Real Samsung TV ignores play() called while readyState !== 'open-pending'.
            if (this.readyState !== 'open-pending') return;
            if (this._openResolve) {
              var done = this._openResolve;
              this._openResolve = null;
              var selfSrc = this;
              setTimeout(function () {
                if (selfSrc._destroyed || selfSrc._closing) return;
                selfSrc._opening = false;
                selfSrc.readyState = 'open';
                mainRpc({ op: 'emss_set_open', open: true });
                for (var i = 0; i < selfSrc.tracks.length; i++) selfSrc.tracks[i].isOpen = true;
                // Real Tizen emulator emits trackopen BEFORE sourceopen.
                for (var j = 0; j < selfSrc.tracks.length; j++) selfSrc.tracks[j]._emit('trackopen');
                selfSrc._emit('sourceopen');
                done();
              }, 3);
            }
          }
          _addTrack(kind, cfg) {
            if (this._destroyed) throw makeWebApiErr('AlreadyDestroyedError', 'EMSS destroyed');
            if (this.readyState !== 'closed') {
              var err = makeWebApiErr(
                this.readyState === 'detached' ? 'SourceNotAttachedError' : 'SourceMustBeClosedError',
                "Adding tracks allowed only in 'closed' state (currently " + this.readyState + ")",
              );
              window.__emssErrors.push(err.message);
              throw err;
            }
            if (kind === 'video') {
              var v = validateVideo(cfg, this.latencyMode, this.renderingMode);
              if (v !== 'ConfigSupported') {
                var ce = makeWebApiErr(v, 'EMSS rejected video config: ' + v + ' (' + cfg.mimeType + ')');
                window.__emssErrors.push(ce.message);
                throw ce;
              }
            } else {
              var av = validateAudio(cfg);
              if (av !== 'ConfigSupported') {
                var ae = makeWebApiErr(av, 'EMSS rejected audio config: ' + av);
                window.__emssErrors.push(ae.message);
                throw ae;
              }
            }
            var t = new StubTrack(kind, cfg);
            this.tracks.push(t);
            mainRpc({ op: 'emss_register_track', trackId: t.trackId, kind: kind, sessionId: 1 });
            return t;
          }
          addVideoTrack(cfg) { return this._addTrack('video', cfg); }
          addAudioTrack(cfg) { return this._addTrack('audio', cfg); }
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
            if (this._destroyed) throw makeWebApiErr('AlreadyDestroyedError', 'EMSS destroyed');
            if (this._closing) throw makeWebApiErr('CloseInProgressError', 'open while closing');
            if (this._opening) throw makeWebApiErr('OpenInProgressError', 'open already in progress');
            if (this.readyState !== 'closed') throw makeWebApiErr('InvalidStateError', 'open in ' + this.readyState);
            if (this.tracks.length === 0) throw makeWebApiErr('NoTracksAttachedError', 'no tracks');
            var selfSrc = this;
            selfSrc._opening = true;
            return new Promise(function (resolve) {
              selfSrc._openResolve = resolve;
              setTimeout(function () {
                if (selfSrc._destroyed || selfSrc._closing || !selfSrc._opening) return;
                selfSrc.readyState = 'open-pending';
                selfSrc._emit('sourceopenpending');
              }, 2);
            });
          }
          flush() {
            if (this._destroyed) throw makeWebApiErr('AlreadyDestroyedError', 'flush destroyed');
            if (this.readyState !== 'open') throw makeWebApiErr('InvalidStateError', 'flush in ' + this.readyState);
            mainRpc({ op: 'emss_flush' });
          }
          close() {
            if (this._destroyed) throw makeWebApiErr('AlreadyDestroyedError', 'close destroyed');
            if (this._closing) throw makeWebApiErr('CloseInProgressError', 'close in progress');
            var selfSrc = this;
            selfSrc._opening = false;
            selfSrc._openResolve = null;
            selfSrc._closing = true;
            for (var i = 0; i < selfSrc.tracks.length; i++) selfSrc.tracks[i].isOpen = false;
            mainRpc({ op: 'emss_set_open', open: false });
            return new Promise(function (resolve) {
              setTimeout(function () {
                selfSrc._closing = false;
                selfSrc.readyState = 'closed';
                selfSrc._emit('sourceclosed');
                resolve();
              }, 3);
            });
          }
          destroy() {
            if (this._destroyed) throw makeWebApiErr('AlreadyDestroyedError', 'already destroyed');
            if (this._closing) {
              var err = makeWebApiErr('CloseInProgressError', 'Cannot destroy EMSS while close() is in progress');
              window.__emssErrors.push(err.message);
              throw err;
            }
            this._destroyed = true;
          }
        },
        SideThreadElementaryMediaTrack: {
          appendPacketSync: refuseMainThread('SideThreadElementaryMediaTrack.appendPacketSync'),
          appendPacketAsync: refuseMainThread('SideThreadElementaryMediaTrack.appendPacketAsync'),
        },
        SocketsManager: {
          create: refuseMainThread('SocketsManager.create'),
          connect: refuseMainThread('SocketsManager.connect'),
          bind: refuseMainThread('SocketsManager.bind'),
          send: refuseMainThread('SocketsManager.send'),
          sendTo: refuseMainThread('SocketsManager.sendTo'),
          recv: refuseMainThread('SocketsManager.recv'),
          recvFrom: refuseMainThread('SocketsManager.recvFrom'),
          poll: refuseMainThread('SocketsManager.poll'),
          setSockOpt: refuseMainThread('SocketsManager.setSockOpt'),
          close: refuseMainThread('SocketsManager.close'),
        },
      };
    })();
  `;
}
