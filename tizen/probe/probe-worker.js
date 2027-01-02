// Plain Web Worker probe: tests whether Samsung Tizen exposes `tizentvwasm.SocketsManager`
// (including IPv4 multicast `ip_add_membership`) and `SideThreadElementaryMediaTrack`
// to a standard Web Worker without Emscripten pthreads, and verifies `nightjar_tizen_wasm.wasm`
// (WebAssembly 1.0 MVP, zero i64 FFI) instantiation inside the Worker.
'use strict';

self.onmessage = async function (event) {
  var msg = event && event.data ? event.data : {};
  var result = {
    workerStarted: true,
    hasTizenTvWasm: typeof self.tizentvwasm !== 'undefined',
    hasSocketsManager: false,
    hasSideThreadEmss: false,
    emssAppendPath: 'page-fallback',
    udpCreateCloseOk: false,
    udpError: null,
    multicastJoinOk: false,
    multicastError: null,
    wasmInstantiated: false,
    wasmTarget: null,
    wasmError: null,
  };

  try {
    var tw = self.tizentvwasm;
    if (tw) {
      result.hasSocketsManager = Boolean(tw.SocketsManager && typeof tw.SocketsManager.create === 'function');
      result.hasSideThreadEmss = Boolean(
        tw.SideThreadElementaryMediaTrack &&
          typeof tw.SideThreadElementaryMediaTrack.appendPacketSync === 'function',
      );
      result.emssAppendPath = result.hasSideThreadEmss ? 'worker-side-thread' : 'page-fallback';
      if (result.hasSocketsManager) {
        var fd = -1;
        try {
          fd = tw.SocketsManager.create('af_inet', 'sock_dgram', 0);
          result.udpCreateCloseOk = true;
          try {
            tw.SocketsManager.setSockOpt(fd, 'sol_socket', 'so_reuseaddr', 1);
            if (tw.IpMreq && tw.InetAddress) {
              var mreq = new tw.IpMreq(
                new tw.InetAddress(new Uint8Array([224, 0, 0, 251])),
                new tw.InetAddress(new Uint8Array([0, 0, 0, 0])),
              );
              tw.SocketsManager.setSockOpt(fd, 'ipproto_ip', 'ip_add_membership', mreq);
              result.multicastJoinOk = true;
            } else {
              result.multicastError = 'IpMreq unavailable';
            }
          } catch (mErr) {
            result.multicastError = String(mErr && mErr.message ? mErr.message : mErr);
          }
        } catch (sockErr) {
          result.udpError = String(sockErr && sockErr.message ? sockErr.message : sockErr);
        } finally {
          if (fd >= 0) {
            try { tw.SocketsManager.close(fd); } catch (_e) {}
          }
        }
      }
    }
  } catch (err) {
    result.udpError = String(err);
  }

  if (msg.wasmBytes) {
    try {
      if (typeof self.NightjarTizenWasm === 'undefined' && typeof importScripts === 'function') {
        importScripts('./tizen-wasm-runtime.js');
      }
      var mod = await self.NightjarTizenWasm.instantiate(msg.wasmBytes, {
        tizentvwasm: self.tizentvwasm,
        isWorker: true,
      });
      var info = mod.engineInfo();
      result.wasmInstantiated = Boolean(info && info.crate === 'nightjar-tizen-wasm');
      result.wasmTarget = info ? String(info.target) : null;
    } catch (wasmErr) {
      result.wasmError = String(wasmErr && wasmErr.message ? wasmErr.message : wasmErr);
    }
  }

  self.postMessage(result);
};
