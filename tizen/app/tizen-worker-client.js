// Thin page-side RPC client for Nightjar's dedicated WASM Web Worker.
// Keeps zero protocol state on the page thread: coordinates main-thread
// `ElementaryMediaStreamSource` (`NightjarTizenEmssHost`) with the Worker's
// `SocketsManager` + `SideThreadElementaryMediaTrack`, and supports instant
// cancellation (even mid-handshake, mid-scan, or during stream start) via
// `worker.terminate()` + clean Worker respawn.
//
// Strictly ES2017 / Chromium M69-compatible (no `globalThis`, `?.`, `??`, BigInt).
(function (root) {
  'use strict';

  function makeCancelError() {
    var err = new Error('Cancelled');
    err.cancelled = true;
    return err;
  }

  function createWorkerClient(options) {
    var opts = options || {};
    var worker = null;
    var workerReady = null;
    var cachedWasmBytes = opts.wasmBytes || root.__nightjarWasmBytes || null;
    var nextRpcId = 1;
    var pending = {};
    var emssHost = root.NightjarTizenEmssHost
      ? root.NightjarTizenEmssHost.createEmssHost({ tizentvwasm: opts.tizentvwasm || root.tizentvwasm })
      : null;

    var onDiscoverStep = null;
    var onStreamEvents = null;
    var onInputAck = null;
    var initInfo = null;
    var generation = 0;
    var lastOpenMediaArgs = null;

    function getQuirks() {
      if (root.NightjarTizenQuirks && typeof root.NightjarTizenQuirks.getQuirks === 'function') {
        return root.NightjarTizenQuirks.getQuirks(opts.quirks);
      }
      return { workerBootstrap: 'script' };
    }

    function rejectAllPending(err) {
      var ids = Object.keys(pending);
      for (var i = 0; i < ids.length; i++) {
        var entry = pending[ids[i]];
        delete pending[ids[i]];
        if (entry && entry.reject) entry.reject(err);
      }
    }

    function spawnRawWorker() {
      if (typeof root.__nightjarCreateWorker === 'function') {
        return root.__nightjarCreateWorker();
      }
      var quirks = getQuirks();
      if (quirks.workerBootstrap === 'blob' && typeof root.__nightjarWorkerBlobSource === 'string') {
        var blobOnly = new Blob([root.__nightjarWorkerBlobSource], { type: 'application/javascript' });
        return new Worker(URL.createObjectURL(blobOnly));
      }
      try {
        return new Worker(opts.workerUrl || './tizen-wasm-worker.js');
      } catch (err) {
        if (typeof root.__nightjarWorkerBlobSource === 'string') {
          var blob = new Blob([root.__nightjarWorkerBlobSource], { type: 'application/javascript' });
          return new Worker(URL.createObjectURL(blob));
        }
        throw err;
      }
    }

    function ensureWorker() {
      if (worker && workerReady) return workerReady;
      var myGen = ++generation;
      var w = spawnRawWorker();
      worker = w;

      w.onmessage = function (ev) {
        if (myGen !== generation) return;
        var msg = ev && ev.data ? ev.data : {};
        if (msg.type === 'rpc_result') {
          var entry = pending[msg.id];
          if (!entry) return;
          delete pending[msg.id];
          if (msg.ok) entry.resolve(msg.result);
          else entry.reject(new Error(msg.error || 'Worker RPC failed'));
        } else if (msg.type === 'discover_step') {
          if (typeof onDiscoverStep === 'function') onDiscoverStep(msg.result, msg.error);
        } else if (msg.type === 'stream_events') {
          if (typeof onStreamEvents === 'function') onStreamEvents(msg.events || [], msg.state, msg.stats);
        } else if (msg.type === 'emss_control') {
          if (emssHost) {
            if (msg.action === 'flush') emssHost.flush();
            else if (msg.action === 'close') emssHost.close();
          }
        } else if (msg.type === 'emss_fallback_append') {
          if (emssHost) emssHost.appendFallbackPacket(msg.kind, msg.packet, msg.payload);
        } else if (msg.type === 'input_ack') {
          if (typeof onInputAck === 'function') onInputAck(msg.traceId, msg.workerMs);
        }
      };

      w.onerror = function (err) {
        if (myGen !== generation) return;
        rejectAllPending(new Error((err && err.message) || 'WASM worker crashed'));
        worker = null;
        workerReady = null;
      };

      workerReady = callRaw(w, 'init', {
        wasmBytes: cachedWasmBytes || root.__nightjarWasmBytes || null,
        wasmUrl: opts.wasmUrl || './nightjar_tizen_wasm.wasm',
      }).then(function (info) {
        initInfo = info;
        return info;
      });
      return workerReady;
    }

    function callRaw(w, op, payload) {
      return new Promise(function (resolve, reject) {
        var id = nextRpcId++;
        pending[id] = { resolve: resolve, reject: reject };
        var msg = Object.assign({}, payload || {}, { op: op, id: id });
        w.postMessage(msg);
      });
    }

    function call(op, payload) {
      return ensureWorker().then(function () {
        if (!worker) throw makeCancelError();
        return callRaw(worker, op, payload);
      });
    }

    function terminateAndReset() {
      generation += 1;
      onDiscoverStep = null;
      onStreamEvents = null;
      lastOpenMediaArgs = null;
      rejectAllPending(makeCancelError());
      if (worker) {
        try { worker.terminate(); } catch (_e) {}
        worker = null;
      }
      workerReady = null;
      if (emssHost) emssHost.close();
    }

    return {
      init: function () { return ensureWorker(); },
      getInitInfo: function () { return initInfo; },
      generateIdentity: function () { return call('generate_identity'); },
      selectVideoMime: function (videoFormat, width, height, fps) {
        return call('select_video_mime', {
          videoFormat: videoFormat,
          width: width,
          height: height,
          fps: fps,
        });
      },
      probeVideoCodecs: function (candidates, probeOpts) {
        if (emssHost && typeof emssHost.probeVideoCodecs === 'function') {
          return emssHost.probeVideoCodecs(candidates, probeOpts);
        }
        var mask = 0;
        for (var i = 0; i < candidates.length; i++) mask |= candidates[i].formatBit;
        return { validatorAvailable: false, supportedMask: mask, results: candidates };
      },
      probeAudioConfig: function (channels, sampleRate) {
        if (emssHost && typeof emssHost.probeAudioConfig === 'function') {
          return emssHost.probeAudioConfig(channels, sampleRate);
        }
        return { validatorAvailable: false, supported: true, status: 'unavailable' };
      },
      pairHost: function (req) { return call('pair_host', { req: req }); },
      connectHost: function (req) { return call('connect_host', { req: req }); },
      fetchAppAsset: function (req) { return call('fetch_app_asset', { req: req }); },
      cancelGame: function (req) { return call('cancel_game', { req: req }); },

      startDiscovery: function (cfg, cb) {
        onDiscoverStep = cb;
        return call('discover_start', { cfg: cfg });
      },

      stopDiscovery: function (forceTerminate) {
        onDiscoverStep = null;
        if (forceTerminate) {
          terminateAndReset();
          return Promise.resolve();
        }
        if (!worker) return Promise.resolve();
        return call('discover_stop').catch(function () {});
      },

      startStream: function (streamCfg, mediaCfg, callbacks) {
        var myGen = generation;
        onStreamEvents = callbacks && callbacks.onStreamEvents ? callbacks.onStreamEvents : null;
        onInputAck = callbacks && callbacks.onInputAck ? callbacks.onInputAck : null;
        return ensureWorker().then(function () {
          if (myGen !== generation) throw makeCancelError();
          var mimePromise =
            mediaCfg && mediaCfg.mimeType
              ? Promise.resolve(mediaCfg.mimeType)
              : call('select_video_mime', {
                  videoFormat: streamCfg.video_format,
                  width: streamCfg.width,
                  height: streamCfg.height,
                  fps: streamCfg.fps,
                });
          return mimePromise.then(function (mimeType) {
            if (myGen !== generation) throw makeCancelError();
            var openArgs = {
              videoElement: mediaCfg && mediaCfg.videoElement,
              videoFormat: streamCfg.video_format,
              mimeType: mimeType,
              width: streamCfg.width,
              height: streamCfg.height,
              fps: streamCfg.fps,
              latencyMode: streamCfg.latency_mode,
              audioChannels: streamCfg.audio_channels,
              audioSampleRate: 48000,
              onSessionId: function (kind, trackId, sid) {
                if (worker && myGen === generation) {
                  worker.postMessage({ op: 'emss_session_id', kind: kind, trackId: trackId, sessionId: sid });
                }
              },
            };
            lastOpenMediaArgs = openArgs;
            var openPromise = emssHost ? emssHost.openMedia(openArgs) : Promise.resolve(null);
            return openPromise.then(function (handles) {
              if (myGen !== generation) {
                if (emssHost) emssHost.close();
                throw makeCancelError();
              }
              return call('stream_start', { cfg: streamCfg, emssHandles: handles }).then(function (res) {
                return Object.assign({}, res, { emssHandles: handles, mimeType: mimeType });
              });
            });
          });
        });
      },

      // Pause order: pause Worker first so zero appendPacketSync races happen, then await EMSS close.
      pauseStream: function () {
        return call('stream_pause').then(function (res) {
          if (emssHost) {
            return emssHost.close().then(function () { return res; });
          }
          return res;
        });
      },

      // Resume order: reopen EMSS on the page thread first, then pass fresh trackId/sessionId
      // handles to the Worker before calling stream_resume (which requests a fresh IDR keyframe).
      resumeStream: function () {
        var myGen = generation;
        var reopenPromise =
          emssHost && lastOpenMediaArgs
            ? emssHost.openMedia(lastOpenMediaArgs)
            : Promise.resolve(null);
        return reopenPromise.then(function (handles) {
          if (myGen !== generation) {
            if (emssHost) emssHost.close();
            throw makeCancelError();
          }
          return call('stream_resume', { emssHandles: handles }).then(function (res) {
            return Object.assign({}, res, { emssHandles: handles });
          });
        });
      },

      requestIdr: function () { return call('stream_request_idr'); },
      streamStats: function () { return call('stream_stats'); },

      // Stop order: stop Worker loop FIRST, then await EMSS close + destroy cleanly.
      stopStream: function () {
        onStreamEvents = null;
        lastOpenMediaArgs = null;
        var stopWorkerPromise = worker
          ? call('stream_stop').catch(function () {})
          : Promise.resolve();
        return stopWorkerPromise.then(function () {
          if (emssHost) return emssHost.close();
        });
      },

      // Instant cancellation of any in-flight blocking handshake, scan, or stream start.
      cancelAll: function () {
        terminateAndReset();
      },

      // Low-latency fire-and-forget input messages to the dedicated Worker.
      sendKey: function (vk, down, mods, traceId) {
        if (worker) {
          worker.postMessage({ op: 'input_key', vk: vk, down: down, mods: mods || 0, traceId: traceId });
        }
      },
      sendGamepad: function (pad, traceId) {
        if (worker) {
          worker.postMessage({ op: 'input_gamepad', pad: pad, traceId: traceId });
        }
      },
      sendMouseMove: function (dx, dy) {
        if (worker) worker.postMessage({ op: 'input_mouse_move', dx: dx, dy: dy });
      },
      sendMouseButton: function (button, down) {
        if (worker) worker.postMessage({ op: 'input_mouse_button', button: button, down: down });
      },
      setInputAckListener: function (cb) { onInputAck = cb; },
    };
  }

  root.NightjarTizenWorkerClient = {
    createWorkerClient: createWorkerClient,
  };
})(typeof self !== 'undefined' ? self : (typeof window !== 'undefined' ? window : (typeof global !== 'undefined' ? global : this)));
