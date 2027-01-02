// Samsung Tizen TV runtime bridge for Nightjar.
// Classic script so it runs cleanly over `file://` inside a `.wgt` widget as well
// as in Chromium tests without a bundler or CORS module restrictions.
(function (root) {
  'use strict';

  var HOST_STORAGE_KEY = 'nightjar.tizen.host';
  var DEFAULT_WS_PORT = 8000;
  var DEFAULT_TLS_PORT = 47991;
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

  /** Read the TV's own IPv4 address from Samsung's Product API (`webapis.network.getIp()`). */
  function getLocalIp(webapisObj) {
    var api = webapisObj || root.webapis;
    try {
      if (api && api.network && typeof api.network.getIp === 'function') {
        var ip = api.network.getIp();
        if (isValidIpv4(ip)) return ip.trim();
      }
    } catch (_err) {}
    return null;
  }

  /** Returns the `/24` prefix (e.g. `203.0.113.`) for pre-filling the manual PC address box. */
  function subnetPrefixFromIp(ip) {
    if (!isValidIpv4(ip)) return '';
    var parts = ip.trim().split('.');
    return parts[0] + '.' + parts[1] + '.' + parts[2] + '.';
  }

  /**
   * Parse and validate a user-entered host address (`203.0.113.10`, `203.0.113.10:8000`,
   * `[fd00::10]:8000`, `gaming-pc.local`). Returns `{ host, port }` or null when invalid.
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

    var port = defaultPort;
    if (portStr !== '') {
      if (!/^\d{1,5}$/.test(portStr)) return null;
      port = Number(portStr);
      if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
    }

    return { host: host, port: port };
  }

  /**
   * Build the WebRTC signalling WebSocket URL for a PC on the LAN.
   * Defaults to plain `ws://<host>:8000/` (matching `rust/host/webrtc/src/server.rs`
   * which accepts `Origin: file://` as an app and uses sealed ephemeral-key pairing).
   */
  function signalUrlForHost(raw, options) {
    var tls = Boolean(options && options.tls);
    var fallbackPort = (options && options.port) || (tls ? DEFAULT_TLS_PORT : DEFAULT_WS_PORT);
    var parsed = parseHostInput(raw, fallbackPort);
    if (!parsed) return null;
    return tls
      ? 'wss://' + parsed.host + ':' + parsed.port + '/play/signal'
      : 'ws://' + parsed.host + ':' + parsed.port + '/';
  }

  function loadSavedHost(storage) {
    try {
      var store = storage || root.localStorage;
      var value = store.getItem(HOST_STORAGE_KEY);
      return typeof value === 'string' && parseHostInput(value, DEFAULT_WS_PORT) ? value.trim() : null;
    } catch (_err) {
      return null;
    }
  }

  function saveHost(raw, storage) {
    var parsed = parseHostInput(raw, DEFAULT_WS_PORT);
    if (!parsed) return false;
    var formatted = parsed.port === DEFAULT_WS_PORT ? parsed.host : parsed.host + ':' + parsed.port;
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
      hasRtcPeerConnection: typeof root.RTCPeerConnection === 'function',
      hasSubtleCrypto: Boolean(cryptoObj && cryptoObj.subtle),
      hasGamepadApi: typeof nav.getGamepads === 'function',
      isSecureContext: Boolean(root.isSecureContext),
      origin: root.location ? String(root.location.origin) : '',
      protocol: root.location ? String(root.location.protocol) : '',
      userAgent: typeof nav.userAgent === 'string' ? nav.userAgent : '',
    };
  }

  root.NightjarTizen = {
    HOST_STORAGE_KEY: HOST_STORAGE_KEY,
    DEFAULT_WS_PORT: DEFAULT_WS_PORT,
    DEFAULT_TLS_PORT: DEFAULT_TLS_PORT,
    TIZEN_BACK_KEY_CODE: TIZEN_BACK_KEY_CODE,
    REMOTE_KEYS: REMOTE_KEYS,
    parseHostInput: parseHostInput,
    signalUrlForHost: signalUrlForHost,
    loadSavedHost: loadSavedHost,
    saveHost: saveHost,
    isBackKeyEvent: isBackKeyEvent,
    registerRemoteKeys: registerRemoteKeys,
    getLocalIp: getLocalIp,
    subnetPrefixFromIp: subnetPrefixFromIp,
    exitApp: exitApp,
    probeCapabilities: probeCapabilities,
  };
})(typeof self !== 'undefined' ? self : (typeof window !== 'undefined' ? window : (typeof global !== 'undefined' ? global : this)));
