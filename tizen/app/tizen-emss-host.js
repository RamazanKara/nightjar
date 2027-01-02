// Main-thread Samsung `ElementaryMediaStreamSource` + `<video>` lifecycle bridge.
// Per Samsung's SDK (`library_tizen_emss.js`), `ElementaryMediaStreamSource`,
// `URL.createObjectURL`, `addVideoTrack`/`addAudioTrack`, `open`/`flush`/`close`,
// and `sessionidchanged` events all run strictly on the page thread (`__proxy: 'sync'`).
// Once open, only the numeric `trackId` + `sessionId` handles are handed to the
// dedicated WASM Web Worker, which calls `SideThreadElementaryMediaTrack.appendPacketSync`.
//
// Strictly ES2017 / Chromium M69-compatible (no `globalThis`, `?.`, `??`, BigInt).
(function (root) {
  'use strict';

  var LATENCY_MODES = ['latency-mode-normal', 'latency-mode-low', 'latency-mode-ultra-low'];
  var LEGACY_LATENCY_MODES = ['normal', 'low-latency', 'low-latency'];
  var CHANNEL_LAYOUTS = {
    2: 'ChannelLayoutStereo',
    6: 'ChannelLayout5_1',
    8: 'ChannelLayout7_1',
  };
  var EMSS_SETUP_TIMEOUT_MS = 10000;

  function videoMimeForFormat(videoFormat) {
    if (videoFormat === 0x1000) return 'video/av1';
    if (videoFormat === 0x2000) return 'video/av1; codecs="av01.0.12M.10"';
    if (videoFormat === 0x0200) return 'video/mp4; codecs="hvc1.2.4.L153.B0"';
    if (videoFormat === 0x0100) return 'video/mp4; codecs="hvc1.1.6.L153.B0"';
    return 'video/mp4; codecs="avc1.640028"';
  }

  function getAvailableApis(tw) {
    if (!tw) return [];
    if (Array.isArray(tw.availableApis)) {
      return tw.availableApis.map(function (info) {
        if (Array.isArray(info.features)) return info;
        var features = info.name === 'ElementaryMediaStreamSource' ? ['base-emss'] : [];
        if (info.name === 'ElementaryMediaStreamSource' && Array.isArray(info.apiLevels)) {
          if (info.apiLevels.indexOf(2) !== -1) features.push('video-texture');
          if (info.apiLevels.indexOf(3) !== -1) features.push('software-decoding');
        }
        return Object.assign({}, info, { features: features });
      });
    }
    var legacy = [{ name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] }];
    if (tw.ElementaryMediaStreamSource) {
      var hasSessionId = Boolean(
        tw.ElementaryMediaTrack &&
          tw.ElementaryMediaTrack.prototype &&
          Object.prototype.hasOwnProperty.call(tw.ElementaryMediaTrack.prototype, 'sessionId'),
      );
      legacy.push({
        name: 'ElementaryMediaStreamSource',
        version: hasSessionId ? '0.9' : '0.1',
        apiLevels: [hasSessionId ? 1 : 0],
        features: [hasSessionId ? 'base-emss' : 'legacy-emss'],
      });
    }
    return legacy;
  }

  function createSource(tw, latencyIndex) {
    var apis = getAvailableApis(tw);
    var emssInfo = null;
    for (var i = 0; i < apis.length; i++) {
      if (apis[i] && apis[i].name === 'ElementaryMediaStreamSource') {
        emssInfo = apis[i];
        break;
      }
    }
    if (!emssInfo || !tw.ElementaryMediaStreamSource) return null;
    var features = Array.isArray(emssInfo.features) ? emssInfo.features : [];
    var mode = latencyIndex;
    if (mode === 2 && features.indexOf('ultra-low-latency') === -1) {
      mode = 1;
    }
    if (features.indexOf('construct-with-modes') !== -1) {
      return {
        source: new tw.ElementaryMediaStreamSource(
          LATENCY_MODES[mode] || 'latency-mode-low',
          'rendering-mode-media-element',
        ),
        ctorMode: 'construct-with-modes',
        emssInfo: emssInfo,
      };
    }
    return {
      source: new tw.ElementaryMediaStreamSource(LEGACY_LATENCY_MODES[mode] || 'low-latency'),
      ctorMode: 'legacy-single-arg',
      emssInfo: emssInfo,
    };
  }

  function addTrackCompat(source, kind, cfg) {
    var syncName = kind === 'audio' ? 'addAudioTrack' : 'addVideoTrack';
    var asyncName = kind === 'audio' ? 'addAudioTrackAsync' : 'addVideoTrackAsync';
    if (typeof source[syncName] === 'function') {
      var res = source[syncName](cfg);
      if (res && typeof res.then === 'function') {
        return res.then(function (track) { return { track: track, addMode: 'sync-promise' }; });
      }
      return Promise.resolve({ track: res, addMode: 'sync' });
    }
    if (typeof source[asyncName] === 'function') {
      return source[asyncName](cfg).then(function (track) {
        return { track: track, addMode: 'async' };
      });
    }
    return Promise.reject(new Error('EMSS missing ' + syncName));
  }

  function createEmssHost(options) {
    var tw = (options && options.tizentvwasm) || root.tizentvwasm;
    var urlApi = (options && options.URL) || root.URL;
    var activeSource = null;
    var activeUrl = null;
    var activeVideoTrack = null;
    var activeAudioTrack = null;
    var activeVideoEl = null;

    function close() {
      if (activeSource) {
        try { activeSource.close(); } catch (_e) {}
        try {
          if (typeof activeSource.destroy === 'function') activeSource.destroy();
        } catch (_e2) {}
        activeSource = null;
      }
      activeVideoTrack = null;
      activeAudioTrack = null;
      if (activeVideoEl) {
        try { activeVideoEl.pause(); } catch (_e3) {}
        try { activeVideoEl.removeAttribute('src'); } catch (_e4) {}
        activeVideoEl = null;
      }
      if (activeUrl && urlApi && typeof urlApi.revokeObjectURL === 'function') {
        try { urlApi.revokeObjectURL(activeUrl); } catch (_e5) {}
        activeUrl = null;
      }
    }

    function flush() {
      if (activeSource && typeof activeSource.flush === 'function') {
        try { activeSource.flush(); } catch (_e) {}
      }
    }

    function openMedia(cfg) {
      close();
      var tizenApi = (cfg && cfg.tizentvwasm) || tw || root.tizentvwasm;
      if (!tizenApi || !tizenApi.ElementaryMediaStreamSource) {
        return Promise.reject(new Error('ElementaryMediaStreamSource unavailable'));
      }
      var created = createSource(tizenApi, cfg.latencyMode != null ? cfg.latencyMode : 2);
      if (!created || !created.source) {
        return Promise.reject(new Error('Failed to create ElementaryMediaStreamSource'));
      }
      var source = created.source;
      var videoEl = cfg.videoElement || null;
      var onSessionId = cfg.onSessionId || function () {};
      var onAppendError = cfg.onAppendError || function () {};

      activeSource = source;
      activeVideoEl = videoEl;

      if (videoEl && urlApi && typeof urlApi.createObjectURL === 'function') {
        activeUrl = urlApi.createObjectURL(source);
        videoEl.src = activeUrl;
      }

      var audioPromise = Promise.resolve({ track: null, addMode: 'none' });
      var audioCh = cfg.audioChannels || 0;
      if (audioCh > 0 && CHANNEL_LAYOUTS[audioCh]) {
        audioPromise = addTrackCompat(source, 'audio', {
          mimeType: 'audio/webm; codecs="pcm"',
          extradata: new Uint8Array(0),
          decodingMode: 'hardware',
          sampleFormat: 'SampleFormatS16',
          channelLayout: CHANNEL_LAYOUTS[audioCh],
          samplesPerSecond: cfg.audioSampleRate || 48000,
        });
      }

      var videoMime = cfg.mimeType || videoMimeForFormat(cfg.videoFormat || 1);
      var addMode = 'sync';
      return audioPromise
        .then(function (audioRes) {
          activeAudioTrack = audioRes.track;
          return addTrackCompat(source, 'video', {
            mimeType: videoMime,
            extradata: new Uint8Array(0),
            decodingMode: 'hardware',
            width: cfg.width || 1920,
            height: cfg.height || 1080,
            framerateNum: cfg.fps || 60,
            framerateDen: 1,
          });
        })
        .then(function (videoRes) {
          activeVideoTrack = videoRes.track;
          addMode = videoRes.addMode;
          if (!activeVideoTrack || typeof activeVideoTrack.trackId !== 'number') {
            throw new Error('EMSS video track missing numeric trackId');
          }

          var hasNativeSessionId = typeof activeVideoTrack.sessionId === 'number';
          var emulatedSessionId = hasNativeSessionId ? activeVideoTrack.sessionId : 0;

          function attachTrackListeners(track, kind) {
            if (!track || typeof track.addEventListener !== 'function') return;
            if (hasNativeSessionId) {
              track.addEventListener('sessionidchanged', function (ev) {
                var sid = ev && typeof ev.sessionId === 'number' ? ev.sessionId : track.sessionId;
                if (typeof sid === 'number') onSessionId(kind, track.trackId, sid);
              });
            } else {
              // Tizen 5.5 legacy-emss sessionId emulation (`library_tizen_emss.js:2532`).
              track.addEventListener('trackclosed', function () {
                emulatedSessionId += 1;
                onSessionId(kind, track.trackId, emulatedSessionId);
              });
            }
            track.addEventListener('appenderror', function (ev) {
              onAppendError(kind, ev);
            });
          }
          attachTrackListeners(activeVideoTrack, 'video');
          if (activeAudioTrack) attachTrackListeners(activeAudioTrack, 'audio');

          return new Promise(function (resolve, reject) {
            var settled = false;
            var timer = setTimeout(function () {
              if (settled) return;
              settled = true;
              reject(new Error('EMSS open timed out'));
            }, cfg.timeoutMs || EMSS_SETUP_TIMEOUT_MS);

            function finishOpen() {
              if (settled) return;
              settled = true;
              clearTimeout(timer);
              if (videoEl && typeof videoEl.play === 'function') {
                var p = videoEl.play();
                if (p && typeof p.catch === 'function') p.catch(function () {});
              }
              resolve({
                videoTrackId: activeVideoTrack.trackId,
                audioTrackId: activeAudioTrack ? activeAudioTrack.trackId : -1,
                videoSessionId: hasNativeSessionId ? activeVideoTrack.sessionId : -1,
                audioSessionId:
                  activeAudioTrack && typeof activeAudioTrack.sessionId === 'number'
                    ? activeAudioTrack.sessionId
                    : -1,
                ctorMode: created.ctorMode,
                addMode: addMode,
                emssVersion: created.emssInfo ? created.emssInfo.version : 'unknown',
                hasNativeSessionId: hasNativeSessionId,
              });
            }

            if (typeof source.addEventListener === 'function') {
              source.addEventListener('sourceopen', finishOpen);
            } else if ('onsourceopen' in source) {
              source.onsourceopen = finishOpen;
            }

            try {
              var openRes = source.open();
              if (openRes && typeof openRes.then === 'function') {
                openRes.then(finishOpen, function (err) {
                  if (!settled) { settled = true; clearTimeout(timer); reject(err); }
                });
              } else if (!source.readyState || source.readyState === 'open') {
                // Synchronous stubs that immediately reach 'open' without firing sourceopen.
                finishOpen();
              }
            } catch (err) {
              if (!settled) { settled = true; clearTimeout(timer); reject(err); }
            }
          });
        })
        .catch(function (err) {
          close();
          throw err;
        });
    }

    function appendFallbackPacket(kind, packet, payload) {
      var track = kind === 'audio' ? activeAudioTrack : activeVideoTrack;
      if (!track) return false;
      if (typeof track.appendPacket === 'function') {
        track.appendPacket(packet, payload);
        return true;
      }
      return false;
    }

    return {
      openMedia: openMedia,
      flush: flush,
      close: close,
      appendFallbackPacket: appendFallbackPacket,
    };
  }

  root.NightjarTizenEmssHost = {
    createEmssHost: createEmssHost,
    videoMimeForFormat: videoMimeForFormat,
    getAvailableApis: getAvailableApis,
  };
})(typeof self !== 'undefined' ? self : (typeof window !== 'undefined' ? window : (typeof global !== 'undefined' ? global : this)));
