// Samsung Tizen TV runtime bridge for Nightjar.
// Classic script so it runs cleanly over `file://` inside a `.wgt` widget as well
// as in Chromium tests without a bundler or CORS module restrictions.
// Strictly ES2017 / Chromium M69-compatible.
(function (root) {
  'use strict';

  var HOST_STORAGE_KEY = 'nightjar.tizen.host';
  var DEFAULT_HTTP_PORT = 47989;
  var TIZEN_BACK_KEY_CODE = 10009;
  var WEBOS_BACK_KEY_CODE = 461;

  var REMOTE_KEYS = [
    '0',
    '1',
    '2',
    '3',
    '4',
    '5',
    '6',
    '7',
    '8',
    '9',
    'ColorF0Red',
    'ColorF1Green',
    'ColorF2Yellow',
    'ColorF3Blue',
    'MediaPlayPause',
    'MediaPlay',
    'MediaPause',
    'MediaStop',
    'MediaRewind',
    'MediaFastForward',
  ];

  function getQuirks() {
    if (root.NightjarTizenQuirks && typeof root.NightjarTizenQuirks.getQuirks === 'function') {
      return root.NightjarTizenQuirks.getQuirks();
    }
    return {
      minTizenVersion: '6.0',
      minChromeMajor: 76,
      localIpSource: 'webapis-then-systeminfo',
      screenSaverApi: 'appcommon',
    };
  }

  function isValidIpv4(ip) {
    if (typeof ip !== 'string') return false;
    var parts = ip.trim().split('.');
    if (parts.length !== 4) return false;
    for (var i = 0; i < 4; i++) {
      if (!/^\d{1,3}$/.test(parts[i])) return false;
      var n = Number(parts[i]);
      if (n < 0 || n > 255) return false;
    }
    return ip.trim() !== '0.0.0.0' && ip.trim() !== '255.255.255.255';
  }

  var cachedSystemInfoIp = null;
  function refreshSystemInfoIp(tizenApi) {
    var api = tizenApi || root.tizen;
    if (!api || !api.systeminfo || typeof api.systeminfo.getPropertyValue !== 'function') {
      return;
    }
    var props = ['ETHERNET_NETWORK', 'WIFI_NETWORK'];
    for (var i = 0; i < props.length; i++) {
      try {
        api.systeminfo.getPropertyValue(
          props[i],
          function (info) {
            if (info && isValidIpv4(info.ipAddress)) {
              cachedSystemInfoIp = info.ipAddress.trim();
            }
          },
          function () {},
        );
      } catch (_err) {}
    }
  }

  /**
   * Read the TV's own IPv4 address from Samsung's Product API (`webapis.network.getIp()`),
   * falling back to `tizen.systeminfo` (`ETHERNET_NETWORK` / `WIFI_NETWORK`) per Q9.
   */
  function getLocalIp(webapisObj, tizenApi) {
    var quirks = getQuirks();
    var source = quirks.localIpSource || 'webapis-then-systeminfo';
    if (source !== 'systeminfo-only') {
      var api = webapisObj || root.webapis;
      try {
        if (api && api.network && typeof api.network.getIp === 'function') {
          var ip = api.network.getIp();
          if (isValidIpv4(ip)) return ip.trim();
        }
      } catch (_err) {}
    }
    if (source !== 'webapis-only') {
      refreshSystemInfoIp(tizenApi);
      if (isValidIpv4(cachedSystemInfoIp)) return cachedSystemInfoIp;
    }
    return null;
  }

  /**
   * Async local-IP resolver (Q9): checks `webapis.network.getIp()` synchronously first,
   * then awaits `tizen.systeminfo.getPropertyValue('ETHERNET_NETWORK' / 'WIFI_NETWORK')`
   * with a bounded timeout so first-boot `/24` discovery never skips when `webapis.network`
   * is absent.
   */
  function getLocalIpAsync(webapisObj, tizenApi, timeoutMs) {
    var quirks = getQuirks();
    var source = quirks.localIpSource || 'webapis-then-systeminfo';
    if (source !== 'systeminfo-only') {
      var api = webapisObj || root.webapis;
      try {
        if (api && api.network && typeof api.network.getIp === 'function') {
          var ip = api.network.getIp();
          if (isValidIpv4(ip)) return Promise.resolve(ip.trim());
        }
      } catch (_err) {}
    }
    if (source === 'webapis-only') {
      return Promise.resolve(null);
    }
    if (isValidIpv4(cachedSystemInfoIp)) {
      return Promise.resolve(cachedSystemInfoIp);
    }
    var tapi = tizenApi || root.tizen;
    if (!tapi || !tapi.systeminfo || typeof tapi.systeminfo.getPropertyValue !== 'function') {
      return Promise.resolve(null);
    }
    var limit = timeoutMs != null ? timeoutMs : 500;
    return new Promise(function (resolve) {
      var props = ['ETHERNET_NETWORK', 'WIFI_NETWORK'];
      var remaining = props.length;
      var settled = false;
      function done(val) {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(val);
      }
      var timer = setTimeout(function () {
        done(isValidIpv4(cachedSystemInfoIp) ? cachedSystemInfoIp : null);
      }, limit);
      for (var i = 0; i < props.length; i++) {
        try {
          tapi.systeminfo.getPropertyValue(
            props[i],
            function (info) {
              if (info && isValidIpv4(info.ipAddress)) {
                cachedSystemInfoIp = info.ipAddress.trim();
                done(cachedSystemInfoIp);
                return;
              }
              remaining -= 1;
              if (remaining <= 0) done(isValidIpv4(cachedSystemInfoIp) ? cachedSystemInfoIp : null);
            },
            function () {
              remaining -= 1;
              if (remaining <= 0) done(isValidIpv4(cachedSystemInfoIp) ? cachedSystemInfoIp : null);
            },
          );
        } catch (_err) {
          remaining -= 1;
          if (remaining <= 0) done(isValidIpv4(cachedSystemInfoIp) ? cachedSystemInfoIp : null);
        }
      }
    });
  }

  /** Returns the `/24` prefix (e.g. `203.0.113.`) for pre-filling the manual PC address box. */
  function subnetPrefixFromIp(ip) {
    if (!isValidIpv4(ip)) return '';
    var parts = ip.trim().split('.');
    return parts[0] + '.' + parts[1] + '.' + parts[2] + '.';
  }

  /**
   * Parse and validate a user-entered host address (`203.0.113.10`, `203.0.113.10:47989`,
   * `[fd00::10]:47989`, `gaming-pc.local`). Returns `{ host, port }` or null when invalid.
   */
  function parseHostInput(raw, defaultPort) {
    if (typeof raw !== 'string') return null;
    var text = raw.trim();
    if (!text) return null;
    if (/[\s/?#@\\]/.test(text) || text.indexOf('://') !== -1) return null;

    var host = '';
    var portStr = '';
    if (text.charAt(0) === '[') {
      var close = text.indexOf(']');
      if (close === -1) return null;
      host = text.slice(0, close + 1);
      var inner = text.slice(1, close);
      if (!inner || !/^[0-9a-fA-F:]+$/.test(inner)) return null;
      var rest = text.slice(close + 1);
      if (rest) {
        if (rest.charAt(0) !== ':') return null;
        portStr = rest.slice(1);
      }
    } else {
      var colon = text.lastIndexOf(':');
      if (colon !== -1 && text.indexOf(':') === colon) {
        host = text.slice(0, colon);
        portStr = text.slice(colon + 1);
      } else {
        host = text;
      }
      if (!host || !/^[A-Za-z0-9.-]+$/.test(host)) return null;
      if (host.charAt(0) === '.' || host.charAt(host.length - 1) === '.' || host.indexOf('..') !== -1) {
        return null;
      }
    }

    var port = defaultPort != null ? defaultPort : DEFAULT_HTTP_PORT;
    if (portStr !== '') {
      if (!/^\d{1,5}$/.test(portStr)) return null;
      port = Number(portStr);
      if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
    }

    return { host: host, port: port };
  }

  function loadSavedHost(storage) {
    try {
      var store = storage || root.localStorage;
      var value = store.getItem(HOST_STORAGE_KEY);
      return typeof value === 'string' && parseHostInput(value, DEFAULT_HTTP_PORT)
        ? value.trim()
        : null;
    } catch (_err) {
      return null;
    }
  }

  function saveHost(raw, storage) {
    var parsed = parseHostInput(raw, DEFAULT_HTTP_PORT);
    if (!parsed) return false;
    var formatted =
      parsed.port === DEFAULT_HTTP_PORT ? parsed.host : parsed.host + ':' + parsed.port;
    try {
      var store = storage || root.localStorage;
      store.setItem(HOST_STORAGE_KEY, formatted);
      return true;
    } catch (_err) {
      return false;
    }
  }

  function isBackKeyEvent(event) {
    if (!event) return false;
    var key = event.key;
    if (key === 'Escape' || key === 'GoBack' || key === 'BrowserBack' || key === 'XF86Back') {
      return true;
    }
    return event.keyCode === TIZEN_BACK_KEY_CODE || event.keyCode === WEBOS_BACK_KEY_CODE;
  }

  function registerRemoteKeys(tizenApi) {
    var api = tizenApi || root.tizen;
    var inputDevice = api && api.tvinputdevice;
    if (!inputDevice || typeof inputDevice.registerKey !== 'function') {
      return { registered: [], failed: [], available: false };
    }
    var registered = [];
    var failed = [];
    for (var i = 0; i < REMOTE_KEYS.length; i++) {
      var name = REMOTE_KEYS[i];
      try {
        inputDevice.registerKey(name);
        registered.push(name);
      } catch (_err) {
        failed.push(name);
      }
    }
    return { registered: registered, failed: failed, available: true };
  }

  /**
   * Suppress Samsung TV screensaver / Ambient Mode while streaming (`off = true`),
   * and restore it on pause, disconnect, or exit (`off = false`). Q11 switchable.
   */
  function setScreenSaver(disableScreenSaver, webapisObj) {
    var quirks = getQuirks();
    if (quirks.screenSaverApi === 'none') return false;
    var api = webapisObj || root.webapis;
    try {
      if (api && api.appcommon && typeof api.appcommon.setScreenSaver === 'function') {
        var states = api.appcommon.AppCommonScreenSaverState || {
          SCREEN_SAVER_OFF: 0,
          SCREEN_SAVER_ON: 1,
        };
        var state = disableScreenSaver ? states.SCREEN_SAVER_OFF : states.SCREEN_SAVER_ON;
        api.appcommon.setScreenSaver(
          state,
          function () {},
          function () {},
        );
        return true;
      }
    } catch (_err) {}
    return false;
  }

  function extractChromiumMajor(ua) {
    var text = typeof ua === 'string' ? ua : '';
    var m =
      /Chrom(?:e|ium)\/(\d+)/i.exec(text) ||
      /(?:Gecko\)| )\s*(\d+)\.\d+\.\d+\.\d+\/\d+(?:\.\d+)?\s+TV\b/i.exec(text);
    return m ? Number(m[1]) : null;
  }

  /**
   * Checks whether this Samsung TV firmware meets Nightjar's minimum runtime
   * requirements (Q2: Tizen 6.0 / Chromium M76+ for prebuilt rust-std WASM,
   * WebAssembly, and cryptographic random numbers).
   */
  function checkTvCompatibility(opts) {
    var quirks = getQuirks();
    var nav = opts && 'navigator' in opts ? opts.navigator : root.navigator || {};
    var cryptoObj = opts && 'crypto' in opts ? opts.crypto : root.crypto;
    var wasmObj = opts && 'WebAssembly' in opts ? opts.WebAssembly : root.WebAssembly;
    var ua = typeof nav.userAgent === 'string' ? nav.userAgent : '';
    var minTizen = parseFloat(quirks.minTizenVersion || '6.0');
    var minChrome = quirks.minChromeMajor || 76;

    var tizenMatch = /Tizen\s+(\d+(?:\.\d+)?)/i.exec(ua);
    if (tizenMatch && parseFloat(tizenMatch[1]) < minTizen) {
      return {
        supported: false,
        code: 'tizen-too-old',
        tizenVersion: tizenMatch[1],
        reason:
          'This Samsung TV runs Tizen ' +
          tizenMatch[1] +
          '. Nightjar requires a 2021 or newer Samsung TV (Tizen ' +
          quirks.minTizenVersion +
          ' or later).',
      };
    }

    var chromeMajor = extractChromiumMajor(ua);
    if (chromeMajor != null && chromeMajor < minChrome) {
      return {
        supported: false,
        code: 'engine-too-old',
        chromeMajor: chromeMajor,
        reason:
          'This Samsung TV web engine is too old for Nightjar. A 2021 or newer Samsung TV (Tizen ' +
          quirks.minTizenVersion +
          ' or later) is required.',
      };
    }

    if (!wasmObj || typeof wasmObj.instantiate !== 'function') {
      return {
        supported: false,
        code: 'no-wasm',
        reason: 'This TV does not support WebAssembly, which Nightjar needs to stream.',
      };
    }

    if (!cryptoObj || typeof cryptoObj.getRandomValues !== 'function') {
      return {
        supported: false,
        code: 'no-csprng',
        reason:
          'This TV does not provide a secure random generator, so Nightjar cannot pair or stream safely.',
      };
    }

    return { supported: true, code: 'ok', reason: '' };
  }

  function exitApp(tizenApi) {
    var api = tizenApi || root.tizen;
    try {
      if (api && api.application && typeof api.application.getCurrentApplication === 'function') {
        api.application.getCurrentApplication().exit();
        return true;
      }
    } catch (_err) {
      return false;
    }
    return false;
  }

  function probeCapabilities() {
    var nav = root.navigator || {};
    var cryptoObj = root.crypto;
    return {
      hasWebApis: Boolean(root.webapis),
      hasTizenInput: Boolean(root.tizen && root.tizen.tvinputdevice),
      hasScreenSaverApi: Boolean(root.webapis && root.webapis.appcommon),
      hasSubtleCrypto: Boolean(cryptoObj && cryptoObj.subtle),
      hasSecureRandom: Boolean(cryptoObj && typeof cryptoObj.getRandomValues === 'function'),
      hasGamepadApi: typeof nav.getGamepads === 'function',
      isSecureContext: Boolean(root.isSecureContext),
      origin: root.location ? String(root.location.origin) : '',
      protocol: root.location ? String(root.location.protocol) : '',
      userAgent: typeof nav.userAgent === 'string' ? nav.userAgent : '',
    };
  }

  root.NightjarTizen = {
    HOST_STORAGE_KEY: HOST_STORAGE_KEY,
    DEFAULT_HTTP_PORT: DEFAULT_HTTP_PORT,
    TIZEN_BACK_KEY_CODE: TIZEN_BACK_KEY_CODE,
    REMOTE_KEYS: REMOTE_KEYS,
    parseHostInput: parseHostInput,
    loadSavedHost: loadSavedHost,
    saveHost: saveHost,
    isBackKeyEvent: isBackKeyEvent,
    registerRemoteKeys: registerRemoteKeys,
    setScreenSaver: setScreenSaver,
    extractChromiumMajor: extractChromiumMajor,
    checkTvCompatibility: checkTvCompatibility,
    getLocalIp: getLocalIp,
    getLocalIpAsync: getLocalIpAsync,
    subnetPrefixFromIp: subnetPrefixFromIp,
    exitApp: exitApp,
    probeCapabilities: probeCapabilities,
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
