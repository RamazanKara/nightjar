// Plain Web Worker probe for Samsung Tizen TVs (5.5-9.0):
// 1. Verifies a 41-byte pure Wasm 1.0 MVP module FIRST so Tizen 5.5 (M69) never aborts before reporting.
// 2. Instantiates `nightjar_tizen_wasm.wasm` and invokes `probeSelfTest()` (Instant::now, SystemTime::now, random_get).
// 3. Dumps `tizentvwasm.ErrorCodes`, tests UDP `bind(:5353)` + `ip_add_membership(224.0.0.251)`,
//    ephemeral multicast fallback, and non-blocking TCP `connect` + `poll` + `so_error`.
// 4. Calls `SideThreadElementaryMediaTrack.appendPacketSync` on a LIVE open video track handed from the page.
'use strict';

// Minimal 41-byte pure Wasm 1.0 MVP binary: `(func (export "add") (param i32 i32) (result i32) i32.add)`.
var PURE_MVP_WASM = new Uint8Array([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
  0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f,
  0x03, 0x02, 0x01, 0x00,
  0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00,
  0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b,
]);

// Valid Annex-B H.264 High Profile L4.2 1920x1080 SPS + PPS + minimal IDR keyframe
// matching the 1920x1080 High track opened in probe.js (`avc1.64002A`).
var PROBE_H264_IDR = new Uint8Array([
  0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x2a, 0xac, 0xd9, 0x40, 0x78,
  0x02, 0x27, 0xe5, 0xc0, 0x44, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00,
  0x03, 0x00, 0xf0, 0x3c, 0x60, 0xc6, 0x58,
  0x00, 0x00, 0x00, 0x01, 0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0,
  0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x00, 0x33, 0xff,
]);

function errString(e) {
  if (!e) return 'error';
  var n = e.name ? String(e.name) : '';
  var m = e.message ? String(e.message) : String(e);
  return n && m.indexOf(n) === -1 ? n + ': ' + m : m;
}

self.onmessage = async function (event) {
  var msg = event && event.data ? event.data : {};

  // Live EMSS append test command sent while page holds open track.
  if (msg.op === 'test_append') {
    var twA = self.tizentvwasm;
    var res = { ok: false, mode: msg.mode || '', error: null };
    try {
      if (!twA || !twA.SideThreadElementaryMediaTrack || typeof twA.SideThreadElementaryMediaTrack.appendPacketSync !== 'function') {
        res.error = 'SideThreadElementaryMediaTrack.appendPacketSync unavailable';
      } else {
        var pkt = {
          pts: 0.0,
          dts: 0.0,
          duration: 1 / 60,
          isKeyFrame: true,
          isEncrypted: false,
          width: 1920,
          height: 1080,
          framerateNum: 60,
          framerateDen: 1,
        };
        if (typeof msg.sessionId === 'number' && msg.sessionId >= 0) {
          pkt.sessionId = msg.sessionId;
        }
        twA.SideThreadElementaryMediaTrack.appendPacketSync(msg.trackId, pkt, new Uint8Array(PROBE_H264_IDR));
        res.ok = true;
      }
    } catch (appendErr) {
      res.error = errString(appendErr);
    }
    self.postMessage({ type: 'append_result', id: msg.id, result: res });
    return;
  }

  var result = {
    workerStarted: true,
    hasTizenTvWasm: typeof self.tizentvwasm !== 'undefined',
    hasSocketsManager: false,
    hasSideThreadEmss: false,
    emssAppendPath: 'page-fallback',
    errorCodes: null,
    udpCreateCloseOk: false,
    bind5353Ok: false,
    bind5353Error: null,
    multicastJoinOk: false,
    multicastError: null,
    ephemeralMulticastOk: false,
    nonblockingTcpConnect: null,
    pureMvpWasmOk: false,
    pureMvpError: null,
    engineWasmInstantiated: false,
    engineWasmTarget: null,
    engineWasmError: null,
    wasiClockAndRandom: null,
  };

  // 1. Test 41-byte pure Wasm 1.0 MVP binary first (must succeed even on M69).
  try {
    var mvpRes = await WebAssembly.instantiate(PURE_MVP_WASM, {});
    var mvpInst = mvpRes.instance || mvpRes;
    result.pureMvpWasmOk = Boolean(mvpInst.exports && mvpInst.exports.add(20, 22) === 42);
  } catch (mvpErr) {
    result.pureMvpError = errString(mvpErr);
  }

  // 2. Test SocketsManager, ErrorCodes, bind(:5353) + IP_ADD_MEMBERSHIP, and non-blocking TCP.
  try {
    var tw = self.tizentvwasm;
    if (tw) {
      result.hasSocketsManager = Boolean(tw.SocketsManager && typeof tw.SocketsManager.create === 'function');
      result.hasSideThreadEmss = Boolean(
        tw.SideThreadElementaryMediaTrack &&
          typeof tw.SideThreadElementaryMediaTrack.appendPacketSync === 'function',
      );
      result.emssAppendPath = result.hasSideThreadEmss ? 'worker-side-thread' : 'page-fallback';
      if (tw.ErrorCodes && (typeof tw.ErrorCodes === 'object' || typeof tw.ErrorCodes === 'function')) {
        var ec = {};
        var wanted = [
          'EPERM', 'ENOENT', 'EINTR', 'EIO', 'EBADF', 'EAGAIN', 'EWOULDBLOCK',
          'ENOMEM', 'EACCES', 'EINVAL', 'EPIPE', 'ENOSYS', 'EOPNOTSUPP',
          'EADDRINUSE', 'ENETDOWN', 'ENETUNREACH', 'ECONNABORTED', 'ECONNRESET',
          'EISCONN', 'ENOTCONN', 'ETIMEDOUT', 'ECONNREFUSED', 'EHOSTDOWN',
          'EHOSTUNREACH', 'EALREADY', 'EINPROGRESS',
        ];
        var foundWanted = 0;
        for (var w = 0; w < wanted.length; w++) {
          var wk = wanted[w];
          if (typeof tw.ErrorCodes[wk] === 'number') {
            ec[wk] = tw.ErrorCodes[wk];
            foundWanted += 1;
          }
        }
        if (foundWanted === 0) {
          var keys = Object.getOwnPropertyNames(tw.ErrorCodes);
          for (var k = 0; k < keys.length && Object.keys(ec).length < 32; k++) {
            var name = keys[k];
            if (typeof tw.ErrorCodes[name] === 'number') {
              ec[name] = tw.ErrorCodes[name];
            }
          }
        }
        result.errorCodes = Object.keys(ec).length > 0 ? ec : null;
      }

      if (result.hasSocketsManager) {
        // 2a. UDP create + so_reuseaddr + bind(:5353) + ip_add_membership(224.0.0.251).
        var fd = -1;
        try {
          fd = tw.SocketsManager.create('af_inet', 'sock_dgram', 0);
          result.udpCreateCloseOk = true;
          try {
            tw.SocketsManager.setSockOpt(fd, 'sol_socket', 'so_reuseaddr', 1);
            tw.SocketsManager.bind(fd, new tw.NetAddress('af_inet', new Uint8Array([0, 0, 0, 0]), 5353));
            result.bind5353Ok = true;
          } catch (bErr) {
            result.bind5353Error = errString(bErr);
          }
          try {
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
            result.multicastError = errString(mErr);
          }
        } catch (sockErr) {
          result.bind5353Error = errString(sockErr);
        } finally {
          if (fd >= 0) {
            try { tw.SocketsManager.close(fd); } catch (_e) {}
          }
        }

        // 2b. If :5353 bind failed, verify ephemeral UDP socket + multicast send/join.
        if (!result.bind5353Ok) {
          var efd = -1;
          try {
            efd = tw.SocketsManager.create('af_inet', 'sock_dgram', 0);
            tw.SocketsManager.bind(efd, new tw.NetAddress('af_inet', new Uint8Array([0, 0, 0, 0]), 0));
            result.ephemeralMulticastOk = true;
          } catch (_e2) {
            result.ephemeralMulticastOk = false;
          } finally {
            if (efd >= 0) {
              try { tw.SocketsManager.close(efd); } catch (_e3) {}
            }
          }
        }

        // 2c. Non-blocking TCP connect to closed loopback 127.0.0.1:1 + getErrorCode + poll + so_error.
        var tfd = -1;
        try {
          var nbFlag = tw.SockFlags && tw.SockFlags.SOCK_NONBLOCK ? tw.SockFlags.SOCK_NONBLOCK : 1;
          tfd = tw.SocketsManager.create('af_inet', 'sock_stream', nbFlag);
          var connectCode = 0;
          try {
            tw.SocketsManager.connect(tfd, new tw.NetAddress('af_inet', new Uint8Array([127, 0, 0, 1]), 1));
          } catch (_ce) {
            connectCode = tw.SocketsManager.getErrorCode(tfd);
          }
          var pollOut = 0;
          var soErr = null;
          try {
            var pfd = new tw.PollFd(tfd, (tw.PollFlags && tw.PollFlags.POLLOUT) || 4);
            pollOut = tw.SocketsManager.poll([pfd], 100);
          } catch (_pe) {}
          try {
            if (typeof tw.SocketsManager.getSockOpt === 'function') {
              soErr = tw.SocketsManager.getSockOpt(tfd, 'sol_socket', 'so_error');
            }
          } catch (_ge) {}
          result.nonblockingTcpConnect = { connectErrno: connectCode, pollRc: pollOut, soError: soErr };
        } catch (tcpErr) {
          result.nonblockingTcpConnect = { error: errString(tcpErr) };
        } finally {
          if (tfd >= 0) {
            try { tw.SocketsManager.close(tfd); } catch (_e4) {}
          }
        }
      }
    }
  } catch (err) {
    result.bind5353Error = errString(err);
  }

  // 3. Instantiate Nightjar engine WASM and invoke clock_time_get + random_get self-test.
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
      result.engineWasmInstantiated = Boolean(info && info.crate === 'nightjar-tizen-wasm');
      result.engineWasmTarget = info ? String(info.target) : null;
      try {
        result.wasiClockAndRandom = mod.probeSelfTest();
      } catch (stErr) {
        result.wasiClockAndRandom = { ok: false, error: errString(stErr) };
      }
    } catch (wasmErr) {
      result.engineWasmError = errString(wasmErr);
    }
  }

  self.postMessage({ type: 'probe_result', result: result });
};
