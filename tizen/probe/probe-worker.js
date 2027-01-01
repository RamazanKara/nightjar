// Plain Web Worker probe: tests whether Samsung Tizen exposes `tizentvwasm.SocketsManager`
// and `tizentvwasm.SideThreadElementaryMediaTrack` to a standard Web Worker without Emscripten
// pthreads, and verifies `nightjar_tizen_wasm.wasm` (WebAssembly 1.0 MVP) instantiation.
'use strict';

self.onmessage = async function (event) {
  var msg = event && event.data ? event.data : {};
  var result = {
    workerStarted: true,
    hasTizenTvWasm: typeof self.tizentvwasm !== 'undefined',
    hasSocketsManager: false,
    hasSideThreadEmss: false,
    udpCreateCloseOk: false,
    udpError: null,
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
      if (result.hasSocketsManager) {
        try {
          var fd = tw.SocketsManager.create('af_inet', 'sock_dgram', 0);
          tw.SocketsManager.close(fd);
          result.udpCreateCloseOk = true;
        } catch (sockErr) {
          result.udpError = String(sockErr && sockErr.message ? sockErr.message : sockErr);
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
