// Faithful, STRICT stub of Samsung's `tizentvwasm` browser globals derived directly
// from Samsung Emscripten 1.39.4.7's `src/library_tizen_tv_wasm.js`, `library_tizen_emss.js`,
// and `library_tizen_sockfs.js`.
//
// Enforces real Samsung TV constraints:
// - Strict EMSS state machine (`detached -> sourceclosed -> add*TrackAsync -> open ->
//   open-pending -> video.play() -> sourceopen + trackopen -> await close -> destroy`).
// - Throws `CloseInProgressError` if `destroy()` is called before async `close()` finishes.
// - Strict `ValidateVideoConfig` & `addVideoTrack*` checking real codec/level bounds
//   (rejects `avc1.640028` at 1080p60/4K60, `hvc1` tag, `'video/av1'`, `L153` at 4K120,
//   and optional `disableAv1: true` simulating 2020-2021 sets).
// - Strict `legacyTizen55: true` mode: throws generic `Error` (no `.name`, message-only
//   matching `library_tizen_emss.js:607-627`) and rejects `packet.sessionId !== undefined`.
// - Refuses `SocketsManager` and `SideThreadElementaryMediaTrack` on the main UI thread.

/**
 * Validates Samsung EMSS video MIME profile & level against (width, height, fps).
 * Rejects the exact broken codec strings caught in REVIEW-TIZEN.md.
 */
export function validateEmssVideoConfig(config, { rejectVideoMime = null, disableAv1 = false } = {}) {
  if (!config || !config.mimeType || !config.width || !config.height || !config.framerateNum) {
    return 'ConfigInvalidConfigError';
  }
  const mime = String(config.mimeType);
  if (rejectVideoMime && mime === rejectVideoMime) {
    return 'ConfigInvalidCodecError';
  }
  if (config.framerateNum > 120) {
    return 'ConfigInvalidFramerateError';
  }
  const w = Number(config.width);
  const h = Number(config.height);
  const fps = Number(config.framerateNum);
  const luma = w * h;
  const rate = luma * fps;

  // Bare 'video/av1' returns ConfigInvalidMimeTypeError on Samsung Tizen 7.0 emulator;
  // hvc1 (MP4 container tag instead of Annex-B hev1) is rejected for raw Annex-B streaming.
  if (mime === 'video/av1') {
    return 'ConfigInvalidMimeTypeError';
  }
  if (/codecs="hvc1\./i.test(mime)) {
    return 'ConfigInvalidCodecError';
  }

  // H.264 level checks (reject avc1.640028 at 1080p60 / 4K60!)
  const avc = /codecs="avc1\.6400([0-9A-Fa-f]{2})"/.exec(mime);
  if (avc) {
    const level = parseInt(avc[1], 16);
    const mbFrame = Math.ceil(w / 16) * Math.ceil(h / 16);
    const mbSec = mbFrame * fps;
    const limits = {
      0x1f: [3600, 108000],
      0x20: [5120, 216000],
      0x28: [8192, 245760], // Level 4.0: 1080p30 max
      0x29: [8192, 245760],
      0x2a: [8704, 522240], // Level 4.2: 1080p60
      0x32: [22080, 589824],
      0x33: [36864, 983040],
      0x34: [36864, 2073600], // Level 5.2: 4K60
      0x3c: [139264, 4177920], // Level 6.0: 4K120
    };
    const lim = limits[level];
    if (!lim || mbFrame > lim[0] || mbSec > lim[1]) {
      return 'ConfigInvalidCodecError';
    }
    return 'ConfigSupported';
  }

  // HEVC level checks (must be hev1.* and meet luma/rate bounds; reject L153 at 4K120!)
  const hev = /codecs="hev1\.[12]\.\d+\.L(\d+)\.B0"/.exec(mime);
  if (hev) {
    const lvl = Number(hev[1]);
    const limits = {
      90: [552960, 16588800],
      93: [983040, 33177600],
      120: [2228224, 66846720],
      123: [2228224, 133693440],
      150: [8912896, 267386880],
      153: [8912896, 534773760], // Level 5.1: 4K60 max
      156: [8912896, 1069547520], // Level 5.2: 4K120
    };
    const lim = limits[lvl];
    if (!lim || luma > lim[0] || rate > lim[1]) {
      return 'ConfigInvalidCodecError';
    }
    return 'ConfigSupported';
  }

  // AV1 level checks (disableAv1 simulates 2020-2021 TVs without AV1 HW decoder;
  // real Samsung Tizen 7.0 emulator rejects AV1 > 60 FPS with ConfigInvalidFramerateError).
  const av1 = /codecs="av01\.0\.(\d{2})M\.(08|10)"/.exec(mime);
  if (av1) {
    if (disableAv1) return 'ConfigInvalidCodecError';
    if (fps > 60) return 'ConfigInvalidFramerateError';
    const lvl = Number(av1[1]);
    const limits = {
      4: [665856, 19975680],
      5: [1065024, 31950720],
      8: [2359296, 70778880],
      9: [2359296, 141557760],
      12: [8912896, 267386880], // Level 5.0: 4K30 max
      13: [8912896, 534773760], // Level 5.1: 4K60
      14: [8912896, 1069547520], // Level 5.2: 4K120
    };
    const lim = limits[lvl];
    if (!lim || luma > lim[0] || rate > lim[1]) {
      return 'ConfigInvalidCodecError';
    }
    return 'ConfigSupported';
  }

  return 'ConfigInvalidCodecError';
}

export function createTizenWasmStub({
  legacyTizen55 = false,
  tizen60Quirks = false,
  rejectVideoMime = null,
  disableAv1 = false,
  rejectUltraLowVideo = false,
  rejectSurroundAudio = false,
  socketsBackend = null,
  maxRecordedPackets = 512,
  enforceWorkerThread = true,
  strictStateMachine = false,
  asyncOpen = false,
  maxPacketBytes = 4 * 1024 * 1024,
} = {}) {
  const VALID_LATENCY_MODES = ['latency-mode-normal', 'latency-mode-low', 'latency-mode-ultra-low'];
  const VALID_RENDERING_MODES = ['rendering-mode-media-element', 'rendering-mode-video-texture'];
  const VALID_LEGACY_MODES = ['normal', 'low-latency', 'video-texture'];
  const sources = [];
  const tracks = new Map();
  const appendedPackets = [];
  const counters = { videoPackets: 0, audioPackets: 0, audioBytes: 0, flushes: 0, ignoredEarlyPlays: 0 };
  let nextTrackId = 1;
  const urlToSource = new Map();

  function assertWorkerThread(apiName) {
    if (enforceWorkerThread && typeof window !== 'undefined' && typeof document !== 'undefined') {
      throw new Error(`Tizen TV error: ${apiName} cannot be called on the main thread; run in a Web Worker`);
    }
  }

  function makeNamedError(name, msg) {
    const err = new Error(msg || name);
    err.name = name;
    return err;
  }

  function makeAppendError(name, legacyMsg) {
    const err = new Error(legacyMsg || name);
    if (!legacyTizen55) err.name = name;
    return err;
  }

  class StubElementaryMediaTrack {
    constructor(kind, config) {
      this.trackId = nextTrackId++;
      this.kind = kind;
      this.config = { ...config, extradata: new Uint8Array(config.extradata ?? []) };
      this.sessionId = legacyTizen55 ? undefined : 1;
      this.isOpen = false;
      this.expectsKeyframe = kind === 'video';
      this.listeners = {};
    }
    addEventListener(name, fn) {
      if (!this.listeners[name]) this.listeners[name] = [];
      this.listeners[name].push(fn);
    }
    _emit(name, ev) {
      const fns = this.listeners[name] || [];
      for (const fn of fns) fn(ev || {});
    }
    static ValidateAudioConfig(config) {
      if (arguments.length < 1) {
        throw new TypeError(
          `Failed to execute 'ValidateAudioConfig' on 'ElementaryMediaTrack': 1 argument required, but only ${arguments.length} present.`,
        );
      }
      if (!config || typeof config !== 'object') {
        throw new TypeError('ValidateAudioConfig requires a config dictionary');
      }
      if (config.sampleFormat !== 'SampleFormatS16') return 'ConfigInvalidSampleFormatError';
      if (!['ChannelLayoutStereo', 'ChannelLayout5_1', 'ChannelLayout7_1'].includes(config.channelLayout)) {
        return 'ConfigInvalidChannelLayoutError';
      }
      if (rejectSurroundAudio && config.channelLayout !== 'ChannelLayoutStereo') {
        return 'ConfigInvalidChannelLayoutError';
      }
      return 'ConfigSupported';
    }
    static ValidateVideoConfig(config, latencyMode, renderingMode) {
      if (arguments.length < 3) {
        throw new TypeError(
          `Failed to execute 'ValidateVideoConfig' on 'ElementaryMediaTrack': 3 arguments required, but only ${arguments.length} present.`,
        );
      }
      if (!VALID_LATENCY_MODES.includes(latencyMode)) {
        throw new TypeError(`Invalid latencyMode '${latencyMode}'`);
      }
      if (!VALID_RENDERING_MODES.includes(renderingMode)) {
        throw new TypeError(`Invalid renderingMode '${renderingMode}'`);
      }
      if (rejectUltraLowVideo && latencyMode === 'latency-mode-ultra-low') {
        return 'ConfigInvalidCodecError';
      }
      return validateEmssVideoConfig(config, { rejectVideoMime, disableAv1 });
    }
  }
  const validateAudioImpl = StubElementaryMediaTrack.ValidateAudioConfig;
  const validateVideoImpl = StubElementaryMediaTrack.ValidateVideoConfig;
  if (tizen60Quirks) {
    // Real Samsung Tizen 6.0 emulator exposes Validate*Config on ElementaryMediaTrack.prototype
    // as instance methods rather than static methods on ElementaryMediaTrack.
    delete StubElementaryMediaTrack.ValidateAudioConfig;
    delete StubElementaryMediaTrack.ValidateVideoConfig;
    StubElementaryMediaTrack.prototype.ValidateAudioConfig = function (config) {
      if (!(this instanceof StubElementaryMediaTrack)) throw new TypeError('Illegal invocation');
      return validateAudioImpl.call(StubElementaryMediaTrack, config);
    };
    StubElementaryMediaTrack.prototype.ValidateVideoConfig = function (config, latencyMode, renderingMode) {
      if (!(this instanceof StubElementaryMediaTrack)) throw new TypeError('Illegal invocation');
      if (arguments.length < 2) {
        throw new TypeError(
          `Failed to execute 'ValidateVideoConfig' on 'ElementaryMediaTrack': 2 arguments required, but only ${arguments.length} present.`,
        );
      }
      return validateVideoImpl.call(
        StubElementaryMediaTrack,
        config,
        latencyMode,
        renderingMode || 'rendering-mode-media-element',
      );
    };
  }

  class StubElementaryMediaStreamSource {
    constructor(modeOrLatency, renderingMode) {
      if (arguments.length < 1) {
        throw new TypeError('ElementaryMediaStreamSource requires at least 1 argument');
      }
      if (arguments.length >= 2) {
        if (!VALID_LATENCY_MODES.includes(modeOrLatency) || !VALID_RENDERING_MODES.includes(renderingMode)) {
          throw makeNamedError('InvalidArgumentError', `Invalid EMSS modes (${modeOrLatency}, ${renderingMode})`);
        }
      } else if (!VALID_LEGACY_MODES.includes(modeOrLatency) && !VALID_LATENCY_MODES.includes(modeOrLatency)) {
        throw makeNamedError('InvalidArgumentError', `Invalid legacy EMSS mode (${modeOrLatency})`);
      }
      this.constructorArgs =
        renderingMode !== undefined ? [modeOrLatency, renderingMode] : [modeOrLatency];
      this.latencyMode = modeOrLatency;
      this.renderingMode = renderingMode ?? 'rendering-mode-media-element';
      this.readyState = strictStateMachine ? 'detached' : 'closed';
      this.tracks = [];
      this.listeners = {};
      this.closed = false;
      this.opening = false;
      this.closing = false;
      this.destroyed = false;
      this._openPendingResolve = null;
      sources.push(this);
    }
    addEventListener(name, fn) {
      if (!this.listeners[name]) this.listeners[name] = [];
      this.listeners[name].push(fn);
    }
    _emit(name, ev) {
      const fns = this.listeners[name] || [];
      for (const fn of fns) fn(ev || {});
    }
    _attachToVideo() {
      if (this.readyState === 'detached') {
        setTimeout(() => {
          if (this.readyState === 'detached') {
            this.readyState = 'closed';
            this._emit('sourceclosed');
          }
        }, 2);
      }
    }
    _onVideoPlay() {
      // Real Samsung TV EMSS ignores video.play() called before readyState === 'open-pending'.
      if (this.readyState !== 'open-pending') {
        counters.ignoredEarlyPlays += 1;
        return;
      }
      if (this._openPendingResolve) {
        const done = this._openPendingResolve;
        this._openPendingResolve = null;
        setTimeout(() => {
          if (this.destroyed || this.closing) return;
          this.opening = false;
          this.readyState = 'open';
          for (const track of this.tracks) {
            track.isOpen = true;
            if (track.kind === 'video') track.expectsKeyframe = true;
          }
          // Real Tizen 6.0 emulator fires trackopen BEFORE sourceopen.
          for (const track of this.tracks) track._emit('trackopen');
          this._emit('sourceopen');
          done();
        }, 2);
      }
    }
    _assertTrackAddable() {
      if (this.destroyed) {
        throw makeNamedError('AlreadyDestroyedError', 'ElementaryMediaStreamSource is already destroyed');
      }
      if (this.readyState !== 'closed') {
        throw makeNamedError(
          this.readyState === 'detached' ? 'SourceNotAttachedError' : 'SourceMustBeClosedError',
          "Adding new tracks is allowed only in 'closed' state",
        );
      }
    }
    _addVideoTrackImpl(config) {
      if (!config || typeof config !== 'object') {
        throw new TypeError('addVideoTrack requires a config dictionary');
      }
      this._assertTrackAddable();
      const verdict = validateEmssVideoConfig(config, { rejectVideoMime, disableAv1 });
      if (verdict !== 'ConfigSupported') {
        throw makeNamedError(verdict, `Invalid video config: ${verdict} (${config.mimeType})`);
      }
      const track = new StubElementaryMediaTrack('video', config);
      this.tracks.push(track);
      tracks.set(track.trackId, track);
      return track;
    }
    _addAudioTrackImpl(config) {
      if (!config || typeof config !== 'object') {
        throw new TypeError('addAudioTrack requires a config dictionary');
      }
      this._assertTrackAddable();
      const verdict = validateAudioImpl(config);
      if (verdict !== 'ConfigSupported') {
        throw makeNamedError(verdict, `Invalid audio config: ${verdict} (${config.channelLayout})`);
      }
      const track = new StubElementaryMediaTrack('audio', config);
      this.tracks.push(track);
      tracks.set(track.trackId, track);
      return track;
    }
    addVideoTrack(config) {
      if (arguments.length < 1) throw new TypeError('addVideoTrack requires 1 argument');
      return this._addVideoTrackImpl(config);
    }
    addAudioTrack(config) {
      if (arguments.length < 1) throw new TypeError('addAudioTrack requires 1 argument');
      return this._addAudioTrackImpl(config);
    }
    addVideoTrackAsync(config) {
      if (arguments.length < 1) return Promise.reject(new TypeError('addVideoTrackAsync requires 1 argument'));
      return new Promise((resolve, reject) => {
        setTimeout(() => {
          try { resolve(this._addVideoTrackImpl(config)); } catch (e) { reject(e); }
        }, 1);
      });
    }
    addAudioTrackAsync(config) {
      if (arguments.length < 1) return Promise.reject(new TypeError('addAudioTrackAsync requires 1 argument'));
      return new Promise((resolve, reject) => {
        setTimeout(() => {
          try { resolve(this._addAudioTrackImpl(config)); } catch (e) { reject(e); }
        }, 1);
      });
    }
    open() {
      if (this.destroyed) {
        throw makeNamedError('AlreadyDestroyedError', 'Cannot open destroyed ElementaryMediaStreamSource');
      }
      if (this.closing) {
        throw makeNamedError('CloseInProgressError', 'Cannot call open() while close() is in progress');
      }
      if (this.opening) {
        throw makeNamedError('OpenInProgressError', 'Cannot call open() while open() is already in progress');
      }
      if (this.readyState === 'detached') {
        throw makeNamedError('SourceNotAttachedError', 'Cannot open detached ElementaryMediaStreamSource');
      }
      if (this.readyState !== 'closed') {
        throw makeNamedError('InvalidStateError', `Cannot open ElementaryMediaStreamSource in state '${this.readyState}'`);
      }
      if (this.tracks.length === 0) {
        throw makeNamedError('NoTracksAttachedError', 'Cannot open ElementaryMediaStreamSource with no tracks attached.');
      }
      if (strictStateMachine) {
        // Real Samsung TV transitions 'closed' -> 'open-pending' ASYNCHRONOUSLY after open().
        this.opening = true;
        return new Promise((resolve) => {
          this._openPendingResolve = resolve;
          setTimeout(() => {
            if (this.destroyed || this.closing || !this.opening) return;
            this.readyState = 'open-pending';
            this._emit('sourceopenpending');
          }, 2);
        });
      }
      if (asyncOpen) {
        this.opening = true;
        this.readyState = 'open-pending';
        return new Promise((resolve) => {
          setTimeout(() => {
            this.opening = false;
            this.readyState = 'open';
            for (const track of this.tracks) {
              track.isOpen = true;
              if (track.kind === 'video') track.expectsKeyframe = true;
            }
            this._emit('sourceopen');
            for (const track of this.tracks) track._emit('trackopen');
            resolve();
          }, 5);
        });
      }
      this.readyState = 'open';
      for (const track of this.tracks) {
        track.isOpen = true;
        if (track.kind === 'video') track.expectsKeyframe = true;
      }
      this._emit('sourceopen');
      for (const track of this.tracks) track._emit('trackopen');
      return Promise.resolve();
    }
    close() {
      if (this.destroyed) {
        throw makeNamedError('AlreadyDestroyedError', 'Cannot close destroyed ElementaryMediaStreamSource');
      }
      if (this.closing) {
        throw makeNamedError('CloseInProgressError', 'Cannot call close() while close() is already in progress');
      }
      if (tizen60Quirks && this.readyState === 'closed') {
        throw makeNamedError('InvalidStateError', 'An attempt was made to use an object that is not, or is no longer, usable.');
      }
      this.opening = false;
      this._openPendingResolve = null;
      for (const track of this.tracks) track.isOpen = false;
      if (strictStateMachine) {
        this.closing = true;
        return new Promise((resolve) => {
          setTimeout(() => {
            this.closing = false;
            this.readyState = 'closed';
            this.closed = true;
            this._emit('sourceclosed');
            resolve();
          }, 3);
        });
      }
      this.readyState = 'closed';
      this.closed = true;
      return Promise.resolve();
    }
    flush() {
      if (this.destroyed) {
        throw makeNamedError('AlreadyDestroyedError', 'Cannot flush destroyed ElementaryMediaStreamSource');
      }
      if (strictStateMachine && this.readyState !== 'open') {
        throw makeNamedError('InvalidStateError', `Cannot flush ElementaryMediaStreamSource in state '${this.readyState}'`);
      }
      counters.flushes += 1;
      for (const track of this.tracks) {
        if (track.kind === 'video') track.expectsKeyframe = true;
      }
    }
    destroy() {
      if (this.destroyed) {
        throw makeNamedError('AlreadyDestroyedError', 'ElementaryMediaStreamSource is already destroyed');
      }
      if (this.closing) {
        throw makeNamedError('CloseInProgressError', 'Cannot destroy ElementaryMediaStreamSource while close() is in progress');
      }
      this.opening = false;
      this._openPendingResolve = null;
      this.destroyed = true;
    }
  }

  class StubNetAddress {
    constructor(family, bytes, port) {
      if (arguments.length < 3) throw new TypeError('NetAddress requires 3 arguments (family, addrBytes, port)');
      this.family = family;
      this.bytes = new Uint8Array(bytes);
      this.port = port;
    }
  }

  class StubInetAddress {
    constructor(bytes) {
      if (arguments.length < 1) throw new TypeError('InetAddress requires 1 argument (addrBytes)');
      this.bytes = new Uint8Array(bytes);
    }
  }

  class StubIpMreq {
    constructor(multiaddr, iface) {
      if (arguments.length < 2) throw new TypeError('IpMreq requires 2 arguments (multiaddr, interface)');
      this.multiaddr = multiaddr;
      this.iface = iface;
    }
  }

  class StubPollFd {
    constructor(fd, events) {
      if (arguments.length < 2) throw new TypeError('PollFd requires 2 arguments (fd, events)');
      this.fd = fd;
      this.events = events;
      this.revents = 0;
    }
  }

  const SideThreadElementaryMediaTrack = {
    appendPacketSync(trackId, packet, data) {
      if (arguments.length < 3) {
        throw new TypeError(`SideThreadElementaryMediaTrack.appendPacketSync requires 3 arguments, got ${arguments.length}`);
      }
      assertWorkerThread('SideThreadElementaryMediaTrack.appendPacketSync');
      const track = tracks.get(trackId);
      if (!track || !track.isOpen) {
        throw makeAppendError('AppendInvalidTrackStateError', 'Append failed: invalid track state');
      }
      if (!(data instanceof Uint8Array)) {
        throw new TypeError('Packet data must be a Uint8Array');
      }
      if (typeof SharedArrayBuffer !== 'undefined' && data.buffer instanceof SharedArrayBuffer) {
        throw new TypeError('WebAPI rejects SharedArrayBuffer views');
      }
      if (data.byteLength === 0) {
        throw makeAppendError('AppendNoPacketDataError', 'Packet has no data.');
      }
      if (data.byteLength > maxPacketBytes) {
        throw makeAppendError('AppendInvalidDataSizeError', 'Packet exceeds maximum EMSS buffer size.');
      }
      if (legacyTizen55 && packet.sessionId !== undefined) {
        throw makeAppendError('AppendPacketError', 'Legacy Tizen 5.5 EMSS rejects packet.sessionId');
      }
      if (typeof track.sessionId === 'number' && packet.sessionId !== undefined && packet.sessionId !== track.sessionId) {
        throw makeAppendError('AppendPacketError', `Stale sessionId ${packet.sessionId} != ${track.sessionId}`);
      }
      if (track.kind === 'video') {
        if (track.expectsKeyframe && !packet.isKeyFrame) {
          throw makeAppendError('AppendExpectsKeyframeError', 'First video packet after open/flush must be a keyframe');
        }
        if (packet.isKeyFrame) track.expectsKeyframe = false;
      }
      if (track.kind === 'audio') {
        counters.audioPackets += 1;
        counters.audioBytes += data.byteLength;
      } else {
        counters.videoPackets += 1;
      }
      if (appendedPackets.length < maxRecordedPackets) {
        appendedPackets.push({
          trackId,
          kind: track.kind,
          packet: { ...packet },
          data: new Uint8Array(data),
        });
      }
    },
    appendPacketAsync(trackId, packet, data) {
      this.appendPacketSync(trackId, packet, data);
    },
  };

  /** Creates a strict `<video>` + `URL` pair wired to `StubElementaryMediaStreamSource` attach/play. */
  function createVideoAndUrlPair() {
    let attachedSource = null;
    const URLApi = {
      createObjectURL(obj) {
        const u = `blob:tizen-emss/${sources.indexOf(obj)}`;
        urlToSource.set(u, obj);
        return u;
      },
      revokeObjectURL(u) {
        urlToSource.delete(u);
      },
    };
    const videoEl = {
      _src: '',
      muted: false,
      playCalled: false,
      pauseCalled: false,
      get src() { return this._src; },
      set src(val) {
        this._src = val;
        attachedSource = urlToSource.get(val) || null;
        if (attachedSource) attachedSource._attachToVideo();
      },
      removeAttribute(name) {
        if (name === 'src') { this._src = ''; attachedSource = null; }
      },
      load() {},
      play() {
        this.playCalled = true;
        if (attachedSource) attachedSource._onVideoPlay();
        return Promise.resolve();
      },
      pause() {
        this.pauseCalled = true;
      },
    };
    return { videoEl, URL: URLApi };
  }

  // Real Samsung Tizen exposes ErrorCodes as a WebIDL interface constructor (`typeof === 'function'`)
  // with standard Linux errno constants on both the constructor and its prototype.
  function StubErrorCodes() {}
  const LINUX_ERROR_CODES = {
    EPERM: 1, ENOENT: 2, EINTR: 4, EIO: 5, EBADF: 9, EAGAIN: 11, EWOULDBLOCK: 11,
    ENOMEM: 12, EACCES: 13, EFAULT: 14, EINVAL: 22, EMFILE: 24, EPIPE: 32, ENOSYS: 38,
    ENOTSOCK: 88, EDESTADDRREQ: 89, EMSGSIZE: 90, EPROTOTYPE: 91, ENOPROTOOPT: 92,
    EPROTONOSUPPORT: 93, EOPNOTSUPP: 95, ENOTSUP: 95, EAFNOSUPPORT: 97, EADDRINUSE: 98,
    EADDRNOTAVAIL: 99, ENETDOWN: 100, ENETUNREACH: 101, ECONNABORTED: 103,
    ECONNRESET: 104, ENOBUFS: 105, EISCONN: 106, ENOTCONN: 107, ETIMEDOUT: 110,
    ECONNREFUSED: 111, EHOSTDOWN: 112, EHOSTUNREACH: 113, EALREADY: 114, EINPROGRESS: 115,
  };
  for (const [k, v] of Object.entries(LINUX_ERROR_CODES)) {
    StubErrorCodes[k] = v;
    StubErrorCodes.prototype[k] = v;
  }

  const tizentvwasm = {
    availableApis: legacyTizen55
      ? undefined
      : [
          {
            name: 'ElementaryMediaStreamSource',
            version: tizen60Quirks ? '5.7283abf/7a03da4/7608aa4-680533d' : '2.0',
            apiLevels: tizen60Quirks ? [] : [1, 2, 3],
            features: [
              'base-emss',
              'video-texture',
              'software-decoding',
              'construct-with-modes',
              'low-latency-video-texture',
              'ultra-low-latency',
            ],
          },
          {
            name: 'TizenSockets',
            version: tizen60Quirks ? '1.7283abf/d6d9427' : '1.0',
            apiLevels: tizen60Quirks ? [] : [1],
            features: [],
          },
        ],
    isApiSupported: legacyTizen55
      ? undefined
      : (name) => name === 'ElementaryMediaStreamSource' || name === 'TizenSockets',
    isApiFeatureSupported: legacyTizen55
      ? undefined
      : (name, feature) =>
          name === 'ElementaryMediaStreamSource' &&
          ['base-emss', 'construct-with-modes', 'ultra-low-latency'].includes(feature),
    ElementaryMediaStreamSource: StubElementaryMediaStreamSource,
    ElementaryMediaTrack: StubElementaryMediaTrack,
    SideThreadElementaryMediaTrack,
    NetAddress: StubNetAddress,
    InetAddress: StubInetAddress,
    IpMreq: StubIpMreq,
    PollFd: StubPollFd,
    SockFlags: { SOCK_DEFAULT: 0, SOCK_NONBLOCK: 2048, SOCK_CLOEXEC: 524288 },
    PollFlags: { POLLIN: 1, POLLPRI: 2, POLLOUT: 4, POLLERR: 8, POLLHUP: 16, POLLNVAL: 32 },
    MsgFlags: { MSG_PEEK: 2, MSG_WAITALL: 256, MSG_NOSIGNAL: 16384 },
    ErrorCodes: StubErrorCodes,
    SocketsManager: socketsBackend
      ? new Proxy(socketsBackend, {
          get(target, prop) {
            const v = target[prop];
            if (typeof v !== 'function') return v;
            const MIN_ARITY = {
              create: 3,
              bind: 2,
              connect: 2,
              send: 3,
              sendTo: 4,
              recv: 3,
              recvFrom: 3,
              poll: 2,
              setSockOpt: 4,
              getSockOpt: 3,
              close: 1,
            };
            return (...args) => {
              assertWorkerThread(`SocketsManager.${String(prop)}`);
              const min = MIN_ARITY[String(prop)];
              if (min !== undefined && args.length < min) {
                throw new TypeError(`SocketsManager.${String(prop)} requires ${min} arguments, got ${args.length}`);
              }
              return v.apply(target, args);
            };
          },
        })
      : {
          create() {
            assertWorkerThread('SocketsManager.create');
            throw new Error('No socketsBackend attached to tizen-stub');
          },
          getErrorCode() {
            return 38;
          },
        },
  };

  return {
    tizentvwasm,
    createVideoAndUrlPair,
    recorded: {
      sources,
      tracks,
      appendedPackets,
      counters,
    },
  };
}
