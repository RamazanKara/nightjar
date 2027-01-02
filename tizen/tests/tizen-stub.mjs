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

  // Bare 'video/av1' or hvc1 (MP4 container tag instead of Annex-B hev1) are rejected by EMSS.
  if (mime === 'video/av1' || /codecs="hvc1\./i.test(mime)) {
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

  // AV1 level checks (disableAv1 simulates 2020-2021 TVs without AV1 HW decoder)
  const av1 = /codecs="av01\.0\.(\d{2})M\.(08|10)"/.exec(mime);
  if (av1) {
    if (disableAv1) return 'ConfigInvalidCodecError';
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
  rejectVideoMime = null,
  disableAv1 = false,
  socketsBackend = null,
  maxRecordedPackets = 512,
  enforceWorkerThread = true,
  strictStateMachine = false,
  asyncOpen = false,
  maxPacketBytes = 4 * 1024 * 1024,
} = {}) {
  const sources = [];
  const tracks = new Map();
  const appendedPackets = [];
  const counters = { videoPackets: 0, audioPackets: 0, audioBytes: 0, flushes: 0 };
  let nextTrackId = 1;
  const urlToSource = new Map();

  function assertWorkerThread(apiName) {
    if (enforceWorkerThread && typeof window !== 'undefined' && typeof document !== 'undefined') {
      throw new Error(`Tizen TV error: ${apiName} cannot be called on the main thread; run in a Web Worker`);
    }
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
      if (config.sampleFormat !== 'SampleFormatS16') return 'ConfigInvalidSampleFormatError';
      if (!['ChannelLayoutStereo', 'ChannelLayout5_1', 'ChannelLayout7_1'].includes(config.channelLayout)) {
        return 'ConfigInvalidChannelLayoutError';
      }
      return 'ConfigSupported';
    }
    static ValidateVideoConfig(config) {
      return validateEmssVideoConfig(config, { rejectVideoMime, disableAv1 });
    }
  }

  class StubElementaryMediaStreamSource {
    constructor(modeOrLatency, renderingMode) {
      this.constructorArgs =
        renderingMode !== undefined ? [modeOrLatency, renderingMode] : [modeOrLatency];
      this.latencyMode = modeOrLatency;
      this.renderingMode = renderingMode ?? 'rendering-mode-media-element';
      this.readyState = strictStateMachine ? 'detached' : 'closed';
      this.tracks = [];
      this.listeners = {};
      this.closed = false;
      this.closing = false;
      this.destroyed = false;
      this._openPendingResolve = null;
      this._playReceived = false;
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
      this._playReceived = true;
      if (this.readyState === 'open-pending' && this._openPendingResolve) {
        const done = this._openPendingResolve;
        this._openPendingResolve = null;
        setTimeout(() => {
          this.readyState = 'open';
          for (const track of this.tracks) {
            track.isOpen = true;
            if (track.kind === 'video') track.expectsKeyframe = true;
          }
          this._emit('sourceopen');
          for (const track of this.tracks) track._emit('trackopen');
          done();
        }, 2);
      }
    }
    _addVideoTrackImpl(config) {
      if (this.readyState !== 'closed') {
        const err = new Error("Adding new tracks is allowed only in 'closed' state");
        err.name = this.readyState === 'detached' ? 'SourceNotAttachedError' : 'InvalidStateError';
        throw err;
      }
      const verdict = validateEmssVideoConfig(config, { rejectVideoMime, disableAv1 });
      if (verdict !== 'ConfigSupported') {
        const err = new Error(`Invalid video config: ${verdict} (${config.mimeType})`);
        err.name = verdict;
        throw err;
      }
      const track = new StubElementaryMediaTrack('video', config);
      this.tracks.push(track);
      tracks.set(track.trackId, track);
      return track;
    }
    _addAudioTrackImpl(config) {
      if (this.readyState !== 'closed') {
        const err = new Error("Adding new tracks is allowed only in 'closed' state");
        err.name = this.readyState === 'detached' ? 'SourceNotAttachedError' : 'InvalidStateError';
        throw err;
      }
      const track = new StubElementaryMediaTrack('audio', config);
      this.tracks.push(track);
      tracks.set(track.trackId, track);
      return track;
    }
    addVideoTrack(config) {
      return this._addVideoTrackImpl(config);
    }
    addAudioTrack(config) {
      return this._addAudioTrackImpl(config);
    }
    addVideoTrackAsync(config) {
      return new Promise((resolve, reject) => {
        setTimeout(() => {
          try { resolve(this._addVideoTrackImpl(config)); } catch (e) { reject(e); }
        }, 1);
      });
    }
    addAudioTrackAsync(config) {
      return new Promise((resolve, reject) => {
        setTimeout(() => {
          try { resolve(this._addAudioTrackImpl(config)); } catch (e) { reject(e); }
        }, 1);
      });
    }
    open() {
      if (this.tracks.length === 0) {
        throw new Error('Cannot open ElementaryMediaStreamSource with no tracks attached.');
      }
      if (strictStateMachine) {
        this.readyState = 'open-pending';
        this._emit('sourceopenpending');
        return new Promise((resolve) => {
          this._openPendingResolve = resolve;
          if (this._playReceived) {
            this._onVideoPlay();
          }
        });
      }
      if (asyncOpen) {
        this.readyState = 'open-pending';
        return new Promise((resolve) => {
          setTimeout(() => {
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
      counters.flushes += 1;
      for (const track of this.tracks) {
        if (track.kind === 'video') track.expectsKeyframe = true;
      }
    }
    destroy() {
      if (this.closing) {
        const err = new Error('Cannot destroy ElementaryMediaStreamSource while close() is in progress');
        err.name = 'CloseInProgressError';
        throw err;
      }
      this.destroyed = true;
    }
  }

  class StubNetAddress {
    constructor(family, bytes, port) {
      this.family = family;
      this.bytes = new Uint8Array(bytes);
      this.port = port;
    }
  }

  class StubPollFd {
    constructor(fd, events) {
      this.fd = fd;
      this.events = events;
      this.revents = 0;
    }
  }

  const SideThreadElementaryMediaTrack = {
    appendPacketSync(trackId, packet, data) {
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

  const tizentvwasm = {
    availableApis: legacyTizen55
      ? undefined
      : [
          {
            name: 'ElementaryMediaStreamSource',
            version: '2.0',
            apiLevels: [1, 2, 3],
            features: ['base-emss', 'construct-with-modes', 'ultra-low-latency', 'video-texture'],
          },
          {
            name: 'TizenSockets',
            version: '1.0',
            apiLevels: [1],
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
    PollFd: StubPollFd,
    SockFlags: { SOCK_NONBLOCK: 1, SOCK_CLOEXEC: 2 },
    PollFlags: { POLLIN: 1, POLLOUT: 4, POLLERR: 8, POLLHUP: 16, POLLNVAL: 32 },
    MsgFlags: { MSG_PEEK: 2, MSG_WAITALL: 256, MSG_NOSIGNAL: 16384 },
    ErrorCodes: {
      EAGAIN: 11,
      EWOULDBLOCK: 11,
      EBADF: 9,
      EINVAL: 22,
      EPIPE: 32,
      ECONNRESET: 104,
      ETIMEDOUT: 110,
      ECONNREFUSED: 111,
    },
    SocketsManager: socketsBackend
      ? new Proxy(socketsBackend, {
          get(target, prop) {
            const v = target[prop];
            if (typeof v !== 'function') return v;
            return (...args) => {
              assertWorkerThread(`SocketsManager.${String(prop)}`);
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
