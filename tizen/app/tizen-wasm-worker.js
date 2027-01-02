// Dedicated Web Worker hosting Nightjar's entire `nightjar_tizen_wasm.wasm`
// runtime (`SocketsManager` + `SideThreadElementaryMediaTrack.appendPacketSync`).
//
// On Samsung Tizen 5.5-9 TVs, `tizentvwasm.SocketsManager` and
// `tizentvwasm.SideThreadElementaryMediaTrack.appendPacketSync` MUST execute on
// a Web Worker, never the main UI thread. All protocol logic, discovery,
// pairing, RTSP, ENet control, Opus decoding, and video depacketization run here.
//
// Strictly ES2017 / Chromium M69-compatible (no `globalThis`, `?.`, `??`, BigInt).
(function (workerSelf) {
  'use strict';

  if (typeof workerSelf.NightjarTizenQuirks === 'undefined' && typeof workerSelf.importScripts === 'function') {
    try {
      workerSelf.importScripts('./tizen-tv-quirks.js');
    } catch (_e) {}
  }
  if (typeof workerSelf.NightjarTizenWasm === 'undefined' && typeof workerSelf.importScripts === 'function') {
    try {
      workerSelf.importScripts('./tizen-wasm-runtime.js');
    } catch (_e) {
      // Inline/Blob test bootstrap may have already loaded `NightjarTizenWasm`.
    }
  }

  var wasmMod = null;
  var emssHandles = null;
  var streamTimer = null;
  var discoverTimer = null;
  var discoverGen = 0;

  function nowMs() {
    return workerSelf.performance && typeof workerSelf.performance.now === 'function'
      ? workerSelf.performance.now()
      : Date.now();
  }

  function stopStreamLoop() {
    if (streamTimer) {
      clearInterval(streamTimer);
      streamTimer = null;
    }
  }

  function stopDiscoveryLoop() {
    discoverGen += 1;
    if (discoverTimer) {
      clearTimeout(discoverTimer);
      discoverTimer = null;
    }
    if (wasmMod && typeof wasmMod.stopDiscovery === 'function') {
      try { wasmMod.stopDiscovery(); } catch (_e) {}
    }
  }

  function reply(id, ok, result, error, transfers) {
    var msg = { type: 'rpc_result', id: id, ok: ok };
    if (ok) msg.result = result;
    else msg.error = String((error && error.message) || error || 'Worker error');
    if (transfers && transfers.length) workerSelf.postMessage(msg, transfers);
    else workerSelf.postMessage(msg);
  }

  function loadWasmBytes(msg) {
    if (msg.wasmBytes) {
      return Promise.resolve(
        msg.wasmBytes instanceof Uint8Array ? msg.wasmBytes : new Uint8Array(msg.wasmBytes),
      );
    }
    var url = msg.wasmUrl || './nightjar_tizen_wasm.wasm';
    if (typeof workerSelf.fetch === 'function') {
      return workerSelf
        .fetch(url)
        .then(function (r) {
          if (!r || !r.ok) throw new Error('fetch wasm failed');
          return r.arrayBuffer();
        })
        .then(function (ab) { return new Uint8Array(ab); })
        .catch(function () { return loadWasmXhr(url); });
    }
    return loadWasmXhr(url);
  }

  function loadWasmXhr(url) {
    return new Promise(function (resolve, reject) {
      var xhr = new XMLHttpRequest();
      xhr.open('GET', url, true);
      xhr.responseType = 'arraybuffer';
      xhr.onload = function () {
        if (xhr.response) resolve(new Uint8Array(xhr.response));
        else reject(new Error('Could not load Nightjar WASM binary'));
      };
      xhr.onerror = function () { reject(new Error('Could not load Nightjar WASM binary')); };
      xhr.send();
    });
  }

  function handleMessage(ev) {
    var msg = ev && ev.data ? ev.data : {};
    var op = msg.op;
    var id = msg.id;

    // Fast-path input messages (no RPC reply allocation overhead).
    if (op === 'input_key') {
      if (wasmMod) {
        var t0 = nowMs();
        wasmMod.sendKey(msg.vk, msg.down, msg.mods);
        wasmMod.tickStream(t0 * 1000);
        if (msg.traceId != null) {
          workerSelf.postMessage({ type: 'input_ack', traceId: msg.traceId, workerMs: nowMs() });
        }
      }
      return;
    }
    if (op === 'input_gamepad') {
      if (wasmMod) {
        var tg = nowMs();
        wasmMod.sendGamepad(msg.pad);
        wasmMod.tickStream(tg * 1000);
        if (msg.traceId != null) {
          workerSelf.postMessage({ type: 'input_ack', traceId: msg.traceId, workerMs: nowMs() });
        }
      }
      return;
    }
    if (op === 'input_mouse_move') {
      if (wasmMod) wasmMod.sendMouseMove(msg.dx, msg.dy);
      return;
    }
    if (op === 'input_mouse_button') {
      if (wasmMod) wasmMod.sendMouseButton(msg.button, msg.down);
      return;
    }
    if (op === 'emss_session_id') {
      if (emssHandles) {
        if (msg.kind === 'audio') emssHandles.audioSessionId = msg.sessionId;
        else emssHandles.videoSessionId = msg.sessionId;
      }
      return;
    }

    if (op === 'init') {
      loadWasmBytes(msg)
        .then(function (bytes) {
          var tw = workerSelf.tizentvwasm;
          return workerSelf.NightjarTizenWasm.instantiate(bytes, {
            tizentvwasm: tw,
            isWorker: true,
            getEmssHandles: function () { return emssHandles; },
            onEmssControl: function (action) {
              workerSelf.postMessage({ type: 'emss_control', action: action });
            },
            onEmssFallbackAppend: function (kind, packet, payload) {
              var copy = new Uint8Array(payload);
              workerSelf.postMessage(
                { type: 'emss_fallback_append', kind: kind, packet: packet, payload: copy },
                [copy.buffer],
              );
            },
          });
        })
        .then(function (mod) {
          wasmMod = mod;
          var tw = workerSelf.tizentvwasm;
          var hasSideThread = Boolean(
            tw &&
              tw.SideThreadElementaryMediaTrack &&
              typeof tw.SideThreadElementaryMediaTrack.appendPacketSync === 'function',
          );
          var hasSockets = Boolean(tw && tw.SocketsManager);
          reply(id, true, {
            engineInfo: mod.engineInfo(),
            hasSideThreadEmss: hasSideThread,
            hasSockets: hasSockets,
            emssAppendPath: hasSideThread ? 'worker-side-thread' : 'page-fallback',
          });
        })
        .catch(function (err) { reply(id, false, null, err); });
      return;
    }

    if (!wasmMod) {
      reply(id, false, null, 'WASM worker not initialized');
      return;
    }

    try {
      if (op === 'generate_identity') {
        reply(id, true, wasmMod.generateIdentity());
      } else if (op === 'select_video_mime') {
        reply(
          id,
          true,
          wasmMod.selectVideoMime(msg.videoFormat, msg.width, msg.height, msg.fps),
        );
      } else if (op === 'pair_host') {
        stopDiscoveryLoop();
        reply(id, true, wasmMod.pairHost(msg.req));
      } else if (op === 'connect_host') {
        reply(id, true, wasmMod.connectHost(msg.req));
      } else if (op === 'fetch_app_asset') {
        var bytes = wasmMod.fetchAppAsset(msg.req);
        var copy = new Uint8Array(bytes);
        reply(id, true, copy, null, [copy.buffer]);
      } else if (op === 'cancel_game') {
        reply(id, true, wasmMod.cancelGame(msg.req));
      } else if (op === 'discover_start') {
        stopDiscoveryLoop();
        var myGen = ++discoverGen;
        wasmMod.startDiscovery(msg.cfg || {});
        reply(id, true, { started: true });
        var stepFn = function () {
          if (myGen !== discoverGen || !wasmMod) return;
          try {
            var res = wasmMod.stepDiscovery(nowMs());
            workerSelf.postMessage({ type: 'discover_step', result: res });
            if (res.done) {
              discoverTimer = null;
              return;
            }
            discoverTimer = setTimeout(stepFn, 0);
          } catch (err) {
            discoverTimer = null;
            workerSelf.postMessage({
              type: 'discover_step',
              result: { done: true, scanned: 0, total: 0, mdns_mode: 'error', newly_found: [] },
              error: String((err && err.message) || err),
            });
          }
        };
        discoverTimer = setTimeout(stepFn, 0);
      } else if (op === 'discover_stop') {
        stopDiscoveryLoop();
        reply(id, true, { stopped: true });
      } else if (op === 'stream_start') {
        stopDiscoveryLoop();
        stopStreamLoop();
        emssHandles = msg.emssHandles || null;
        wasmMod.startStream(msg.cfg, Math.round(nowMs() * 1000));
        var lastStatsMs = 0;
        streamTimer = setInterval(function () {
          if (!wasmMod) return;
          var tNow = nowMs();
          var st = wasmMod.tickStream(Math.round(tNow * 1000));
          var events = wasmMod.drainStreamEvents();
          var hasEvents = Boolean(events && events.length > 0);
          var isEnded = st === 3 || st === 4;
          if (hasEvents || isEnded || tNow - lastStatsMs >= 500) {
            lastStatsMs = tNow;
            var stats = wasmMod.streamStats();
            workerSelf.postMessage({
              type: 'stream_events',
              events: hasEvents ? events : [],
              state: st,
              stats: stats,
            });
          }
          if (isEnded) {
            stopStreamLoop();
          }
        }, 8);
        reply(id, true, { started: true });
      } else if (op === 'stream_pause') {
        wasmMod.pauseStream();
        emssHandles = null;
        reply(id, true, { paused: true });
      } else if (op === 'stream_resume') {
        // Page thread reopened EMSS and handed fresh trackId/sessionId handles.
        if (msg.emssHandles) {
          emssHandles = msg.emssHandles;
        }
        wasmMod.resumeStream(Math.round(nowMs() * 1000));
        reply(id, true, { resumed: true });
      } else if (op === 'stream_request_idr') {
        wasmMod.requestIdr();
        reply(id, true, { ok: true });
      } else if (op === 'stream_stop') {
        stopStreamLoop();
        wasmMod.stopStream();
        emssHandles = null;
        reply(id, true, { stopped: true });
      } else if (op === 'stream_stats') {
        reply(id, true, wasmMod.streamStats());
      } else {
        reply(id, false, null, 'Unknown worker op: ' + op);
      }
    } catch (err) {
      reply(id, false, null, err);
    }
  }

  workerSelf.onmessage = handleMessage;
  workerSelf.postMessage({ type: 'worker_booted' });
})(self);
