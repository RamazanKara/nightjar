// Thin JavaScript runtime bridging Nightjar's `nightjar_tizen_wasm.wasm` module
// (`wasm32-wasip1`) to Samsung Tizen TV's `tizentvwasm` WebAssembly extensions
// (`ElementaryMediaStreamSource`, `SideThreadElementaryMediaTrack`, `SocketsManager`).
//
// Classic script so it runs identically inside a Tizen `.wgt` over `file://`,
// inside a dedicated Web Worker, in headless Chromium, and in Node.js.
(function (root) {
  'use strict';

  var LATENCY_MODES = ['latency-mode-normal', 'latency-mode-low', 'latency-mode-ultra-low'];
  var LEGACY_LATENCY_MODES = ['normal', 'low-latency', 'low-latency'];
  var CHANNEL_LAYOUTS = {
    2: 'ChannelLayoutStereo',
    6: 'ChannelLayout5_1',
    8: 'ChannelLayout7_1',
  };

  // 56-byte pure WebAssembly 1.0 MVP Wasm-to-Wasm thunk for WASI
  // `clock_time_get(clock_id: i32, precision: i64, out_ptr: i32) -> i32`.
  // Calls JS import `e.c(clock_id: i32, out_ptr: i32) -> i32` so ZERO `i64`
  // values ever cross the JS<->WASM boundary on Chromium < 85 (Tizen 5.5/6.0).
  var WASI_CLOCK_I64_THUNK_BYTES = new Uint8Array([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x0e, 0x02,
      0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f,
      0x60, 0x03, 0x7f, 0x7e, 0x7f, 0x01, 0x7f,
    0x02, 0x07, 0x01, 0x01, 0x65, 0x01, 0x63, 0x00, 0x00,
    0x03, 0x02, 0x01, 0x01,
    0x07, 0x05, 0x01, 0x01, 0x63, 0x00, 0x01,
    0x0a, 0x0a, 0x01, 0x08, 0x00, 0x20, 0x00, 0x20, 0x02, 0x10, 0x00, 0x0b,
  ]);

  function getQuirks(options) {
    if (root.NightjarTizenQuirks && typeof root.NightjarTizenQuirks.getQuirks === 'function') {
      return root.NightjarTizenQuirks.getQuirks(options && options.quirks);
    }
    return {
      useWasmI64ClockThunk: true,
      emssAppendPath: 'auto',
      socketErrorCodeOverrides: {},
    };
  }

  function getAvailableApis(tw) {
    if (root.NightjarTizenQuirks && typeof root.NightjarTizenQuirks.getAvailableApis === 'function') {
      return root.NightjarTizenQuirks.getAvailableApis(tw);
    }
    if (!tw) return [];
    return Array.isArray(tw.availableApis) ? tw.availableApis : [];
  }

  // Explicit mapping from Samsung `tizentvwasm.ErrorCodes` (`library_tizen_sockfs.js:146-254`)
  // to negative Linux errno values, with Q8 quirk override support.
  var SOCKET_ERROR_TABLE = [
    ['EPERM', -1],
    ['ENOENT', -2],
    ['EINTR', -4],
    ['EIO', -5],
    ['EBADF', -9],
    ['EAGAIN', -11],
    ['EWOULDBLOCK', -11],
    ['ENOMEM', -12],
    ['EACCES', -13],
    ['EFAULT', -14],
    ['EINVAL', -22],
    ['EMFILE', -24],
    ['EPIPE', -32],
    ['ENOSYS', -38],
    ['ENOTSOCK', -88],
    ['EDESTADDRREQ', -89],
    ['EMSGSIZE', -90],
    ['EPROTOTYPE', -91],
    ['ENOPROTOOPT', -92],
    ['EPROTONOSUPPORT', -93],
    ['EOPNOTSUPP', -95],
    ['EAFNOSUPPORT', -97],
    ['EADDRINUSE', -98],
    ['EADDRNOTAVAIL', -99],
    ['ENETDOWN', -100],
    ['ENETUNREACH', -101],
    ['ECONNABORTED', -103],
    ['ECONNRESET', -104],
    ['ENOBUFS', -105],
    ['EISCONN', -106],
    ['ENOTCONN', -107],
    ['ETIMEDOUT', -110],
    ['ECONNREFUSED', -111],
    ['EHOSTDOWN', -112],
    ['EHOSTUNREACH', -113],
    ['EALREADY', -114],
    ['EINPROGRESS', -115],
  ];

  function mapSocketError(tw, sockFd, quirks) {
    try {
      var mgr = tw && tw.SocketsManager;
      var codes = (tw && tw.ErrorCodes) || {};
      var code = mgr ? (sockFd == null ? mgr.getErrorCode() : mgr.getErrorCode(sockFd)) : 0;
      var overrides = (quirks && quirks.socketErrorCodeOverrides) || {};
      if (Object.prototype.hasOwnProperty.call(overrides, code)) {
        return overrides[code];
      }
      for (var i = 0; i < SOCKET_ERROR_TABLE.length; i++) {
        var key = SOCKET_ERROR_TABLE[i][0];
        if (typeof codes[key] === 'number' && code === codes[key]) {
          return SOCKET_ERROR_TABLE[i][1];
        }
      }
      if (code > 0) {
        for (var j = 0; j < SOCKET_ERROR_TABLE.length; j++) {
          if (-code === SOCKET_ERROR_TABLE[j][1]) {
            return SOCKET_ERROR_TABLE[j][1];
          }
        }
      }
      return -22;
    } catch (_err) {
      return -9;
    }
  }

  // Classify Samsung EMSS append errors across both modern named errors (`err.name`)
  // and legacy Tizen 5.5 generic Error objects (`library_tizen_emss.js:607-627`).
  function classifyEmssAppendError(err) {
    var name = (err && err.name) || '';
    var msg = (err && err.message) || String(err || '');
    if (name === 'AppendBufferFullError' || /buffer\s*(is\s*)?full|not enough.*buffer|queue.*full/i.test(msg)) {
      return -29;
    }
    if (name === 'AppendExpectsKeyframeError' || /key\s*frame|expects.*keyframe|must be a keyframe/i.test(msg)) {
      return -30;
    }
    return -21;
  }

  function makeWasiImports(getMemory, options) {
    var decoder = new TextDecoder('utf-8');
    var onLog = (options && options.onLog) || function () {};
    var cryptoObj = (options && options.crypto) || root.crypto;
    var perf = (options && options.performance) || root.performance;

    function view() {
      return new DataView(getMemory().buffer);
    }
    function bytes() {
      return new Uint8Array(getMemory().buffer);
    }

    // Write exact 64-bit integer nanoseconds from fractional milliseconds without
    // losing low bits past Number.MAX_SAFE_INTEGER (2^53) on 2027+ Unix epochs.
    function writeMillisAsU64NsLe(outPtr, ms) {
      var secs = Math.floor(ms / 1000);
      var remNs = Math.floor((ms - secs * 1000) * 1000000);
      if (remNs < 0) remNs = 0;
      if (remNs >= 1000000000) remNs = 999999999;
      // Split secs into hi/lo 32-bit parts and multiply by 1_000_000_000 cleanly in JS doubles
      // using 16-bit chunks (each intermediate product <= 2^46 < 2^53, zero precision loss).
      var NS_PER_SEC = 1000000000;
      var secHi = Math.floor(secs / 65536);
      var secLo = secs - secHi * 65536;
      var lowProd = secLo * NS_PER_SEC + remNs;
      var carryTo16 = Math.floor(lowProd / 65536);
      var b01 = lowProd - carryTo16 * 65536; // bits 0..15
      var midSum = secHi * NS_PER_SEC + carryTo16;
      var b23 = midSum % 65536; // bits 16..31
      var hi32 = Math.floor(midSum / 65536) >>> 0; // bits 32..63
      var lo32 = ((b23 << 16) | (b01 & 0xffff)) >>> 0;
      var v = view();
      v.setUint32(outPtr, lo32, true);
      v.setUint32(outPtr + 4, hi32, true);
    }

    function writeU64Le(outPtr, value) {
      var v = view();
      var lo = value >>> 0;
      var hi = Math.floor(value / 4294967296) >>> 0;
      v.setUint32(outPtr, lo, true);
      v.setUint32(outPtr + 4, hi, true);
    }

    function clockTimeGetNoI64(clockId, outPtr) {
      var ms =
        clockId === 0
          ? Date.now()
          : perf && typeof perf.now === 'function'
            ? perf.now()
            : Date.now();
      writeMillisAsU64NsLe(outPtr, ms);
      return 0;
    }

    var quirks = getQuirks(options);
    var clockTimeGetImport = function (clockId, _precision, outPtr) {
      return clockTimeGetNoI64(clockId, outPtr);
    };
    if (quirks.useWasmI64ClockThunk !== false) {
      // Instantiate the 56-byte pure-MVP Wasm thunk synchronously so WASI
      // `clock_time_get(i32, i64, i32)` is linked Wasm->Wasm with ZERO i64 over JS.
      var shimMod = new WebAssembly.Module(WASI_CLOCK_I64_THUNK_BYTES);
      var shimInst = new WebAssembly.Instance(shimMod, { e: { c: clockTimeGetNoI64 } });
      clockTimeGetImport = shimInst.exports.c;
    }

    return {
      args_sizes_get: function (argcPtr, argvBufSizePtr) {
        var v = view();
        v.setUint32(argcPtr, 0, true);
        v.setUint32(argvBufSizePtr, 0, true);
        return 0;
      },
      args_get: function () {
        return 0;
      },
      environ_sizes_get: function (countPtr, bufSizePtr) {
        var v = view();
        v.setUint32(countPtr, 0, true);
        v.setUint32(bufSizePtr, 0, true);
        return 0;
      },
      environ_get: function () {
        return 0;
      },
      clock_time_get: clockTimeGetImport,
      clock_res_get: function (_clockId, outPtr) {
        writeU64Le(outPtr, 1000);
        return 0;
      },
      random_get: function (bufPtr, bufLen) {
        // Security invariant: NEVER fall back to Math.random() for cryptographic keys,
        // nonces, or pairing salts. Fail closed with WASI ENOSYS (52) if CSPRNG is absent.
        if (!cryptoObj || typeof cryptoObj.getRandomValues !== 'function') {
          return 52;
        }
        try {
          var mem = bytes();
          var tmp = new Uint8Array(bufLen);
          for (var off = 0; off < bufLen; off += 65536) {
            cryptoObj.getRandomValues(tmp.subarray(off, Math.min(bufLen, off + 65536)));
          }
          mem.set(tmp, bufPtr);
          return 0;
        } catch (_err) {
          return 29; // WASI EIO
        }
      },
      fd_write: function (fd, iovsPtr, iovsLen, nwrittenPtr) {
        var v = view();
        var mem = bytes();
        var total = 0;
        var text = '';
        for (var i = 0; i < iovsLen; i++) {
          var ptr = v.getUint32(iovsPtr + i * 8, true);
          var len = v.getUint32(iovsPtr + i * 8 + 4, true);
          total += len;
          if (fd === 1 || fd === 2) {
            text += decoder.decode(mem.subarray(ptr, ptr + len));
          }
        }
        if (text) onLog(fd === 2 ? 'stderr' : 'stdout', text);
        v.setUint32(nwrittenPtr, total, true);
        return 0;
      },
      fd_close: function () {
        return 0;
      },
      fd_seek: function () {
        return 70;
      },
      fd_read: function () {
        return 8;
      },
      fd_fdstat_get: function (_fd, statPtr) {
        var mem = bytes();
        mem.fill(0, statPtr, statPtr + 24);
        return 0;
      },
      fd_prestat_get: function () {
        return 8;
      },
      fd_prestat_dir_name: function () {
        return 8;
      },
      poll_oneoff: function () {
        return 0;
      },
      sched_yield: function () {
        return 0;
      },
      proc_exit: function (code) {
        throw new Error('WASM proc_exit(' + code + ')');
      },
    };
  }

  function makeTizenImports(getMemory, options) {
    var decoder = new TextDecoder('utf-8');
    var tw = (options && options.tizentvwasm) || root.tizentvwasm;
    var urlApi = (options && options.URL) || root.URL;
    var videoEl = (options && options.videoElement) || null;
    var perf = (options && options.performance) || root.performance;
    var isWorker = Boolean(options && options.isWorker);
    var quirks = getQuirks(options);
    var onEvent = (options && options.onEvent) || function () {};
    var getEmssHandles = (options && options.getEmssHandles) || null;
    var onEmssControl = (options && options.onEmssControl) || null;
    var onEmssFallbackAppend = (options && options.onEmssFallbackAppend) || null;

    var activeSource = null;
    var activeObjectUrl = null;
    var activeAudioTrack = null;
    var activeTracks = new Map();
    var sockets = new Map();
    var nextSockId = 1;

    function createDirectEmssSource(latencyIndex) {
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
      if (mode === 2 && features.indexOf('ultra-low-latency') === -1) mode = 1;
      if (features.indexOf('construct-with-modes') !== -1) {
        return new tw.ElementaryMediaStreamSource(
          LATENCY_MODES[mode] || 'latency-mode-low',
          'rendering-mode-media-element',
        );
      }
      return new tw.ElementaryMediaStreamSource(LEGACY_LATENCY_MODES[mode] || 'low-latency');
    }

    function memU8() {
      return new Uint8Array(getMemory().buffer);
    }

    function readStr(ptr, len) {
      return decoder.decode(memU8().subarray(ptr, ptr + len));
    }

    function readNetAddress(family, addrPtr, addrLen, port) {
      var addrCopy = new Uint8Array(memU8().slice(addrPtr, addrPtr + addrLen));
      var familyName = family === 6 ? 'af_inet6' : 'af_inet';
      return new tw.NetAddress(familyName, addrCopy, port);
    }

    return {
      clock_monotonic_us: function () {
        var ms = perf && typeof perf.now === 'function' ? perf.now() : Date.now();
        return Math.round(ms * 1000);
      },
      clock_unix_secs: function () {
        return Math.floor(Date.now() / 1000);
      },
      thread_is_worker: function () {
        return isWorker ? 1 : 0;
      },
      thread_post_event: function (kindPtr, kindLen, payloadPtr, payloadLen) {
        onEvent(readStr(kindPtr, kindLen), readStr(payloadPtr, payloadLen));
      },

      sock_create: function (family, kind, nonblocking) {
        if (!tw || !tw.SocketsManager) return -38;
        try {
          var fam = family === 6 ? 'af_inet6' : 'af_inet';
          var typ = kind === 2 ? 'sock_dgram' : 'sock_stream';
          var flags = 0;
          if (nonblocking && tw.SockFlags && tw.SockFlags.SOCK_NONBLOCK) {
            flags |= tw.SockFlags.SOCK_NONBLOCK;
          }
          var sockFd = tw.SocketsManager.create(fam, typ, flags);
          var id = nextSockId++;
          sockets.set(id, sockFd);
          return id;
        } catch (_err) {
          return mapSocketError(tw, null, quirks);
        }
      },
      sock_connect: function (handle, family, addrPtr, addrLen, port) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          tw.SocketsManager.connect(sockFd, readNetAddress(family, addrPtr, addrLen, port));
          return 0;
        } catch (_err) {
          return mapSocketError(tw, sockFd, quirks);
        }
      },
      sock_bind: function (handle, family, addrPtr, addrLen, port) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          tw.SocketsManager.bind(sockFd, readNetAddress(family, addrPtr, addrLen, port));
          return 0;
        } catch (_err) {
          return mapSocketError(tw, sockFd, quirks);
        }
      },
      sock_send: function (handle, ptr, len) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          var copy = new Uint8Array(memU8().slice(ptr, ptr + len));
          return tw.SocketsManager.send(sockFd, copy, 0);
        } catch (_err) {
          return mapSocketError(tw, sockFd, quirks);
        }
      },
      sock_send_to: function (handle, ptr, len, family, addrPtr, addrLen, port) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          var copy = new Uint8Array(memU8().slice(ptr, ptr + len));
          return tw.SocketsManager.sendTo(
            sockFd,
            copy,
            0,
            readNetAddress(family, addrPtr, addrLen, port),
          );
        } catch (_err) {
          return mapSocketError(tw, sockFd, quirks);
        }
      },
      sock_recv: function (handle, ptr, len) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          var tmp = new Uint8Array(len);
          var n = tw.SocketsManager.recv(sockFd, tmp, 0);
          if (n > 0) memU8().set(tmp.subarray(0, n), ptr);
          return n;
        } catch (_err) {
          return mapSocketError(tw, sockFd, quirks);
        }
      },
      sock_recv_from: function (handle, ptr, len, peerOutPtr) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          var tmp = new Uint8Array(len);
          var res = tw.SocketsManager.recvFrom(sockFd, tmp, 0);
          var n = res && typeof res.bytesRead === 'number' ? res.bytesRead : 0;
          if (n > 0) memU8().set(tmp.subarray(0, n), ptr);
          if (res && res.peerAddress && peerOutPtr) {
            var out = memU8();
            var isV6 = res.peerAddress.family === 'af_inet6';
            out[peerOutPtr] = isV6 ? 6 : 4;
            out[peerOutPtr + 1] = (res.peerAddress.port >> 8) & 0xff;
            out[peerOutPtr + 2] = res.peerAddress.port & 0xff;
            out.set(res.peerAddress.bytes.subarray(0, isV6 ? 16 : 4), peerOutPtr + 3);
          }
          return n;
        } catch (_err) {
          return mapSocketError(tw, sockFd, quirks);
        }
      },
      sock_poll_readable: function (handle, timeoutMs) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          var pollFlags = tw.PollFlags || { POLLIN: 1 };
          var pfd = new tw.PollFd(sockFd, pollFlags.POLLIN);
          var rc = tw.SocketsManager.poll([pfd], timeoutMs);
          if (rc <= 0) return 0;
          return pfd.revents & pollFlags.POLLIN ? 1 : 0;
        } catch (_err) {
          return mapSocketError(tw, sockFd, quirks);
        }
      },
      sock_poll_many: function (handlesPtr, eventsPtr, reventsPtr, count, timeoutMs) {
        if (!tw || !tw.SocketsManager || count === 0) return 0;
        try {
          var dv = new DataView(getMemory().buffer);
          var pf = tw.PollFlags || { POLLIN: 1, POLLOUT: 4, POLLERR: 8, POLLHUP: 16 };
          var pollFds = [];
          for (var i = 0; i < count; i++) {
            var h = dv.getInt32(handlesPtr + i * 4, true);
            var ev = dv.getUint16(eventsPtr + i * 2, true);
            var sockFd = sockets.get(h);
            var nativeEv = 0;
            if (ev & 1) nativeEv |= pf.POLLIN || 1;
            if (ev & 4) nativeEv |= pf.POLLOUT || 4;
            pollFds.push(new tw.PollFd(sockFd != null ? sockFd : -1, nativeEv));
          }
          var rc = tw.SocketsManager.poll(pollFds, timeoutMs);
          dv = new DataView(getMemory().buffer);
          for (var j = 0; j < count; j++) {
            var rev = pollFds[j].revents || 0;
            var mapped = 0;
            if (rev & (pf.POLLIN || 1)) mapped |= 1;
            if (rev & (pf.POLLOUT || 4)) mapped |= 4;
            if (rev & (pf.POLLERR || 8)) mapped |= 8;
            if (rev & (pf.POLLHUP || 16)) mapped |= 16;
            dv.setUint16(reventsPtr + j * 2, mapped, true);
          }
          return rc;
        } catch (_err) {
          return mapSocketError(tw, null);
        }
      },
      sock_set_recv_buffer: function (handle, byteCount) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          tw.SocketsManager.setSockOpt(sockFd, 'sol_socket', 'so_rcvbuf', byteCount);
          return 0;
        } catch (_err) {
          return 0;
        }
      },
      sock_set_reuse_addr: function (handle) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          tw.SocketsManager.setSockOpt(sockFd, 'sol_socket', 'so_reuseaddr', 1);
          return 0;
        } catch (_err) {
          return mapSocketError(tw, sockFd);
        }
      },
      sock_join_multicast_v4: function (handle, groupPtr, ifacePtr) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          var mem = memU8();
          var group = new Uint8Array(mem.slice(groupPtr, groupPtr + 4));
          var iface = new Uint8Array(mem.slice(ifacePtr, ifacePtr + 4));
          var mreq =
            tw.IpMreq && tw.InetAddress
              ? new tw.IpMreq(new tw.InetAddress(group), new tw.InetAddress(iface))
              : { multiaddr: group, interface: iface };
          tw.SocketsManager.setSockOpt(sockFd, 'ipproto_ip', 'ip_add_membership', mreq);
          try {
            tw.SocketsManager.setSockOpt(sockFd, 'ipproto_ip', 'ip_multicast_ttl', 1);
          } catch (_ignore) {}
          return 0;
        } catch (_err) {
          return -95;
        }
      },
      sock_get_error: function (handle) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return -9;
        try {
          if (typeof tw.SocketsManager.getSockOpt === 'function') {
            var val = tw.SocketsManager.getSockOpt(sockFd, 'sol_socket', 'so_error');
            return typeof val === 'number' ? val : 0;
          }
          return 0;
        } catch (_err) {
          return mapSocketError(tw, sockFd);
        }
      },
      sock_close: function (handle) {
        var sockFd = sockets.get(handle);
        if (sockFd == null) return 0;
        sockets.delete(handle);
        try {
          tw.SocketsManager.close(sockFd);
          return 0;
        } catch (_err) {
          return mapSocketError(tw, sockFd);
        }
      },

      emss_open_video: function (
        mimePtr,
        mimeLen,
        width,
        height,
        fpsNum,
        fpsDen,
        latencyMode,
        audioChannels,
        audioSampleRate,
      ) {
        // Real-TV Worker path: page thread owns ElementaryMediaStreamSource + <video>
        // and hands numeric trackId/sessionId handles into this Worker.
        var preopened = getEmssHandles ? getEmssHandles() : null;
        if (preopened && typeof preopened.videoTrackId === 'number' && preopened.videoTrackId >= 0) {
          activeTracks.clear();
          activeTracks.set(preopened.videoTrackId, {
            trackId: preopened.videoTrackId,
            get sessionId() {
              var cur = getEmssHandles ? getEmssHandles() : preopened;
              return cur && typeof cur.videoSessionId === 'number' ? cur.videoSessionId : -1;
            },
          });
          activeAudioTrack =
            typeof preopened.audioTrackId === 'number' && preopened.audioTrackId >= 0
              ? {
                  trackId: preopened.audioTrackId,
                  get sessionId() {
                    var cur = getEmssHandles ? getEmssHandles() : preopened;
                    return cur && typeof cur.audioSessionId === 'number' ? cur.audioSessionId : -1;
                  },
                }
              : null;
          return preopened.videoTrackId;
        }
        if (!tw || !tw.ElementaryMediaStreamSource) return -1;
        try {
          if (activeSource) {
            try {
              activeSource.close();
              if (typeof activeSource.destroy === 'function') activeSource.destroy();
            } catch (_ignore) {}
            activeSource = null;
          }
          activeTracks.clear();

          var source = createDirectEmssSource(latencyMode);
          if (!source) return -1;

          if (videoEl && urlApi && typeof urlApi.createObjectURL === 'function') {
            if (activeObjectUrl && typeof urlApi.revokeObjectURL === 'function') {
              urlApi.revokeObjectURL(activeObjectUrl);
            }
            activeObjectUrl = urlApi.createObjectURL(source);
            videoEl.src = activeObjectUrl;
          }

          activeAudioTrack = null;
          if (audioChannels > 0 && CHANNEL_LAYOUTS[audioChannels]) {
            activeAudioTrack = source.addAudioTrack({
              mimeType: 'audio/webm; codecs="pcm"',
              extradata: new Uint8Array(0),
              decodingMode: 'hardware',
              sampleFormat: 'SampleFormatS16',
              channelLayout: CHANNEL_LAYOUTS[audioChannels],
              samplesPerSecond: audioSampleRate || 48000,
            });
          }

          var mimeType = readStr(mimePtr, mimeLen);
          var track = source.addVideoTrack({
            mimeType: mimeType,
            extradata: new Uint8Array(0),
            decodingMode: 'hardware',
            width: width,
            height: height,
            framerateNum: fpsNum,
            framerateDen: fpsDen,
          });
          if (!track || typeof track.trackId !== 'number') {
            return -2;
          }

          source.open();
          if (videoEl && typeof videoEl.play === 'function') {
            var playRes = videoEl.play();
            if (playRes && typeof playRes.catch === 'function') playRes.catch(function () {});
          }

          activeSource = source;
          activeTracks.set(track.trackId, track);
          return track.trackId;
        } catch (_err) {
          return -2;
        }
      },

      emss_append_video_packet: function (
        trackHandle,
        ptsSec,
        dtsSec,
        durationSec,
        isKeyframe,
        width,
        height,
        fpsNum,
        fpsDen,
        sessionId,
        dataPtr,
        dataLen,
      ) {
        try {
          // Copy into an unshared Uint8Array: Samsung's EMSS rejects SharedArrayBuffer views
          // (`library_tizen_emss.js:542`).
          var payload = new Uint8Array(memU8().slice(dataPtr, dataPtr + dataLen));
          var packet = {
            pts: ptsSec,
            dts: dtsSec,
            duration: durationSec,
            isKeyFrame: Boolean(isKeyframe),
            isEncrypted: false,
            width: width,
            height: height,
            framerateNum: fpsNum,
            framerateDen: fpsDen,
          };
          if (sessionId >= 0) {
            packet.sessionId = sessionId;
          }
          var allowSide = quirks.emssAppendPath !== 'page-fallback';
          if (
            allowSide &&
            tw &&
            tw.SideThreadElementaryMediaTrack &&
            typeof tw.SideThreadElementaryMediaTrack.appendPacketSync === 'function'
          ) {
            tw.SideThreadElementaryMediaTrack.appendPacketSync(trackHandle, packet, payload);
            return 0;
          }
          if (onEmssFallbackAppend) {
            onEmssFallbackAppend('video', packet, payload);
            return 0;
          }
          return -1;
        } catch (err) {
          return classifyEmssAppendError(err);
        }
      },

      emss_append_audio_packet: function (ptsSec, durationSec, dataPtr, dataLen) {
        if (!activeAudioTrack) return -1;
        try {
          var payload = new Uint8Array(memU8().slice(dataPtr, dataPtr + dataLen));
          var sid = typeof activeAudioTrack.sessionId === 'number' ? activeAudioTrack.sessionId : -1;
          var packet = {
            pts: ptsSec,
            dts: ptsSec,
            duration: durationSec,
            isKeyFrame: true,
            isEncrypted: false,
          };
          if (sid >= 0) {
            packet.sessionId = sid;
          }
          var allowSide = quirks.emssAppendPath !== 'page-fallback';
          if (
            allowSide &&
            tw &&
            tw.SideThreadElementaryMediaTrack &&
            typeof tw.SideThreadElementaryMediaTrack.appendPacketSync === 'function'
          ) {
            tw.SideThreadElementaryMediaTrack.appendPacketSync(
              activeAudioTrack.trackId,
              packet,
              payload,
            );
            return 0;
          }
          if (onEmssFallbackAppend) {
            onEmssFallbackAppend('audio', packet, payload);
            return 0;
          }
          return -1;
        } catch (err) {
          return classifyEmssAppendError(err);
        }
      },

      emss_flush: function () {
        if (onEmssControl) {
          onEmssControl('flush');
          return 0;
        }
        if (activeSource && typeof activeSource.flush === 'function') {
          try {
            activeSource.flush();
          } catch (_ignore) {}
        }
        return 0;
      },

      emss_video_session_id: function (trackHandle) {
        var track = activeTracks.get(trackHandle);
        if (track && typeof track.sessionId === 'number') return track.sessionId;
        return -1;
      },

      emss_close: function () {
        if (onEmssControl) {
          onEmssControl('close');
        }
        if (activeSource) {
          try {
            activeSource.close();
            if (typeof activeSource.destroy === 'function') activeSource.destroy();
          } catch (_ignore) {}
          activeSource = null;
        }
        activeAudioTrack = null;
        if (activeObjectUrl && urlApi && typeof urlApi.revokeObjectURL === 'function') {
          try {
            urlApi.revokeObjectURL(activeObjectUrl);
          } catch (_ignore) {}
          activeObjectUrl = null;
        }
        activeTracks.clear();
        return 0;
      },
    };
  }

  async function instantiate(wasmBytes, options) {
    var instance = null;
    function getMemory() {
      return instance.exports.memory;
    }
    var imports = {
      wasi_snapshot_preview1: makeWasiImports(getMemory, options),
      tizen: makeTizenImports(getMemory, options),
    };
    var result = await WebAssembly.instantiate(wasmBytes, imports);
    instance = result.instance || result;
    var exp = instance.exports;
    if (typeof exp._initialize === 'function') {
      exp._initialize();
    }

    var decoder = new TextDecoder('utf-8');
    var encoder = new TextEncoder();

    function readStringExport(fn, cap) {
      var size = cap || 4096;
      var ptr = exp.nj_alloc(size);
      try {
        var n = fn(ptr, size);
        return decoder.decode(new Uint8Array(exp.memory.buffer, ptr, n));
      } finally {
        exp.nj_dealloc(ptr, size);
      }
    }

    function callJsonExport(fn, reqObj, outCap) {
      var outSize = outCap || 65536;
      var reqBytes = encoder.encode(JSON.stringify(reqObj));
      var reqPtr = exp.nj_alloc(reqBytes.length);
      var outPtr = exp.nj_alloc(outSize);
      try {
        new Uint8Array(exp.memory.buffer, reqPtr, reqBytes.length).set(reqBytes);
        var rc = fn(reqPtr, reqBytes.length, outPtr, outSize);
        if (rc < 0) {
          throw new Error(lastError() || 'WASM JSON call failed (' + rc + ')');
        }
        return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, rc)));
      } finally {
        exp.nj_dealloc(reqPtr, reqBytes.length);
        exp.nj_dealloc(outPtr, outSize);
      }
    }

    function lastError() {
      return readStringExport(exp.nj_last_error, 2048);
    }

    return {
      exports: exp,
      engineInfo: function () {
        return JSON.parse(readStringExport(exp.nj_engine_info_json, 2048));
      },
      selectVideoMime: function (videoFormat, width, height, fps) {
        if (typeof exp.nj_select_video_mime !== 'function') {
          throw new Error('nj_select_video_mime export missing');
        }
        var outSize = 256;
        var outPtr = exp.nj_alloc(outSize);
        try {
          var rc = exp.nj_select_video_mime(videoFormat, width, height, fps, outPtr, outSize);
          if (rc < 0) throw new Error(lastError() || 'nj_select_video_mime failed (' + rc + ')');
          return decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, rc));
        } finally {
          exp.nj_dealloc(outPtr, outSize);
        }
      },
      probeSelfTest: function () {
        if (typeof exp.nj_probe_self_test !== 'function') {
          return { ok: false, error: 'nj_probe_self_test missing' };
        }
        var outSize = 1024;
        var outPtr = exp.nj_alloc(outSize);
        try {
          var rc = exp.nj_probe_self_test(outPtr, outSize);
          if (rc < 0) throw new Error(lastError() || 'nj_probe_self_test failed (' + rc + ')');
          return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, rc)));
        } finally {
          exp.nj_dealloc(outPtr, outSize);
        }
      },
      lastError: lastError,
      generateIdentity: function () {
        var outSize = 16384;
        var outPtr = exp.nj_alloc(outSize);
        try {
          var rc = exp.nj_identity_generate(outPtr, outSize);
          if (rc < 0) {
            throw new Error(lastError() || 'nj_identity_generate failed (' + rc + ')');
          }
          return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, rc)));
        } finally {
          exp.nj_dealloc(outPtr, outSize);
        }
      },
      pairHost: function (req) {
        return callJsonExport(exp.nj_host_pair, req, 32768);
      },
      connectHost: function (req) {
        return callJsonExport(exp.nj_host_connect, req, 65536);
      },
      fetchAppAsset: function (req) {
        var outSize = 512 * 1024;
        var reqBytes = encoder.encode(JSON.stringify(req));
        var reqPtr = exp.nj_alloc(reqBytes.length);
        var outPtr = exp.nj_alloc(outSize);
        try {
          new Uint8Array(exp.memory.buffer, reqPtr, reqBytes.length).set(reqBytes);
          var rc = exp.nj_host_app_asset(reqPtr, reqBytes.length, outPtr, outSize);
          if (rc < 0) {
            throw new Error(lastError() || 'nj_host_app_asset failed (' + rc + ')');
          }
          return new Uint8Array(exp.memory.buffer.slice(outPtr, outPtr + rc));
        } finally {
          exp.nj_dealloc(reqPtr, reqBytes.length);
          exp.nj_dealloc(outPtr, outSize);
        }
      },
      cancelGame: function (req) {
        return callJsonExport(exp.nj_host_cancel, req, 4096);
      },
      startDiscovery: function (cfg) {
        var reqBytes = encoder.encode(JSON.stringify(cfg || {}));
        var ptr = exp.nj_alloc(reqBytes.length);
        try {
          new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
          var rc = exp.nj_discover_start(ptr, reqBytes.length);
          if (rc !== 0) throw new Error(lastError() || 'nj_discover_start failed (' + rc + ')');
        } finally {
          exp.nj_dealloc(ptr, reqBytes.length);
        }
      },
      stepDiscovery: function (nowMs) {
        var outSize = 32768;
        var outPtr = exp.nj_alloc(outSize);
        try {
          var rc = exp.nj_discover_step(Math.max(0, Math.round(nowMs || 0)), outPtr, outSize);
          if (rc < 0) throw new Error(lastError() || 'nj_discover_step failed (' + rc + ')');
          return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, rc)));
        } finally {
          exp.nj_dealloc(outPtr, outSize);
        }
      },
      stopDiscovery: function () {
        if (typeof exp.nj_discover_stop === 'function') exp.nj_discover_stop();
      },
      openVideo: function (opts) {
        var rc = exp.nj_video_open(
          opts.videoFormat,
          opts.width,
          opts.height,
          opts.fps,
          opts.packetSize || 1024,
          opts.latencyMode != null ? opts.latencyMode : 2,
        );
        if (rc !== 0) {
          throw new Error(lastError() || 'nj_video_open failed (' + rc + ')');
        }
      },
      pushVideoDatagram: function (datagramBytes, nowUs) {
        var ptr = exp.nj_alloc(datagramBytes.length);
        try {
          new Uint8Array(exp.memory.buffer, ptr, datagramBytes.length).set(datagramBytes);
          var rc = exp.nj_video_push_datagram(ptr, datagramBytes.length, Number(nowUs || 0));
          if (rc !== 0) {
            throw new Error(lastError() || 'nj_video_push_datagram failed (' + rc + ')');
          }
        } finally {
          exp.nj_dealloc(ptr, datagramBytes.length);
        }
      },
      expireVideoReorder: function (nowUs) {
        exp.nj_video_expire_reorder(Number(nowUs || 0));
      },
      videoStats: function () {
        var text = readStringExport(exp.nj_video_stats_json, 4096);
        return text ? JSON.parse(text) : null;
      },
      closeVideo: function () {
        var rc = exp.nj_video_close();
        if (rc !== 0) {
          throw new Error(lastError() || 'nj_video_close failed (' + rc + ')');
        }
      },
      startStream: function (cfg, nowUs) {
        var reqBytes = encoder.encode(JSON.stringify(cfg));
        var ptr = exp.nj_alloc(reqBytes.length);
        try {
          new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
          var rc = exp.nj_stream_start(ptr, reqBytes.length, Number(nowUs || 0));
          if (rc !== 0) {
            throw new Error(lastError() || 'nj_stream_start failed (' + rc + ')');
          }
        } finally {
          exp.nj_dealloc(ptr, reqBytes.length);
        }
      },
      tickStream: function (nowUs) {
        return exp.nj_stream_tick(Number(nowUs || 0));
      },
      pauseStream: function () {
        var rc = exp.nj_stream_pause();
        if (rc !== 0) throw new Error(lastError() || 'nj_stream_pause failed (' + rc + ')');
      },
      resumeStream: function (nowUs) {
        var ts = nowUs != null ? Number(nowUs) : Math.round(Date.now() * 1000);
        var rc = exp.nj_stream_resume(ts);
        if (rc !== 0) throw new Error(lastError() || 'nj_stream_resume failed (' + rc + ')');
      },
      requestIdr: function () {
        return exp.nj_stream_request_idr();
      },
      stopStream: function () {
        return exp.nj_stream_stop();
      },
      streamStats: function () {
        var text = readStringExport(exp.nj_stream_stats_json, 8192);
        return text ? JSON.parse(text) : null;
      },
      drainStreamEvents: function () {
        var text = readStringExport(exp.nj_stream_drain_events, 16384);
        return text ? JSON.parse(text) : [];
      },
      sendGamepad: function (pad) {
        return exp.nj_stream_send_gamepad(
          pad.number || 0,
          pad.activeMask != null ? pad.activeMask : 1,
          pad.buttons || 0,
          pad.leftTrigger || 0,
          pad.rightTrigger || 0,
          pad.leftX || 0,
          pad.leftY || 0,
          pad.rightX || 0,
          pad.rightY || 0,
        );
      },
      sendKey: function (vk, down, mods) {
        return exp.nj_stream_send_key(vk, down ? 1 : 0, mods || 0);
      },
      sendMouseMove: function (dx, dy) {
        return exp.nj_stream_send_mouse_move(dx | 0, dy | 0);
      },
      sendMouseButton: function (button, down) {
        return exp.nj_stream_send_mouse_button(button | 0, down ? 1 : 0);
      },
      openAudioBench: function (channels, durationMs) {
        var rc = exp.nj_audio_open(channels, durationMs || 5);
        if (rc !== 0) throw new Error(lastError() || 'nj_audio_open failed (' + rc + ')');
      },
      decodeAudioOpus: function (bytes, ptsSec, durationSec) {
        if (!bytes || bytes.length === 0) {
          return exp.nj_audio_decode_opus(0, 0, ptsSec || 0, durationSec || 0.005);
        }
        var ptr = exp.nj_alloc(bytes.length);
        try {
          new Uint8Array(exp.memory.buffer, ptr, bytes.length).set(bytes);
          return exp.nj_audio_decode_opus(ptr, bytes.length, ptsSec || 0, durationSec || 0.005);
        } finally {
          exp.nj_dealloc(ptr, bytes.length);
        }
      },
      makeBenchOpusPacket: function (channels, frameSamples) {
        var outSize = 1500;
        var ptr = exp.nj_alloc(outSize);
        try {
          var rc = exp.nj_bench_make_opus_packet(channels, frameSamples, ptr, outSize);
          if (rc < 0) throw new Error(lastError() || 'nj_bench_make_opus_packet failed');
          return new Uint8Array(exp.memory.buffer.slice(ptr, ptr + rc));
        } finally {
          exp.nj_dealloc(ptr, outSize);
        }
      },
    };
  }

  root.NightjarTizenWasm = {
    instantiate: instantiate,
    getAvailableApis: getAvailableApis,
    mapSocketError: mapSocketError,
    LATENCY_MODES: LATENCY_MODES,
  };
})(typeof self !== 'undefined' ? self : (typeof window !== 'undefined' ? window : (typeof global !== 'undefined' ? global : this)));
