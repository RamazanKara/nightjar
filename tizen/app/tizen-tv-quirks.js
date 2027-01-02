// Central Samsung Tizen TV quirks & feature switchboard for Nightjar.
//
// EVERY open hardware assumption tracked in `PROBE-QUESTIONS.md` (Q1-Q11) lives
// behind ONE named switch below so that a physical-TV tester's probe report
// changes a single line here instead of touching multiple modules.
//
// `getAvailableApis` is adapted from Samsung Emscripten SDK 1.39.4.7
// `src/library_tizen_tv_wasm.js` (Copyright 2020 Samsung Electronics,
// MIT / UIUC-NCSA; credited in NOTICE and rust/THIRD_PARTY.md).
//
// Strictly ES2017 / Chromium M69-compatible (loaded by both page and Worker).
(function (root) {
  'use strict';

  var DEFAULT_QUIRKS = {
    // Q1: Worker bootstrap over file:// inside .wgt ('script' | 'blob').
    // Confirmed on Samsung TV emulator 6.0 (M76) & 7.0.0 (M94): plain script Worker works.
    workerBootstrap: 'script',

    // Q2: Minimum supported Tizen version for the compiled WASM binary.
    // Prebuilt stable rust-std for wasm32-wasip1 emits Chrome 74/75 opcodes
    // (sign-ext, bulk-memory, trunc_sat) and requires --compress-relocations so
    // Tizen 6.0 (M76) & 7.0 (M94) V8 instantiate it cleanly. Real Samsung TV UAs
    // omit 'Chrome/' (e.g. '76.0.3809.146/6.0 TV', '94.0.4606.31/7.0 TV').
    minTizenVersion: '6.0',
    minChromeMajor: 76,

    // Q3: Route WASI clock_time_get(i32, i64, i32) through a 56-byte pure-MVP
    // Wasm-to-Wasm thunk so zero i64 values cross the JS<->WASM boundary on
    // Chromium < 85 (confirmed ok on Samsung TV emulator 6.0 M76).
    useWasmI64ClockThunk: true,

    // Q4: EMSS packet append path ('auto' | 'worker-side-thread' | 'page-fallback').
    // Confirmed on Samsung TV emulator 6.0 & 7.0.0: plain Web Worker exposes both
    // SocketsManager (absent on page thread) and SideThreadElementaryMediaTrack.
    emssAppendPath: 'auto',

    // Q5: EMSS constructor, track-add, and sessionId overrides ('auto' detects from TV).
    // Confirmed on Samsung TV emulator 6.0 & 7.0.0: construct-with-modes, async track add,
    // hasNativeSessionId=true, availableApis[*].apiLevels=[], and trackopen fires BEFORE sourceopen.
    emssCtorMode: 'auto', // 'auto' | 'construct-with-modes' | 'legacy-single-arg'
    emssAddTrackMode: 'auto', // 'auto' | 'async' | 'sync'
    emssSendSessionId: 'auto', // 'auto' | 'always' | 'never'

    // Q6: Default delay mode ('ultra-low' = Lowest delay, 'low' = Safe delay).
    // Confirmed open+append ok on Samsung TV emulator 6.0; flip to 'low' if a physical
    // Tizen 9/10 firmware version freezes frame 1 in ultra-low mode.
    defaultLatencyMode: 'ultra-low',

    // Q7: Try binding UDP :5353 + IPv4 multicast 224.0.0.251 before falling back
    // to ephemeral-port QU=1 mDNS + /24 private-LAN scan.
    // Confirmed bind5353Ok=true & multicastJoinOk=true on Samsung TV emulator 6.0 & 7.0.0.
    mdnsBind5353: true,

    // Q8: Optional overrides from Samsung tizentvwasm.ErrorCodes numeric values
    // to negative Linux errno values (empty = use standard ErrorCodes table).
    // Confirmed on Samsung TV emulator 6.0 & 7.0.0: ErrorCodes is a WebIDL function
    // constructor with standard Linux errno values 1..133 (EAGAIN=11, ECONNREFUSED=111,
    // EINPROGRESS=115); SockFlags.SOCK_NONBLOCK=2048; poll([], 100) sleeps ~100ms & returns 0.
    socketErrorCodeOverrides: {},

    // Q9: How to read the TV's local IPv4 address for private-LAN discovery.
    // Confirmed on Samsung TV emulator 6.0 & 7.0.0: both webapis.network.getIp() and
    // tizen.systeminfo('ETHERNET_NETWORK').ipAddress return the guest IPv4.
    // 'webapis-then-systeminfo' | 'webapis-only' | 'systeminfo-only'
    localIpSource: 'webapis-then-systeminfo',

    // Q10: Always probe ElementaryMediaTrack.ValidateVideoConfig before /launch,
    // plus optional MIME overrides keyed by emss.rs MIME string.
    // Confirmed on Samsung TV emulator: Tizen 6.0 exposes Validate*Config only on
    // ElementaryMediaTrack.prototype (instance method; static probe gracefully skips),
    // while Tizen 7.0.0 exposes static ValidateVideoConfig/ValidateAudioConfig (rejecting
    // bare 'video/av1' with ConfigInvalidMimeTypeError and AV1 4K120 with ConfigInvalidFramerateError).
    validateCodecBeforeLaunch: true,
    videoCodecProfileOverrides: {},

    // Q11: Screensaver suppression API ('appcommon' | 'none').
    // Confirmed available=true & toggleOk=true on Samsung TV emulator 6.0 & 7.0.0.
    screenSaverApi: 'appcommon',
  };

  function getQuirks(overrides) {
    var base = Object.assign({}, DEFAULT_QUIRKS);
    var globalOverrides = root.__nightjarTvQuirks;
    if (globalOverrides && typeof globalOverrides === 'object') {
      Object.assign(base, globalOverrides);
    }
    if (overrides && typeof overrides === 'object') {
      Object.assign(base, overrides);
    }
    return base;
  }

  /**
   * Canonical `tizentvwasm` API & feature discovery (single shared implementation
   * for both `tizen-emss-host.js` and `tizen-wasm-runtime.js`).
   * Adapted from Samsung Electronics `library_tizen_tv_wasm.js:18-88` (MIT/NCSA).
   */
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

  root.NightjarTizenQuirks = {
    DEFAULTS: DEFAULT_QUIRKS,
    getQuirks: getQuirks,
    getAvailableApis: getAvailableApis,
  };
})(
  typeof self !== 'undefined'
    ? self
    : typeof window !== 'undefined'
      ? window
      : typeof global !== 'undefined'
        ? global
        : this,
);
