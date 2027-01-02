// Faithful stub of Samsung's `tizentvwasm` browser globals derived directly from
// Samsung Emscripten 1.39.4.7's `src/library_tizen_tv_wasm.js`, `library_tizen_emss.js`,
// and `library_tizen_sockfs.js`. Used by Node and headless Chromium tests to exercise
// the real compiled `nightjar_tizen_wasm.wasm` without a physical Samsung TV.

export function createTizenWasmStub({
  legacyTizen55 = false,
  rejectVideoMime = null,
  socketsBackend = null,
  maxRecordedPackets = 512,
  enforceWorkerThread = true,
  asyncOpen = false,
  maxPacketBytes = 4 * 1024 * 1024,
} = {}) {
  const sources = [];
  const tracks = new Map();
  const appendedPackets = [];
  const counters = { videoPackets: 0, audioPackets: 0, audioBytes: 0, flushes: 0 };
  let nextTrackId = 1;

  function assertWorkerThread(apiName) {
    if (enforceWorkerThread && typeof window !== 'undefined' && typeof document !== 'undefined') {
      throw new Error(`Tizen TV error: ${apiName} cannot be called on the main thread; run in a Web Worker`);
    }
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
      this.listeners[name] = fn;
    }
    static ValidateAudioConfig(config) {
      if (config.sampleFormat !== 'SampleFormatS16') return 'ConfigInvalidSampleFormatError';
      if (!['ChannelLayoutStereo', 'ChannelLayout5_1', 'ChannelLayout7_1'].includes(config.channelLayout)) {
        return 'ConfigInvalidChannelLayoutError';
      }
      return 'ConfigSupported';
    }
    static ValidateVideoConfig(config) {
      if (rejectVideoMime && config.mimeType === rejectVideoMime) {
        return 'ConfigInvalidCodecError';
      }
      if (!config.mimeType || !config.width || !config.height || !config.framerateNum) {
        return 'ConfigInvalidConfigError';
      }
      return 'ConfigSupported';
    }
  }

  class StubElementaryMediaStreamSource {
    constructor(modeOrLatency, renderingMode) {
      this.constructorArgs =
        renderingMode !== undefined ? [modeOrLatency, renderingMode] : [modeOrLatency];
      this.latencyMode = modeOrLatency;
      this.renderingMode = renderingMode ?? 'rendering-mode-media-element';
      this.readyState = 'closed';
      this.tracks = [];
      this.listeners = {};
      this.closed = false;
      this.destroyed = false;
      sources.push(this);
    }
    addEventListener(name, fn) {
      this.listeners[name] = fn;
    }
    addVideoTrack(config) {
      if (this.readyState !== 'closed') {
        throw new Error("Adding new tracks is allowed only in 'closed' state");
      }
      if (rejectVideoMime && config.mimeType === rejectVideoMime) {
        const err = new Error('Invalid video codec');
        err.name = 'ConfigInvalidCodecError';
        throw err;
      }
      const track = new StubElementaryMediaTrack('video', config);
      this.tracks.push(track);
      tracks.set(track.trackId, track);
      return track;
    }
    addAudioTrack(config) {
      if (this.readyState !== 'closed') {
        throw new Error("Adding new tracks is allowed only in 'closed' state");
      }
      const track = new StubElementaryMediaTrack('audio', config);
      this.tracks.push(track);
      tracks.set(track.trackId, track);
      return track;
    }
    open() {
      if (this.tracks.length === 0) {
        throw new Error('Cannot open ElementaryMediaStreamSource with no tracks attached.');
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
            if (typeof this.listeners.sourceopen === 'function') this.listeners.sourceopen();
            resolve();
          }, 5);
        });
      }
      this.readyState = 'open';
      for (const track of this.tracks) {
        track.isOpen = true;
        if (track.kind === 'video') track.expectsKeyframe = true;
      }
      if (typeof this.listeners.sourceopen === 'function') this.listeners.sourceopen();
      return Promise.resolve();
    }
    close() {
      this.readyState = 'closed';
      this.closed = true;
      for (const track of this.tracks) track.isOpen = false;
      return Promise.resolve();
    }
    flush() {
      counters.flushes += 1;
      for (const track of this.tracks) {
        if (track.kind === 'video') track.expectsKeyframe = true;
      }
    }
    destroy() {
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
        const err = new Error('Append failed: invalid track state');
        err.name = 'AppendInvalidTrackStateError';
        throw err;
      }
      if (!(data instanceof Uint8Array)) {
        throw new TypeError('Packet data must be a Uint8Array');
      }
      if (typeof SharedArrayBuffer !== 'undefined' && data.buffer instanceof SharedArrayBuffer) {
        throw new TypeError('WebAPI rejects SharedArrayBuffer views');
      }
      if (data.byteLength === 0) {
        const err = new Error('Packet has no data.');
        err.name = 'AppendNoPacketDataError';
        throw err;
      }
      if (data.byteLength > maxPacketBytes) {
        const err = new Error('Packet exceeds maximum EMSS buffer size.');
        err.name = 'AppendInvalidDataSizeError';
        throw err;
      }
      if (typeof track.sessionId === 'number' && packet.sessionId !== undefined && packet.sessionId !== track.sessionId) {
        const err = new Error(`Stale sessionId ${packet.sessionId} != ${track.sessionId}`);
        err.name = 'AppendPacketError';
        throw err;
      }
      if (track.kind === 'video') {
        if (track.expectsKeyframe && !packet.isKeyFrame) {
          const err = new Error('First video packet after open/flush must be a keyframe');
          err.name = 'AppendExpectsKeyframeError';
          throw err;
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
    recorded: {
      sources,
      tracks,
      appendedPackets,
      counters,
    },
  };
}
