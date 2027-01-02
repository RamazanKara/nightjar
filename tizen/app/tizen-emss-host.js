// Main-thread Samsung `ElementaryMediaStreamSource` + `<video>` lifecycle bridge.
// Follows Samsung's exact EMSS state machine (`library_tizen_emss.js:1577-1591,1925-1937`):
//   detached -> video.src = URL.createObjectURL(source) -> sourceclosed (readyState='closed')
//   -> addAudioTrackAsync / addVideoTrackAsync -> source.open() -> open-pending
//   -> video.play() -> sourceopen + trackopen -> hand numeric trackId/sessionId to Worker
//   -> await source.close() -> source.destroy().
//
// `getAvailableApis` logic adapted from Samsung Emscripten SDK `library_tizen_tv_wasm.js`
// (Copyright 2020 Samsung Electronics, MIT / UIUC-NCSA; see NOTICE and rust/THIRD_PARTY.md).
// Strictly ES2017 / Chromium M69-compatible (no global-this, optional chaining, BigInt).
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

  function getQuirks(options) {
    if (root.NightjarTizenQuirks && typeof root.NightjarTizenQuirks.getQuirks === 'function') {
      return root.NightjarTizenQuirks.getQuirks(options && options.quirks);
    }
    return {
      emssCtorMode: 'auto',
      emssAddTrackMode: 'auto',
      emssSendSessionId: 'auto',
      validateCodecBeforeLaunch: true,
      videoCodecProfileOverrides: {},
    };
  }

  function getAvailableApis(tw) {
    if (root.NightjarTizenQuirks && typeof root.NightjarTizenQuirks.getAvailableApis === 'function') {
      return root.NightjarTizenQuirks.getAvailableApis(tw);
    }
    if (root.NightjarTizenWasm && typeof root.NightjarTizenWasm.getAvailableApis === 'function') {
      return root.NightjarTizenWasm.getAvailableApis(tw);
    }
    return tw && Array.isArray(tw.availableApis) ? tw.availableApis : [];
  }

  function createSource(tw, latencyIndex, quirks) {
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
    var ctorMode = (quirks && quirks.emssCtorMode) || 'auto';
    var useModernCtor =
      ctorMode === 'construct-with-modes' ||
      (ctorMode === 'auto' && features.indexOf('construct-with-modes') !== -1);
    if (useModernCtor) {
      return {
        source: new tw.ElementaryMediaStreamSource(
          LATENCY_MODES[mode] || 'latency-mode-low',
          'rendering-mode-media-element',
        ),
        ctorMode: 'construct-with-modes',
        latencyUsed: LATENCY_MODES[mode] || 'latency-mode-low',
        emssInfo: emssInfo,
      };
    }
    return {
      source: new tw.ElementaryMediaStreamSource(LEGACY_LATENCY_MODES[mode] || 'low-latency'),
      ctorMode: 'legacy-single-arg',
      latencyUsed: LEGACY_LATENCY_MODES[mode] || 'low-latency',
      emssInfo: emssInfo,
    };
  }

  function addTrackCompat(source, kind, cfg, quirks) {
    var asyncName = kind === 'audio' ? 'addAudioTrackAsync' : 'addVideoTrackAsync';
    var syncName = kind === 'audio' ? 'addAudioTrack' : 'addVideoTrack';
    var mode = (quirks && quirks.emssAddTrackMode) || 'auto';
    // Prefer async variant when exposed (recommended on Tizen 6.0+ to avoid blocking UI).
    if (mode !== 'sync' && typeof source[asyncName] === 'function') {
      return source[asyncName](cfg).then(function (track) {
        return { track: track, addMode: 'async' };
      });
    }
    if (typeof source[syncName] === 'function') {
      var res = source[syncName](cfg);
      if (res && typeof res.then === 'function') {
        return res.then(function (track) {
          return { track: track, addMode: 'sync-promise' };
        });
      }
      return Promise.resolve({ track: res, addMode: 'sync' });
    }
    return Promise.reject(new Error('EMSS missing ' + syncName));
  }

  function resolveMimeWithOverrides(mimeType, quirks) {
    var map = quirks && quirks.videoCodecProfileOverrides;
    if (map && typeof map[mimeType] === 'string' && map[mimeType]) {
      return map[mimeType];
    }
    return mimeType;
  }

  function resolveLatencyModeString(tw, latencyIndex) {
    var apis = getAvailableApis(tw);
    var features = [];
    for (var i = 0; i < apis.length; i++) {
      if (apis[i] && apis[i].name === 'ElementaryMediaStreamSource' && Array.isArray(apis[i].features)) {
        features = apis[i].features;
        break;
      }
    }
    var mode = latencyIndex != null ? latencyIndex : 2;
    if (mode === 2 && features.length > 0 && features.indexOf('ultra-low-latency') === -1) {
      mode = 1;
    }
    return {
      modeIndex: mode,
      modeString: LATENCY_MODES[mode] || 'latency-mode-low',
    };
  }

  /**
   * Probes Samsung's `ElementaryMediaTrack.ValidateVideoConfig(config, latencyMode, renderingMode)`
   * (3 required arguments per `library_tizen_emss.js:2438`) on the TV for each candidate
   * `{ formatBit, label, mimeType, width, height, fps }` before `/launch` (Q10).
   */
  function probeVideoCodecs(tizenApi, candidates, options) {
    var tw = tizenApi || root.tizentvwasm;
    var quirks = getQuirks(options);
    var validator =
      tw &&
      tw.ElementaryMediaTrack &&
      typeof tw.ElementaryMediaTrack.ValidateVideoConfig === 'function'
        ? tw.ElementaryMediaTrack.ValidateVideoConfig
        : null;
    var requestedIndex = options && options.latencyMode != null ? options.latencyMode : 2;
    var resolved = resolveLatencyModeString(tw, requestedIndex);
    var renderingMode = 'rendering-mode-media-element';

    function runPass(latencyStr) {
      var results = [];
      var supportedMask = 0;
      for (var i = 0; i < candidates.length; i++) {
        var c = candidates[i];
        var mime = resolveMimeWithOverrides(c.mimeType, quirks);
        var status = 'ConfigSupported';
        var supported = true;
        if (quirks.validateCodecBeforeLaunch !== false && validator) {
          try {
            status = validator(
              {
                mimeType: mime,
                extradata: new Uint8Array(0),
                decodingMode: 'hardware',
                width: c.width,
                height: c.height,
                framerateNum: c.fps,
                framerateDen: 1,
              },
              latencyStr,
              renderingMode,
            );
            supported = status === 'ConfigSupported' || status === true;
          } catch (err) {
            status = (err && err.name) || String(err);
            supported = false;
          }
        }
        if (supported) supportedMask |= c.formatBit;
        results.push({
          formatBit: c.formatBit,
          label: c.label,
          mimeType: mime,
          supported: supported,
          status: String(status),
        });
      }
      return { supportedMask: supportedMask, results: results };
    }

    var pass = runPass(resolved.modeString);
    var latencyUsed = resolved.modeString;
    var latencyModeIndex = resolved.modeIndex;
    var fallbackToSafeLatency = false;

    // If a TV rejects ultra-low latency for all codecs (e.g. Tizen 9/10 quirk), test
    // latency-mode-normal so Automatic can still launch safely instead of failing.
    if (
      pass.supportedMask === 0 &&
      validator &&
      resolved.modeString === 'latency-mode-ultra-low' &&
      options &&
      options.allowSafeLatencyFallback
    ) {
      var safePass = runPass('latency-mode-normal');
      if (safePass.supportedMask !== 0) {
        pass = safePass;
        latencyUsed = 'latency-mode-normal';
        latencyModeIndex = 0;
        fallbackToSafeLatency = true;
      }
    }

    return {
      validatorAvailable: Boolean(validator),
      supportedMask: pass.supportedMask,
      results: pass.results,
      latencyModeUsed: latencyUsed,
      latencyModeIndex: latencyModeIndex,
      fallbackToSafeLatency: fallbackToSafeLatency,
    };
  }

  /**
   * Probes Samsung's `ElementaryMediaTrack.ValidateAudioConfig(config)` (1 required argument
   * per `library_tizen_emss.js:2410`) for surround PCM channel layouts (Q11).
   */
  function probeAudioConfig(tizenApi, channels, sampleRate) {
    var tw = tizenApi || root.tizentvwasm;
    var layout = CHANNEL_LAYOUTS[channels] || 'ChannelLayoutStereo';
    var validator =
      tw &&
      tw.ElementaryMediaTrack &&
      typeof tw.ElementaryMediaTrack.ValidateAudioConfig === 'function'
        ? tw.ElementaryMediaTrack.ValidateAudioConfig
        : null;
    if (!validator) {
      return { validatorAvailable: false, supported: true, status: 'unavailable', channelLayout: layout };
    }
    try {
      var status = validator({
        mimeType: 'audio/webm; codecs="pcm"',
        extradata: new Uint8Array(0),
        decodingMode: 'hardware',
        sampleFormat: 'SampleFormatS16',
        channelLayout: layout,
        samplesPerSecond: sampleRate || 48000,
      });
      return {
        validatorAvailable: true,
        supported: status === 'ConfigSupported' || status === true,
        status: String(status),
        channelLayout: layout,
      };
    } catch (err) {
      return {
        validatorAvailable: true,
        supported: false,
        status: (err && err.name) || String(err),
        channelLayout: layout,
      };
    }
  }

  function waitWithTimeout(promise, ms, label) {
    return new Promise(function (resolve, reject) {
      var settled = false;
      var timer = setTimeout(function () {
        if (!settled) {
          settled = true;
          reject(new Error(label + ' timed out (' + ms + 'ms)'));
        }
      }, ms);
      promise.then(
        function (val) {
          if (!settled) {
            settled = true;
            clearTimeout(timer);
            resolve(val);
          }
        },
        function (err) {
          if (!settled) {
            settled = true;
            clearTimeout(timer);
            reject(err);
          }
        },
      );
    });
  }

  function createEmssHost(options) {
    var tw = (options && options.tizentvwasm) || root.tizentvwasm;
    var urlApi = (options && options.URL) || root.URL;
    var activeSource = null;
    var activeUrl = null;
    var activeVideoTrack = null;
    var activeAudioTrack = null;
    var activeVideoEl = null;
    var closingPromise = null;

    function close() {
      if (!activeSource && closingPromise) {
        return closingPromise;
      }
      var src = activeSource;
      var vid = activeVideoEl;
      var url = activeUrl;
      activeSource = null;
      activeVideoTrack = null;
      activeAudioTrack = null;
      activeVideoEl = null;
      activeUrl = null;

      if (vid) {
        try { vid.pause(); } catch (_e1) {}
      }

      var closePromise = Promise.resolve();
      if (src) {
        try {
          var res = src.close();
          if (res && typeof res.then === 'function') {
            closePromise = res.catch(function () {});
          }
        } catch (_e2) {}
      }

      var pending = closePromise.then(function () {
        if (src && typeof src.destroy === 'function') {
          try { src.destroy(); } catch (_e3) {}
        }
        if (vid) {
          try { vid.removeAttribute('src'); } catch (_e4) {}
          try { if (typeof vid.load === 'function') vid.load(); } catch (_e5) {}
        }
        if (url && urlApi && typeof urlApi.revokeObjectURL === 'function') {
          try { urlApi.revokeObjectURL(url); } catch (_e6) {}
        }
        if (closingPromise === pending) closingPromise = null;
      });
      closingPromise = pending;
      return pending;
    }

    function flush() {
      if (
        activeSource &&
        typeof activeSource.flush === 'function' &&
        (!activeSource.readyState || activeSource.readyState === 'open')
      ) {
        try { activeSource.flush(); } catch (_e) {}
      }
    }

    function openMedia(cfg) {
      var timeoutMs = (cfg && cfg.timeoutMs) || EMSS_SETUP_TIMEOUT_MS;
      var quirks = getQuirks(cfg || options);
      var transitions = [];
      return close().then(function () {
        var tizenApi = (cfg && cfg.tizentvwasm) || tw || root.tizentvwasm;
        if (!tizenApi || !tizenApi.ElementaryMediaStreamSource) {
          throw new Error('ElementaryMediaStreamSource unavailable');
        }
        var created = createSource(tizenApi, cfg.latencyMode != null ? cfg.latencyMode : 2, quirks);
        if (!created || !created.source) {
          throw new Error('Failed to create ElementaryMediaStreamSource');
        }
        var source = created.source;
        var videoEl = cfg.videoElement || null;
        var onSessionId = cfg.onSessionId || function () {};
        var onAppendError = cfg.onAppendError || function () {};
        var isLegacy =
          created.emssInfo &&
          Array.isArray(created.emssInfo.features) &&
          created.emssInfo.features.indexOf('legacy-emss') !== -1;

        activeSource = source;
        activeVideoEl = videoEl;
        transitions.push('init:' + (source.readyState || 'none'));

        // Step 1: Register sourceclosed BEFORE attaching URL.createObjectURL(source) to <video>.
        var closedReady = new Promise(function (resolve) {
          var done = false;
          function onClosed() {
            if (done) return;
            done = true;
            transitions.push('sourceclosed');
            resolve();
          }
          if (typeof source.addEventListener === 'function') {
            source.addEventListener('sourceclosed', onClosed);
          } else if ('onsourceclosed' in source) {
            source.onsourceclosed = onClosed;
          }
          if (videoEl && urlApi && typeof urlApi.createObjectURL === 'function') {
            activeUrl = urlApi.createObjectURL(source);
            videoEl.src = activeUrl;
          }
          if (!source.readyState || source.readyState === 'closed') {
            onClosed();
          }
        });

        var addMode = 'sync';
        return waitWithTimeout(closedReady, timeoutMs, 'EMSS attach (sourceclosed)')
          .then(function () {
            // Step 2: Add audio & video tracks while readyState === 'closed'.
            var audioCh = cfg.audioChannels || 0;
            if (audioCh > 0 && CHANNEL_LAYOUTS[audioCh]) {
              return addTrackCompat(
                source,
                'audio',
                {
                  mimeType: 'audio/webm; codecs="pcm"',
                  extradata: new Uint8Array(0),
                  decodingMode: 'hardware',
                  sampleFormat: 'SampleFormatS16',
                  channelLayout: CHANNEL_LAYOUTS[audioCh],
                  samplesPerSecond: cfg.audioSampleRate || 48000,
                },
                quirks,
              );
            }
            return { track: null, addMode: 'none' };
          })
          .then(function (audioRes) {
            activeAudioTrack = audioRes.track;
            if (!cfg.mimeType) {
              throw new Error('EMSS openMedia requires explicit validated mimeType');
            }
            var resolvedMime = resolveMimeWithOverrides(cfg.mimeType, quirks);
            return addTrackCompat(
              source,
              'video',
              {
                mimeType: resolvedMime,
                extradata: new Uint8Array(0),
                decodingMode: 'hardware',
                width: cfg.width || 1920,
                height: cfg.height || 1080,
                framerateNum: cfg.fps || 60,
                framerateDen: 1,
              },
              quirks,
            );
          })
          .then(function (videoRes) {
            activeVideoTrack = videoRes.track;
            addMode = videoRes.addMode;
            if (!activeVideoTrack || typeof activeVideoTrack.trackId !== 'number') {
              throw new Error('EMSS video track missing numeric trackId');
            }
            transitions.push('tracks-added:' + addMode);

            var sidMode = quirks.emssSendSessionId || 'auto';
            var hasNativeSessionId =
              sidMode === 'never'
                ? false
                : sidMode === 'always'
                  ? typeof activeVideoTrack.sessionId === 'number'
                  : !isLegacy && typeof activeVideoTrack.sessionId === 'number';
            var tracksToOpen = [activeVideoTrack];
            if (activeAudioTrack) tracksToOpen.push(activeAudioTrack);

            var openTrackCount = 0;
            var sourceIsOpen = false;
            var playCalled = false;

            function triggerPlay() {
              if (playCalled) return;
              playCalled = true;
              if (videoEl && typeof videoEl.play === 'function') {
                transitions.push('video.play');
                var p = videoEl.play();
                if (p && typeof p.catch === 'function') p.catch(function () {});
              }
            }

            // Step 3: Register sourceopenpending, sourceopen, and trackopen BEFORE source.open().
            var openReady = new Promise(function (resolve, reject) {
              var settled = false;
              function maybeDone() {
                if (settled) return;
                if (sourceIsOpen && openTrackCount >= tracksToOpen.length) {
                  settled = true;
                  resolve();
                }
              }

              function watchTrack(track, kind) {
                var opened = false;
                function markOpen() {
                  if (opened) return;
                  opened = true;
                  openTrackCount += 1;
                  transitions.push('trackopen:' + kind);
                  maybeDone();
                }
                if (typeof track.addEventListener === 'function') {
                  track.addEventListener('trackopen', markOpen);
                  if (hasNativeSessionId) {
                    track.addEventListener('sessionidchanged', function (ev) {
                      var sid = ev && typeof ev.sessionId === 'number' ? ev.sessionId : track.sessionId;
                      if (typeof sid === 'number') onSessionId(kind, track.trackId, sid);
                    });
                  }
                  track.addEventListener('appenderror', function (ev) {
                    onAppendError(kind, ev);
                  });
                }
                return markOpen;
              }

              var markVideoOpen = watchTrack(activeVideoTrack, 'video');
              var markAudioOpen = activeAudioTrack ? watchTrack(activeAudioTrack, 'audio') : null;

              function onOpenPending() {
                transitions.push('sourceopenpending');
                triggerPlay();
              }

              function onSourceOpen() {
                if (!sourceIsOpen) {
                  sourceIsOpen = true;
                  transitions.push('sourceopen');
                }
                triggerPlay();
                // Compatibility with stubs/firmware where track.isOpen flips on sourceopen without trackopen.
                if (activeVideoTrack.isOpen === true) markVideoOpen();
                if (activeAudioTrack && activeAudioTrack.isOpen === true && markAudioOpen) markAudioOpen();
                if (typeof activeVideoTrack.addEventListener !== 'function') {
                  markVideoOpen();
                  if (markAudioOpen) markAudioOpen();
                }
                maybeDone();
              }

              if (typeof source.addEventListener === 'function') {
                source.addEventListener('sourceopenpending', onOpenPending);
                source.addEventListener('sourceopen', onSourceOpen);
              } else {
                if ('onsourceopenpending' in source) source.onsourceopenpending = onOpenPending;
                if ('onsourceopen' in source) source.onsourceopen = onSourceOpen;
              }

              try {
                transitions.push('source.open');
                var openRes = source.open();
                // On real Samsung TVs, `source.open()` transitions 'closed' -> 'open-pending'
                // asynchronously and emits `sourceopenpending`. Never call `video.play()` while
                // `readyState === 'closed'`, or `playCalled` would suppress `onOpenPending()`.
                if (source.readyState === 'open-pending') {
                  triggerPlay();
                } else if (source.readyState === 'open') {
                  onSourceOpen();
                }
                if (openRes && typeof openRes.then === 'function') {
                  openRes.then(
                    function () {
                      if (source.readyState === 'open') onSourceOpen();
                    },
                    function (err) {
                      if (!settled) { settled = true; reject(err); }
                    },
                  );
                }
              } catch (err) {
                if (!settled) { settled = true; reject(err); }
              }
            });

            return waitWithTimeout(openReady, timeoutMs, 'EMSS open (sourceopen+trackopen)').then(function () {
              return {
                videoTrackId: activeVideoTrack.trackId,
                audioTrackId: activeAudioTrack ? activeAudioTrack.trackId : -1,
                videoSessionId: hasNativeSessionId ? activeVideoTrack.sessionId : -1,
                audioSessionId:
                  hasNativeSessionId && activeAudioTrack && typeof activeAudioTrack.sessionId === 'number'
                    ? activeAudioTrack.sessionId
                    : -1,
                ctorMode: created.ctorMode,
                latencyUsed: created.latencyUsed,
                addMode: addMode,
                emssVersion: created.emssInfo ? created.emssInfo.version : 'unknown',
                hasNativeSessionId: hasNativeSessionId,
                transitions: transitions,
              };
            });
          })
          .catch(function (err) {
            return close().then(function () {
              throw err;
            });
          });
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
      probeVideoCodecs: function (candidates, probeOpts) {
        return probeVideoCodecs(tw || root.tizentvwasm, candidates, probeOpts || options);
      },
      probeAudioConfig: function (channels, sampleRate) {
        return probeAudioConfig(tw || root.tizentvwasm, channels, sampleRate);
      },
    };
  }

  root.NightjarTizenEmssHost = {
    createEmssHost: createEmssHost,
    getAvailableApis: getAvailableApis,
    probeVideoCodecs: probeVideoCodecs,
    probeAudioConfig: probeAudioConfig,
  };
})(typeof self !== 'undefined' ? self : (typeof window !== 'undefined' ? window : (typeof global !== 'undefined' ? global : this)));
