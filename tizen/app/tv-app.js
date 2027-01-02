// Nightjar Samsung Tizen TV app — modeled on Android TV's unified Showcase
// navigation (`ShellBar` + `GameStage` + cover-only focus ring), sharing
// Nightjar's canonical `tokens.json`, `glass.css`, 15-language string tables,
// Figtree fonts, and mark.
// Strictly ES2017 / Chromium M69-M76 compatible (no global-this, optional
// chaining, nullish coalescing, BigInt, CSS inset/aspect-ratio/flex-gap, or zoom).
(function () {
  'use strict';

  var win = typeof window !== 'undefined' ? window : self;
  var bridge = win.NightjarTizen;
  var workerClientApi = win.NightjarTizenWorkerClient;
  var inputApi = win.NightjarTizenInput;
  var quirksApi = win.NightjarTizenQuirks;
  var localesApi = win.NightjarLocales;

  var STORAGE_HOSTS = 'nightjar.tizen.hosts.v1';
  var STORAGE_IDENTITY = 'nightjar.tizen.identity.v1';
  var STORAGE_SETTINGS = 'nightjar.tizen.settings.v1';

  var VIDEO_FMT = {
    H264: 0x0001,
    H265: 0x0100,
    H265_MAIN10: 0x0200,
    AV1_MAIN8: 0x1000,
    AV1_MAIN10: 0x2000,
  };

  function t(en) {
    if (localesApi && typeof localesApi.t === 'function') {
      return localesApi.t.apply(localesApi, arguments);
    }
    if (arguments.length > 1) {
      var args = Array.prototype.slice.call(arguments, 1);
      var idx = 0;
      return String(en).replace(/\{(\d*)\}/g, function (_m, n) {
        var i = n === '' ? idx++ : Number(n);
        return args[i] != null ? String(args[i]) : '';
      });
    }
    return en;
  }

  function getQuirks() {
    if (quirksApi && typeof quirksApi.getQuirks === 'function') {
      return quirksApi.getQuirks();
    }
    return {
      defaultLatencyMode: 'ultra-low',
      mdnsBind5353: true,
    };
  }

  var ICONS = {
    home: '<path d="M6.8 7.5h10.4a4.6 4.6 0 0 1 4.5 3.7l.8 4.2a2.7 2.7 0 0 1-4.7 2.3l-1.6-1.9H8.8l-1.6 1.9a2.7 2.7 0 0 1-4.7-2.3l.8-4.2a4.6 4.6 0 0 1 4.5-3.7Z"/><path d="M8.2 10.2v3M6.7 11.7h3"/><circle cx="15.3" cy="12.9" r=".5" fill="currentColor"/><circle cx="17.3" cy="10.9" r=".5" fill="currentColor"/>',
    pcs: '<rect x="2.8" y="4" width="18.4" height="12.6" rx="2.8"/><path d="M12 16.6V20M8 20h8"/>',
    settings: '<circle cx="12" cy="12" r="3.1"/><path d="M12 2.9v2.3M12 18.8v2.3M21.1 12h-2.3M5.2 12H2.9M18.4 5.6l-1.6 1.6M7.2 16.8l-1.6 1.6M18.4 18.4l-1.6-1.6M7.2 7.2 5.6 5.6"/>',
    search: '<circle cx="11" cy="11" r="6.6"/><path d="m16 16 4.6 4.6"/>',
    right: '<path d="m9.5 5.5 6.5 6.5-6.5 6.5"/>',
    left: '<path d="m14.5 5.5-6.5 6.5 6.5 6.5"/>',
    down: '<path d="m5.5 9.5 6.5 6.5 6.5-6.5"/>',
    play: '<path d="M8 5.4c0-1 1.1-1.6 2-1.1l10.4 6.6c.8.5.8 1.7 0 2.2L10 19.7c-.9.5-2-.1-2-1.1Z" fill="currentColor" stroke="none"/>',
    x: '<path d="m6 6 12 12M18 6 6 18"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    trash: '<path d="M4 7h16M9 7V4.5A1.5 1.5 0 0 1 10.5 3h3A1.5 1.5 0 0 1 15 4.5V7M6.5 7l1 13h9l1-13"/>',
    refresh: '<path d="M20 11a8 8 0 1 0 2 5.3M20 4v7h-7"/>',
    power: '<path d="M12 3.4v8"/><path d="M6.6 6.8a8 8 0 1 0 10.8 0"/>',
    bars: '<path d="M5 20v-7M12 20V5M19 20v-11"/>',
    video: '<rect x="2.8" y="5" width="13" height="14" rx="3"/><path d="m15.8 10.4 5.4-3v9.2l-5.4-3"/>',
    speaker: '<path d="M4 9.6v4.8h3.2l5 4V5.6l-5 4Z"/><path d="M16 9a4.2 4.2 0 0 1 0 6M18.6 6.4a8 8 0 0 1 0 11.2"/>',
    stream: '<path d="M4 8.5a11 11 0 0 1 16 0"/><path d="M7.6 12.2a6 6 0 0 1 8.8 0"/><path d="M12 15.5v5"/>',
    moon: '<path d="M20 14.2A8.4 8.4 0 0 1 9.8 4a8.4 8.4 0 1 0 10.2 10.2Z"/>',
    more: '<circle cx="5.5" cy="12" r="1.3" fill="currentColor"/><circle cx="12" cy="12" r="1.3" fill="currentColor"/><circle cx="18.5" cy="12" r="1.3" fill="currentColor"/>',
    lock: '<rect x="5" y="10.5" width="14" height="10" rx="3"/><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5"/>',
    wifi: '<path d="M2.8 9.2a13.4 13.4 0 0 1 18.4 0M6 12.8a8.8 8.8 0 0 1 12 0M9.2 16.2a4 4 0 0 1 5.6 0"/><circle cx="12" cy="19.2" r=".7" fill="currentColor"/>',
    exit: '<path d="M10 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20H10"/><path d="M15 8l4 4-4 4M19 12H10"/>',
  };

  function icon(name, size, strokeWidth) {
    var s = size || 22;
    var w = strokeWidth || 1.8;
    return (
      '<svg width="' + s + '" height="' + s + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="' +
      w + '" stroke-linecap="round" stroke-linejoin="round" style="flex:none;display:block">' +
      (ICONS[name] || '') + '</svg>'
    );
  }

  function mark(size) {
    var s = size || 30;
    return '<img width="' + s + '" height="' + s + '" src="./assets/nightjar.svg" alt="" style="flex:none;display:block">';
  }

  function esc(str) {
    return String(str == null ? '' : str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  // Parse user-entered PC address: plain IP/host, host:port, or pasted https://host:47990.
  function parsePcAddress(raw) {
    if (typeof raw !== 'string') return null;
    var text = raw.trim();
    if (!text) return null;
    var scheme = '';
    var m = /^(https?):\/\/(.*)$/i.exec(text);
    if (m) {
      scheme = m[1].toLowerCase();
      text = m[2].split(/[/?#]/)[0];
    } else if (/[\s/?#@\\]/.test(text)) {
      return null;
    }
    var host = '';
    var port = null;
    if (text.charAt(0) === '[') {
      var end = text.indexOf(']');
      if (end < 2) return null;
      host = text.slice(1, end);
      var rest = text.slice(end + 1);
      if (rest) {
        if (rest.charAt(0) !== ':') return null;
        port = Number(rest.slice(1));
      }
    } else {
      var colon = text.lastIndexOf(':');
      if (colon !== -1 && text.indexOf(':') === colon) {
        host = text.slice(0, colon);
        port = Number(text.slice(colon + 1));
      } else {
        host = text;
      }
    }
    if (!host || !/^[A-Za-z0-9.:-]+$/.test(host) || host.indexOf('..') !== -1) return null;
    if (port !== null && (!Number.isInteger(port) || port < 1 || port > 65535)) return null;

    var httpPort = 47989;
    var httpsPort = 47984;
    if (port !== null) {
      if (scheme === 'https') {
        if (port === 47990) {
          httpPort = 47989;
          httpsPort = 47984;
        } else {
          httpsPort = port;
          httpPort = port + 5 <= 65535 ? port + 5 : 47989;
        }
      } else {
        httpPort = port;
        httpsPort = port > 5 ? port - 5 : 47984;
      }
    }
    return { host: host, httpPort: httpPort, httpsPort: httpsPort };
  }

  function userFacingError(message) {
    var err = new Error(message);
    err.userFacing = true;
    return err;
  }

  function friendlyError(err, fallbackNext) {
    if (err && err.userFacing && err.message) {
      return String(err.message);
    }
    var msg = String((err && err.message) || err || '');
    if (/secure random|csprng|random generator/i.test(msg)) {
      return t('This TV does not provide a secure random generator, so Nightjar cannot pair or stream safely.');
    }
    if (/socketsmanager|enosys|network sockets/i.test(msg)) {
      return t('This TV does not allow Nightjar network sockets in a Web Worker, so it cannot connect to a PC.');
    }
    if (/background worker|wasm worker|worker crashed|could not load nightjar wasm/i.test(msg)) {
      return t('Could not start Nightjar’s background worker on this TV. Check your TV firmware version.');
    }
    if (/ConfigInvalidChannelLayoutError|ValidateAudioConfig|audio track|surround audio/i.test(msg)) {
      return t('This TV rejected the selected surround audio format. Switch Audio to Stereo in Settings.');
    }
    if (/pin|wrong|mismatch/i.test(msg)) {
      return t('The code did not match. Enter the 4-digit code shown on this TV into your PC and try again.');
    }
    if (/refused|timeout|timed out|unreachable|connect/i.test(msg)) {
      return t('Could not reach this PC. Check that your PC streaming host is running on the same network, then try again.');
    }
    if (/pair/i.test(msg)) {
      return t('Pairing did not finish. Accept the prompt on your PC and try again.');
    }
    if (/tls|cert/i.test(msg)) {
      return t('This PC certificate changed. Remove the PC on the PCs screen and pair it again.');
    }
    return fallbackNext || t('Something went wrong. Check your PC and try again.');
  }

  function codecNameFromFormat(fmt) {
    if (fmt & VIDEO_FMT.AV1_MAIN10) return 'AV1 10-bit';
    if (fmt & VIDEO_FMT.AV1_MAIN8) return 'AV1';
    if (fmt & VIDEO_FMT.H265_MAIN10) return 'HEVC 10-bit';
    if (fmt & VIDEO_FMT.H265) return 'HEVC';
    if (fmt & VIDEO_FMT.H264) return 'H.264';
    return 'Video';
  }

  function describeCodecChoice(requestedCodec, negotiatedFmt, probeInfo) {
    var activeName = codecNameFromFormat(negotiatedFmt);
    if (requestedCodec && requestedCodec !== 'Automatic') {
      return t('Using {} (selected in Settings)', activeName);
    }
    var unsupported = [];
    if (probeInfo && Array.isArray(probeInfo.results)) {
      for (var i = 0; i < probeInfo.results.length; i++) {
        var r = probeInfo.results[i];
        if (!r.supported && unsupported.indexOf(r.label) === -1) {
          unsupported.push(r.label);
        }
      }
    }
    if (unsupported.length > 0) {
      return t('Using {} ({} not supported on this TV)', activeName, unsupported.join(', '));
    }
    return t('Using {} (supported by your TV and PC)', activeName);
  }

  // Exact Nightjar FNV-1a hashed palette for games without cover art.
  var DISC_AT = [[0.74, 0.62], [0.26, 0.7], [0.8, 0.42], [0.5, 0.78]];
  function fnv(s) {
    var h = 0x811c9dc5;
    var lower = String(s || '').toLowerCase();
    for (var i = 0; i < lower.length; i++) {
      h ^= lower.charCodeAt(i) & 0xff;
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return h;
  }
  function tileFill(name) {
    return 'var(--tile-pair' + (fnv(name) % 12) + '-top)';
  }

  // Cover-only card: explicit pixel 2:3 height (M69-safe, no CSS aspect-ratio),
  // focus ring (.fx) strictly on .cover, title cleanly below it.
  function coverCard(game, opts) {
    var o = opts || {};
    var w = o.w || 132;
    var h = Math.round(w * 1.5);
    var name = game.title || game.name || 'App';
    var pair = DISC_AT[(fnv(name) >>> 8) % 4];
    var parts = String(name).split(/\s+/);
    var longest = 1;
    for (var i = 0; i < parts.length; i++) if (parts[i].length > longest) longest = parts[i].length;
    var scale = longest * 0.5 * 0.16 > 0.8 ? 'var(--tile-titleMinScale)' : 'var(--tile-titleScale)';
    var d = 'calc(' + w + 'px * var(--tile-discScale))';
    var badge = o.running ? '<span class="badge"><span class="dot"></span></span>' : '';
    var focusAttr = o.focusId ? ' data-focus-id="' + esc(o.focusId) + '"' : '';
    var actionAttr = o.action ? ' data-action="' + esc(o.action) + '"' : '';
    var coverInner = game.coverUrl
      ? '<img src="' + esc(game.coverUrl) + '" alt="' + esc(name) + '"><div class="lip"></div>' + badge
      : '<i class="disc" style="width:' + d + ';height:' + d + ';left:calc(' + w + 'px * ' + pair[0] + ' - ' + d + ' / 2);top:calc(' + h + 'px * ' + pair[1] + ' - ' + d + ' / 2)"></i>' +
        '<div class="na-t" style="left:calc(' + w + 'px * var(--tile-insetScale));right:calc(' + w + 'px * var(--tile-insetScale));top:calc(' + w + 'px * var(--tile-insetScale));font-size:calc(' + w + 'px * ' + scale + ')">' + esc(name) + '</div>' +
        '<div class="lip"></div>' + badge;
    var coverCls = 'cover' + (game.coverUrl ? '' : ' na') + (o.focused ? ' fx' : '');
    var coverStyle = 'width:' + w + 'px;height:' + h + 'px;' +
      (game.coverUrl ? '' : 'background:' + tileFill(name) + ';') +
      (o.focused ? 'transform:scale(var(--focus-scaleCoverTv));z-index:4;' : '') + (o.style || '');
    return (
      '<button class="press"' + focusAttr + actionAttr + ' style="flex:none;width:' + w + 'px;text-align:left;display:flex;flex-direction:column;' + (o.wrapStyle || '') + '">' +
      '<div class="' + coverCls + '" style="' + coverStyle + '">' + coverInner + '</div>' +
      (o.showTitle !== false
        ? '<div class="cap" style="margin-top:10px;width:' + w + 'px;color:' + (o.focused ? 'var(--color-label)' : 'var(--color-labelSecondary)') + ';font-weight:' + (o.focused ? 600 : 500) + '">' + esc(name) + '</div>'
        : '') +
      '</button>'
    );
  }

  function pcScreen(name, state, w) {
    var width = w || 184;
    var h = Math.round(width * 0.62);
    var r = Math.max(5, Math.round(width * 0.075));
    var face = state === 'offline' ? 'background:var(--pc-off)' : 'background:' + tileFill(name);
    var glyph = state === 'offline'
      ? icon('moon', Math.round(width * 0.3), 1.7)
      : state === 'unpaired'
        ? icon('lock', Math.round(width * 0.3), 1.8)
        : '';
    return (
      '<div style="flex:none;width:' + width + 'px">' +
      '<div class="pc ' + state + '" style="height:' + h + 'px;border-radius:' + r + 'px;' + face + '">' +
      '<i class="disc" style="width:' + width * 0.7 + 'px;height:' + width * 0.7 + 'px;left:' + width * 0.42 + 'px;top:' + h * 0.2 + 'px"></i>' +
      '<span style="position:relative">' + glyph + '</span></div>' +
      '<div class="pc-neck" style="width:' + width * 0.1 + 'px;height:' + width * 0.07 + 'px"></div>' +
      '<div class="pc-base" style="width:' + width * 0.3 + 'px;height:' + Math.max(2, width * 0.028) + 'px"></div></div>'
    );
  }

  function glass(mat, opts, inner) {
    var o = opts || {};
    return '<div class="g ' + mat + ' ' + (o.cls || '') + '" style="' + (o.style || '') + '"><div class="g-c">' + inner + '</div></div>';
  }

  function hint(keyText, label) {
    var wide = keyText.length > 2 ? ' wide' : '';
    return '<span class="hint"><span class="key' + wide + '">' + esc(keyText) + '</span><span>' + esc(label) + '</span></span>';
  }

  function row(title, opts) {
    var o = opts || {};
    var focusAttr = o.focusId ? ' data-focus-id="' + esc(o.focusId) + '"' : '';
    var actionAttr = o.action ? ' data-action="' + esc(o.action) + '"' : '';
    return (
      '<div class="row press ' + (o.cls || '') + '"' + focusAttr + actionAttr + ' style="' + (o.style || '') + '">' +
      '<div class="ti"><div class="t-body" style="font-weight:600;font-size:16px">' + esc(title) + '</div>' +
      (o.sub ? '<div class="t-sub sec num">' + esc(o.sub) + '</div>' : '') + '</div>' +
      (o.val || o.chev ? '<span class="val t-body num"><span>' + esc(o.val || '') + '</span>' + (o.chev ? icon('right', 16, 2.2) : '') + '</span>' : '') +
      (o.right || '') + '</div>'
    );
  }

  function sw(on, fx) {
    return '<span class="sw ' + (on ? 'on' : '') + (fx ? ' fx' : '') + '"></span>';
  }

  function dd(val, fx, focusId, action) {
    return (
      '<button class="ctl press ' + (fx ? 'fx' : '') + '"' +
      (focusId ? ' data-focus-id="' + esc(focusId) + '"' : '') +
      (action ? ' data-action="' + esc(action) + '"' : '') +
      ' style="min-height:46px;height:46px;padding:0 12px 0 16px;font:400 15px/20px Figtree;min-width:196px;justify-content:space-between"><span class="num">' +
      esc(val) + '</span>' + icon('down', 16, 2.2) + '</button>'
    );
  }

  function readStorage(key, fallback) {
    try {
      var raw = win.localStorage && win.localStorage.getItem(key);
      return raw ? JSON.parse(raw) : fallback;
    } catch (_e) {
      return fallback;
    }
  }

  function writeStorage(key, val) {
    try {
      if (win.localStorage) win.localStorage.setItem(key, JSON.stringify(val));
    } catch (_e) {}
  }

  var initialQuirks = getQuirks();
  var DEFAULT_SETTINGS = {
    delayMode: initialQuirks.defaultLatencyMode || 'ultra-low',
    resolution: '1920 × 1080',
    fps: 60,
    hdr: false,
    autoBitrate: true,
    bitrateMbps: 20,
    codec: 'Automatic',
    audioChannels: 'Stereo',
    showStats: false,
  };

  var DEMO_PCS = [
    { id: 'demo-living', name: 'Living-room PC', host: '', state: 'online', sub: 'Racing Game', currentGame: 2, apps: [] },
    { id: 'demo-studio', name: 'Studio PC', host: '', state: 'online', sub: 'Online', currentGame: 0, apps: [] },
    { id: 'demo-office', name: 'Office PC', host: '', state: 'offline', sub: 'Offline', currentGame: 0, apps: [] },
    { id: 'demo-room', name: 'Game-room PC', host: '', state: 'unpaired', sub: 'Not paired', currentGame: 0, apps: [] },
  ];

  var DEMO_APPS = [
    { id: 1, title: 'Desktop' },
    { id: 2, title: 'Racing Game' },
    { id: 3, title: 'Big Picture' },
    { id: 4, title: 'Ocean Explorer' },
    { id: 5, title: 'Photo Frame' },
    { id: 6, title: 'Open World' },
    { id: 7, title: 'Retro Arcade' },
    { id: 8, title: 'Game Launcher' },
    { id: 9, title: 'Media Center' },
    { id: 10, title: 'Space Sim' },
    { id: 11, title: 'Ember Keep' },
    { id: 12, title: 'Karaoke Night' },
    { id: 13, title: 'Music Studio' },
    { id: 14, title: 'Frostline' },
  ];

  var query = new URLSearchParams(win.location ? win.location.search : '');
  var previewMode = query.get('preview') === '1';

  var savedHosts = readStorage(STORAGE_HOSTS, []);
  var initialPage = query.get('page') || (savedHosts.length > 0 || previewMode ? 'home' : 'pcs');

  var appState = {
    unsupportedReason: '',
    page: initialPage,
    hosts: previewMode && savedHosts.length === 0 ? DEMO_PCS.slice() : savedHosts,
    discoveredHosts: [],
    discoveryState: 'idle',
    discoveryScanned: 0,
    discoveryTotal: 0,
    discoveryMdnsMode: '',
    discoveryRuns: 0,
    activeHostIndex: 0,
    apps: previewMode && savedHosts.length === 0 ? DEMO_APPS.slice() : [],
    appsPage: 0,
    selectedAppIndex: previewMode ? 1 : 0,
    settings: Object.assign({}, DEFAULT_SETTINGS, readStorage(STORAGE_SETTINGS, {})),
    settingsCat: 0, // 0=Video, 1=Audio, 2=Streaming
    streamOverlayOpen: query.get('overlay') !== '0',
    streamStarting: false,
    streamActive: false,
    streamStats: null,
    activeCodecName: '',
    activeMimeType: '',
    codecNotice: '',
    codecNoticeVisible: false,
    notice: '',
    error: '',
    modal: null, // null | 'add-pc' | 'pair-pin' | 'exit-confirm' | 'remove-pc'
    removePcIndex: -1,
    addressInput: '',
    pendingPc: null,
    pinInput: '',
    modalBusy: false,
    modalError: '',
    focusId: initialPage === 'pcs' && savedHosts.length === 0 && !previewMode ? 'btn-enter-address' : 'item-0',
    keyPressCount: 0,
  };

  if (!previewMode && appState.hosts.length > 0 && appState.hosts[0].apps) {
    appState.apps = appState.hosts[0].apps;
  }

  var runtimeState = {
    ready: false,
    capabilities: null,
    compatibility: null,
    remoteKeys: null,
    savedHost: null,
    screenSaverDisabled: false,
    visibility: typeof document !== 'undefined' ? document.visibilityState : 'visible',
    backCount: 0,
    lastError: null,
    page: initialPage,
    settings: appState.settings,
  };
  win.__nightjarTizenState = runtimeState;

  var workerClient = workerClientApi ? workerClientApi.createWorkerClient() : null;
  var gamepadTimer = null;
  var codecNoticeTimer = null;
  var discoveryGen = 0;
  var streamStartGen = 0;
  var coverFetchGen = 0;
  var inputCtrl = null;
  var coverCache = {};

  function setScreenSaverOff(off) {
    runtimeState.screenSaverDisabled = Boolean(off);
    if (bridge && typeof bridge.setScreenSaver === 'function') {
      bridge.setScreenSaver(Boolean(off));
    }
  }

  function setLiveVideoLayer(live) {
    var rootEl = document.getElementById('app');
    if (document.body) {
      if (live) document.body.classList.add('streaming-live');
      else document.body.classList.remove('streaming-live');
    }
    if (rootEl) {
      if (live) rootEl.classList.add('streaming-live');
      else rootEl.classList.remove('streaming-live');
    }
  }

  // Strictly cryptographic PIN generation: NEVER falls back to Math.random().
  function generatePairingPin() {
    if (typeof win.__nightjarTestPin === 'string' && /^\d{4}$/.test(win.__nightjarTestPin)) {
      return win.__nightjarTestPin;
    }
    if (!win.crypto || typeof win.crypto.getRandomValues !== 'function') {
      throw userFacingError(
        t('This TV does not provide a secure random generator, so Nightjar cannot pair or stream safely.'),
      );
    }
    // Rejection sampling avoids modulo bias across 0..9999.
    var arr = new Uint16Array(1);
    var limit = 60000;
    do {
      win.crypto.getRandomValues(arr);
    } while (arr[0] >= limit);
    return String(arr[0] % 10000).padStart(4, '0');
  }

  function stopAutoDiscovery(forceTerminate) {
    discoveryGen += 1;
    if (workerClient) {
      workerClient.stopDiscovery(Boolean(forceTerminate));
    }
    if (appState.discoveryState === 'searching') {
      appState.discoveryState = 'done';
    }
  }

  async function startAutoDiscovery() {
    stopAutoDiscovery(false);
    var myGen = ++discoveryGen;
    appState.discoveredHosts = [];
    appState.discoveryState = 'searching';
    appState.discoveryScanned = 0;
    appState.discoveryTotal = 0;
    appState.discoveryMdnsMode = '';
    appState.discoveryRuns += 1;
    appState.error = '';
    appState.notice = '';
    if (appState.hosts.length === 0 && appState.page === 'pcs' && !appState.modal) {
      appState.focusId = 'btn-enter-address';
    }
    render();

    if (!workerClient) {
      appState.discoveryState = 'done';
      if (appState.hosts.length === 0 && appState.page === 'pcs' && !appState.modal) {
        appState.focusId = 'btn-search-again';
      }
      render();
      return;
    }

    var initInfo = null;
    var workerInitErr = null;
    try {
      initInfo = await workerClient.init();
    } catch (e) {
      workerInitErr = e;
      initInfo = null;
    }
    if (myGen !== discoveryGen) return;

    if (!initInfo) {
      appState.discoveryState = 'done';
      appState.error = friendlyError(
        workerInitErr,
        t('Could not start Nightjar’s background worker on this TV. Check your TV firmware version.'),
      );
      if (appState.hosts.length === 0 && appState.page === 'pcs' && !appState.modal) {
        appState.focusId = 'btn-search-again';
      }
      render();
      return;
    }

    if (!initInfo.hasSockets) {
      appState.discoveryState = 'done';
      appState.error = t('This TV does not allow Nightjar network sockets in a Web Worker, so it cannot connect to a PC.');
      if (appState.hosts.length === 0 && appState.page === 'pcs' && !appState.modal) {
        appState.focusId = 'btn-search-again';
      }
      render();
      return;
    }

    var localIp =
      bridge && typeof bridge.getLocalIpAsync === 'function'
        ? await bridge.getLocalIpAsync()
        : bridge && typeof bridge.getLocalIp === 'function'
          ? bridge.getLocalIp()
          : null;
    if (myGen !== discoveryGen) return;
    var discOpts = win.__nightjarDiscoveryOptions || {};
    var quirks = getQuirks();
    try {
      await workerClient.startDiscovery(
        {
          local_ip: localIp,
          http_port: discOpts.http_port || 47989,
          batch_size: discOpts.batch_size || 16,
          connect_timeout_ms: discOpts.connect_timeout_ms || 250,
          mdns_enabled: discOpts.mdns_enabled !== false,
          mdns_bind_5353:
            discOpts.mdns_bind_5353 != null ? Boolean(discOpts.mdns_bind_5353) : quirks.mdnsBind5353 !== false,
          mdns_port: discOpts.mdns_port || 5353,
          max_hosts: discOpts.max_hosts != null ? discOpts.max_hosts : 254,
          allow_loopback: Boolean(discOpts.allow_loopback),
        },
        function (res) {
          if (myGen !== discoveryGen || !res) return;
          appState.discoveryScanned = res.scanned || 0;
          appState.discoveryTotal = res.total || 0;
          appState.discoveryMdnsMode = res.mdns_mode || '';

          var hadNone = appState.discoveredHosts.length === 0;
          var list = Array.isArray(res.newly_found) ? res.newly_found : [];
          for (var i = 0; i < list.length; i++) {
            var h = list[i];
            var id = h.host + ':' + h.http_port;
            var alreadySaved = appState.hosts.some(function (s) { return s.id === id || s.host === h.host; });
            var alreadyDisc = appState.discoveredHosts.some(function (d) { return d.id === id; });
            if (!alreadySaved && !alreadyDisc) {
              appState.discoveredHosts.push({
                id: id,
                name: h.hostname || h.host,
                host: h.host,
                httpPort: h.http_port,
                httpsPort: h.https_port,
                currentGame: h.current_game || 0,
                source: h.source || 'subnet',
                state: 'unpaired',
                sub: h.host,
              });
            }
          }
          if (hadNone && appState.discoveredHosts.length > 0 && appState.hosts.length === 0 && appState.page === 'pcs' && !appState.modal) {
            appState.focusId = 'disc-0';
          }
          if (res.done) {
            appState.discoveryState = 'done';
            if (appState.hosts.length === 0 && appState.discoveredHosts.length === 0 && appState.page === 'pcs' && !appState.modal) {
              appState.focusId = 'btn-search-again';
            }
          }
          render();
        },
      );
    } catch (_err) {
      if (myGen !== discoveryGen) return;
      appState.discoveryState = 'done';
      if (appState.hosts.length === 0 && appState.page === 'pcs' && !appState.modal) {
        appState.focusId = 'btn-search-again';
      }
      render();
    }
  }

  function getActiveHost() {
    return appState.hosts[appState.activeHostIndex] || appState.hosts[0] || null;
  }

  function getSelectedApp() {
    return appState.apps[appState.selectedAppIndex] || appState.apps[0] || null;
  }

  function persistHosts() {
    if (!previewMode) writeStorage(STORAGE_HOSTS, appState.hosts);
  }

  function persistSettings() {
    writeStorage(STORAGE_SETTINGS, appState.settings);
    runtimeState.settings = appState.settings;
  }

  function resolveSettingsForEngine() {
    var s = appState.settings;
    var parts = String(s.resolution || '1920 × 1080').match(/(\d+)\D+(\d+)/);
    var width = parts ? Number(parts[1]) : 1920;
    var height = parts ? Number(parts[2]) : 1080;
    var audioCh = s.audioChannels === '7.1 surround' ? 8 : s.audioChannels === '5.1 surround' ? 6 : 2;
    var latencyMode = s.delayMode === 'ultra-low' ? 2 : 1;
    var bitrateMbps = s.autoBitrate ? (width >= 3840 ? 40 : 20) : (s.bitrateMbps || 20);
    return {
      width: width,
      height: height,
      fps: s.fps === 120 ? 120 : 60,
      hdr: Boolean(s.hdr),
      bitrateKbps: bitrateMbps * 1000,
      codec: s.codec || 'Automatic',
      audioChannels: audioCh,
      latencyMode: latencyMode,
    };
  }

  async function ensureWorkerReady() {
    if (!workerClient) throw new Error('WASM worker unavailable');
    await workerClient.init();
    return workerClient;
  }

  async function ensureIdentity() {
    var stored = readStorage(STORAGE_IDENTITY, null);
    if (stored && stored.unique_id && stored.certificate_pem && stored.private_key_pem) {
      return stored;
    }
    var wc = await ensureWorkerReady();
    var id = await wc.generateIdentity();
    writeStorage(STORAGE_IDENTITY, id);
    return id;
  }

  function bytesToDataUrl(bytes) {
    if (!bytes || bytes.length < 8) return null;
    var mime = bytes[0] === 0xff && bytes[1] === 0xd8 ? 'image/jpeg' : 'image/png';
    var bin = '';
    for (var i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return 'data:' + mime + ';base64,' + btoa(bin);
  }

  // Loads /appasset covers asynchronously in the background after landing on Home
  // so pairing/PC-open never stalls on 16 sequential TLS handshakes on TV CPUs.
  async function loadCoversAsync(host, id, apps) {
    var myGen = ++coverFetchGen;
    var wc = null;
    try {
      wc = await ensureWorkerReady();
    } catch (_e) {
      return;
    }
    for (var i = 0; i < apps.length && i < 28; i++) {
      if (myGen !== coverFetchGen || appState.streamActive || appState.streamStarting) return;
      var cacheKey = host.id + ':' + apps[i].id;
      if (coverCache[cacheKey]) {
        apps[i].coverUrl = coverCache[cacheKey];
        continue;
      }
      try {
        var imgBytes = await wc.fetchAppAsset({
          host_ip: host.host,
          https_port: host.httpsPort,
          unique_id: id.unique_id,
          certificate_pem: id.certificate_pem,
          private_key_pem: id.private_key_pem,
          server_certificate_pem: host.serverCertPem,
          app_id: apps[i].id,
        });
        if (myGen !== coverFetchGen) return;
        var url = bytesToDataUrl(imgBytes);
        if (url) {
          coverCache[cacheKey] = url;
          apps[i].coverUrl = url;
          if (appState.page === 'home' || appState.page === 'apps' || appState.page === 'game') {
            render();
          }
        }
      } catch (_e) {
        // Fallback to Nightjar's hashed palette tile when host has no cover art.
      }
    }
    if (myGen === coverFetchGen) persistHosts();
  }

  async function refreshHostLibrary(host) {
    var wc = await ensureWorkerReady();
    var id = await ensureIdentity();
    var conn = await wc.connectHost({
      host_ip: host.host,
      http_port: host.httpPort,
      https_port: host.httpsPort,
      unique_id: id.unique_id,
      certificate_pem: id.certificate_pem,
      private_key_pem: id.private_key_pem,
      server_certificate_pem: host.serverCertPem,
      run_rtsp: false,
    });
    host.name = conn.hostname || host.name || host.host;
    host.appVersion = conn.app_version;
    host.httpsPort = conn.https_port || host.httpsPort;
    host.currentGame = conn.current_game || 0;
    host.state = 'online';
    host.sub = host.currentGame ? t('Running') : t('Online');
    var apps = (conn.apps || []).map(function (a) {
      return {
        id: a.id,
        title: a.title,
        hdrSupported: a.hdr_supported,
        coverUrl: coverCache[host.id + ':' + a.id] || null,
      };
    });
    host.apps = apps;
    appState.apps = apps;
    appState.appsPage = 0;
    appState.selectedAppIndex = 0;
    persistHosts();
    // Kick off non-blocking background cover fetches after Home can render.
    setTimeout(function () {
      loadCoversAsync(host, id, apps);
    }, 0);
    return conn;
  }

  function removeSavedPc(idx) {
    if (idx < 0 || idx >= appState.hosts.length) return;
    appState.hosts.splice(idx, 1);
    if (appState.activeHostIndex >= appState.hosts.length) {
      appState.activeHostIndex = Math.max(0, appState.hosts.length - 1);
    }
    if (appState.hosts.length === 0) {
      appState.apps = [];
      appState.selectedAppIndex = 0;
    } else {
      appState.apps = appState.hosts[appState.activeHostIndex].apps || [];
      appState.selectedAppIndex = 0;
    }
    persistHosts();
    appState.modal = null;
    appState.removePcIndex = -1;
    appState.focusId = appState.hosts.length > 0 ? 'pc-' + appState.activeHostIndex : 'btn-search-again';
    render();
  }

  function beginPairingPc(pc) {
    stopAutoDiscovery(true);
    var pin = '';
    try {
      pin = generatePairingPin();
    } catch (err) {
      appState.modal = null;
      appState.error = friendlyError(err);
      render();
      return;
    }
    appState.pendingPc = pc;
    appState.pinInput = pin;
    appState.modal = 'pair-pin';
    appState.modalBusy = true;
    appState.modalError = '';
    appState.focusId = 'pair-cancel';
    render();
    submitPair();
  }

  async function submitPair() {
    if (!appState.pendingPc) return;
    if (appState.pinInput.length !== 4) {
      appState.modalError = t('Enter the 4-digit code shown on this TV into your PC.');
      render();
      return;
    }
    var pc = appState.pendingPc;
    var pin = appState.pinInput;
    appState.modalBusy = true;
    appState.modalError = '';
    render();
    try {
      var wc = await ensureWorkerReady();
      var id = await ensureIdentity();
      if (appState.modal !== 'pair-pin' || appState.pendingPc !== pc) return;
      var pair = await wc.pairHost({
        host_ip: pc.host,
        http_port: pc.httpPort,
        https_port: pc.httpsPort,
        pin: pin,
        unique_id: id.unique_id,
        certificate_pem: id.certificate_pem,
        private_key_pem: id.private_key_pem,
      });
      if (appState.modal !== 'pair-pin' || appState.pendingPc !== pc) return;
      if (pair.status !== 'paired' || !pair.server_certificate_pem) {
        appState.modalBusy = false;
        appState.modalError = friendlyError(
          pair.detail || pair.status,
          t('The code did not match. Enter the 4-digit code shown on this TV into your PC and try again.'),
        );
        appState.focusId = 'pair-retry';
        render();
        return;
      }
      var saved = {
        id: pc.host + ':' + pc.httpPort,
        name: pc.name || pc.host,
        host: pc.host,
        httpPort: pc.httpPort,
        httpsPort: pc.httpsPort,
        serverCertPem: pair.server_certificate_pem,
        serverCertSha256: pair.server_cert_sha256,
        state: 'online',
        sub: t('Online'),
        currentGame: 0,
        apps: [],
      };
      appState.discoveredHosts = appState.discoveredHosts.filter(function (d) { return d.host !== saved.host; });
      var existingIdx = appState.hosts.findIndex(function (h) { return h.id === saved.id; });
      if (existingIdx >= 0) {
        appState.hosts[existingIdx] = saved;
        appState.activeHostIndex = existingIdx;
      } else {
        appState.hosts.push(saved);
        appState.activeHostIndex = appState.hosts.length - 1;
      }
      persistHosts();
      await refreshHostLibrary(saved);
      if (appState.modal !== 'pair-pin' || appState.pendingPc !== pc) return;
      appState.modal = null;
      appState.modalBusy = false;
      appState.pinInput = '';
      appState.pendingPc = null;
      appState.page = 'home';
      appState.focusId = 'item-0';
      render();
    } catch (err) {
      if (err && err.cancelled) return;
      appState.modalBusy = false;
      appState.modalError = friendlyError(err);
      appState.focusId = 'pair-retry';
      render();
    }
  }

  // Probe the TV's hardware decoder via ValidateVideoConfig using exact `emss.rs` MIME strings.
  async function probeTvVideoSupport(wc, eng) {
    var specs = eng.hdr
      ? [
          { formatBit: VIDEO_FMT.AV1_MAIN10, label: 'AV1' },
          { formatBit: VIDEO_FMT.H265_MAIN10, label: 'HEVC' },
          { formatBit: VIDEO_FMT.AV1_MAIN8, label: 'AV1' },
          { formatBit: VIDEO_FMT.H265, label: 'HEVC' },
          { formatBit: VIDEO_FMT.H264, label: 'H.264' },
        ]
      : [
          { formatBit: VIDEO_FMT.AV1_MAIN8, label: 'AV1' },
          { formatBit: VIDEO_FMT.H265, label: 'HEVC' },
          { formatBit: VIDEO_FMT.H264, label: 'H.264' },
        ];
    var candidates = [];
    for (var i = 0; i < specs.length; i++) {
      try {
        var mime = await wc.selectVideoMime(specs[i].formatBit, eng.width, eng.height, eng.fps);
        candidates.push({
          formatBit: specs[i].formatBit,
          label: specs[i].label,
          mimeType: mime,
          width: eng.width,
          height: eng.height,
          fps: eng.fps,
        });
      } catch (_e) {
        // Codec/level outside emss.rs bounds for this WxH@fps.
      }
    }
    return wc.probeVideoCodecs(candidates, {
      latencyMode: eng.latencyMode,
      allowSafeLatencyFallback: eng.codec === 'Automatic',
    });
  }

  async function launchOrResumeApp(app, resume) {
    var host = getActiveHost();
    if (!host || !host.serverCertPem) {
      appState.error = t('Pair a PC first before starting a stream.');
      navigate('pcs');
      return;
    }
    if (!win.crypto || typeof win.crypto.getRandomValues !== 'function') {
      appState.error = t('This TV does not provide a secure random generator, so Nightjar cannot pair or stream safely.');
      render();
      return;
    }
    coverFetchGen += 1; // Stop any background cover fetches immediately.
    var myStart = ++streamStartGen;
    appState.streamStarting = true;
    appState.error = '';
    render();
    try {
      var wc = await ensureWorkerReady();
      var initInfo = wc.getInitInfo();
      if (initInfo && !initInfo.hasSockets) {
        throw new Error('SocketsManager unavailable in Web Worker');
      }
      var id = await ensureIdentity();
      if (myStart !== streamStartGen) return;
      var eng = resolveSettingsForEngine();
      if (eng.audioChannels > 2 && typeof wc.probeAudioConfig === 'function') {
        var audioProbe = wc.probeAudioConfig(eng.audioChannels, 48000);
        if (audioProbe && audioProbe.validatorAvailable && !audioProbe.supported) {
          throw userFacingError(
            t(
              'This TV does not support {} audio. Switch Audio to Stereo in Settings.',
              eng.audioChannels === 8 ? '7.1' : '5.1',
            ),
          );
        }
      }
      var tvProbe = await probeTvVideoSupport(wc, eng);
      if (myStart !== streamStartGen) return;
      var effectiveLatencyMode =
        tvProbe && tvProbe.fallbackToSafeLatency && tvProbe.latencyModeIndex != null
          ? tvProbe.latencyModeIndex
          : eng.latencyMode;

      // Enforce user-pinned codec check immediately with zero silent fallback.
      if (eng.codec === 'AV1' && (tvProbe.supportedMask & (VIDEO_FMT.AV1_MAIN8 | VIDEO_FMT.AV1_MAIN10)) === 0) {
        throw userFacingError(
          t('This TV does not support AV1 at {} × {} {} FPS. Choose Automatic or another codec in Settings.', eng.width, eng.height, eng.fps),
        );
      }
      if (eng.codec === 'HEVC' && (tvProbe.supportedMask & (VIDEO_FMT.H265 | VIDEO_FMT.H265_MAIN10)) === 0) {
        throw userFacingError(
          t('This TV does not support HEVC at {} × {} {} FPS. Choose Automatic or another codec in Settings.', eng.width, eng.height, eng.fps),
        );
      }
      if (eng.codec === 'H.264' && (tvProbe.supportedMask & VIDEO_FMT.H264) === 0) {
        throw userFacingError(
          t('This TV does not support H.264 at {} × {} {} FPS. Choose Automatic or another codec in Settings.', eng.width, eng.height, eng.fps),
        );
      }
      if (tvProbe.supportedMask === 0) {
        throw userFacingError(
          t('This TV rejected all video formats at {} × {} {} FPS. Try a lower resolution or frame rate in Settings.', eng.width, eng.height, eng.fps),
        );
      }

      var conn = await wc.connectHost({
        host_ip: host.host,
        http_port: host.httpPort,
        https_port: host.httpsPort,
        unique_id: id.unique_id,
        certificate_pem: id.certificate_pem,
        private_key_pem: id.private_key_pem,
        server_certificate_pem: host.serverCertPem,
        launch_app_id: app.id,
        resume: Boolean(resume),
        width: eng.width,
        height: eng.height,
        fps: eng.fps,
        bitrate_kbps: eng.bitrateKbps,
        hdr: eng.hdr,
        codec: eng.codec,
        supported_video_formats: tvProbe.supportedMask,
        audio_channels: eng.audioChannels,
        run_rtsp: true,
      });
      if (myStart !== streamStartGen) return;
      if (!conn.rtsp || !conn.rtsp.video_port) {
        throw new Error('Host did not return stream ports');
      }
      var r = conn.rtsp;
      var negotiatedFmt = r.negotiated_video_format || VIDEO_FMT.H264;
      var exactMime = await wc.selectVideoMime(negotiatedFmt, eng.width, eng.height, eng.fps);
      if (myStart !== streamStartGen) return;

      // Make <video> visible and unmuted BEFORE openMedia() so EMSS attaches to a live surface.
      var videoEl = document.getElementById('stream-video');
      if (videoEl) {
        videoEl.muted = false;
        videoEl.style.display = 'block';
      }
      setLiveVideoLayer(true);

      await wc.startStream(
        {
          host_ip: host.host,
          video_port: r.video_port,
          audio_port: r.audio_port,
          control_port: r.control_port,
          video_format: negotiatedFmt,
          width: eng.width,
          height: eng.height,
          fps: eng.fps,
          packet_size: 1024,
          latency_mode: effectiveLatencyMode,
          audio_channels: eng.audioChannels,
          audio_packet_duration_ms: r.audio_packet_duration_ms || 5,
          opus_streams: r.opus_streams,
          opus_coupled_streams: r.opus_coupled_streams,
          opus_mapping: r.opus_mapping,
          encryption_enabled: r.encryption_enabled,
          cipher_choice: r.cipher_choice,
          audio_aead: Boolean(r.audio_aead),
          feature_flags: r.feature_flags,
          control_connect_data: r.control_connect_data,
          app_version: conn.app_version,
          rikey_hex: r.rikey_hex,
          rikeyid: r.rikeyid,
          video_ping_hex: r.video_ping_hex,
          audio_ping_hex: r.audio_ping_hex,
          host_timeout_ms: 10000,
        },
        { videoElement: videoEl, mimeType: exactMime },
        {
          onStreamEvents: function (events, st, stats) {
            if (!appState.streamActive) return;
            appState.streamStats = stats || appState.streamStats;
            for (var i = 0; i < events.length; i++) {
              var ev = events[i];
              if (ev.type === 'rumble' && inputCtrl) {
                inputCtrl.handleRumble(ev.controller, ev.low, ev.high);
              } else if (ev.type === 'host_gone') {
                disconnectStream(t('Connection to your PC was lost. Try reconnecting from PCs.'));
                return;
              }
            }
            if (st === 3 || st === 4) {
              disconnectStream(t('The stream ended.'));
              return;
            }
            if (appState.settings.showStats && appState.page === 'stream') {
              render();
            }
          },
        },
      );
      if (myStart !== streamStartGen) return;
      host.currentGame = app.id;
      appState.streamStarting = false;
      appState.streamActive = true;
      appState.streamOverlayOpen = false;
      appState.activeCodecName = codecNameFromFormat(negotiatedFmt);
      appState.activeMimeType = exactMime;
      appState.codecNotice = describeCodecChoice(eng.codec, negotiatedFmt, tvProbe);
      appState.codecNoticeVisible = true;
      if (codecNoticeTimer) clearTimeout(codecNoticeTimer);
      codecNoticeTimer = setTimeout(function () {
        appState.codecNoticeVisible = false;
        if (appState.page === 'stream') render();
      }, 4500);
      appState.page = 'stream';
      setScreenSaverOff(true);
      startPageInputLoop(wc);
      render();
    } catch (err) {
      appState.streamStarting = false;
      setLiveVideoLayer(false);
      setScreenSaverOff(false);
      var vidFail = document.getElementById('stream-video');
      if (vidFail) vidFail.style.display = 'none';
      if (err && err.cancelled) {
        render();
        return;
      }
      runtimeState.lastError = String((err && err.message) || err || '');
      appState.error = friendlyError(err, t('Could not start the stream. Check your PC and try again.'));
      render();
    }
  }

  function startPageInputLoop(wc) {
    stopPageInputLoop();
    if (inputApi) {
      inputCtrl = inputApi.createInputController({
        sendGamepad: function (pad) { wc.sendGamepad(pad); },
        sendKey: function (vk, down, mods) { wc.sendKey(vk, down, mods); },
        sendMouseMove: function (dx, dy) { wc.sendMouseMove(dx, dy); },
        sendMouseButton: function (b, d) { wc.sendMouseButton(b, d); },
        onRemoteBack: function () {
          appState.streamOverlayOpen = !appState.streamOverlayOpen;
          if (appState.streamOverlayOpen) appState.focusId = 'ov-return';
          render();
        },
      });
    }
    gamepadTimer = setInterval(function () {
      if (!appState.streamActive) return;
      if (inputCtrl && !appState.streamOverlayOpen) inputCtrl.pollGamepads();
    }, 8);
  }

  function stopPageInputLoop() {
    if (gamepadTimer) {
      clearInterval(gamepadTimer);
      gamepadTimer = null;
    }
    if (inputCtrl) {
      inputCtrl.stopAllRumble();
      inputCtrl = null;
    }
  }

  async function disconnectStream(errMsg) {
    streamStartGen += 1;
    appState.streamStarting = false;
    stopPageInputLoop();
    var wasActive = appState.streamActive;
    appState.streamActive = false;
    appState.codecNoticeVisible = false;
    if (codecNoticeTimer) {
      clearTimeout(codecNoticeTimer);
      codecNoticeTimer = null;
    }
    setScreenSaverOff(false);
    setLiveVideoLayer(false);
    if (workerClient && wasActive) {
      await workerClient.stopStream();
    }
    var videoEl = document.getElementById('stream-video');
    if (videoEl) videoEl.style.display = 'none';
    navigate(appState.hosts.length > 0 ? 'home' : 'pcs');
    if (errMsg) {
      appState.error = errMsg;
      render();
    }
  }

  async function quitRunningGame() {
    var host = getActiveHost();
    streamStartGen += 1;
    appState.streamStarting = false;
    stopPageInputLoop();
    var wasActive = appState.streamActive;
    appState.streamActive = false;
    appState.codecNoticeVisible = false;
    setScreenSaverOff(false);
    setLiveVideoLayer(false);
    if (workerClient && wasActive) {
      await workerClient.stopStream();
    }
    var videoEl = document.getElementById('stream-video');
    if (videoEl) videoEl.style.display = 'none';
    var quitErr = '';
    if (host && host.serverCertPem) {
      try {
        var wc = await ensureWorkerReady();
        var id = await ensureIdentity();
        await wc.cancelGame({
          host_ip: host.host,
          https_port: host.httpsPort,
          unique_id: id.unique_id,
          certificate_pem: id.certificate_pem,
          private_key_pem: id.private_key_pem,
          server_certificate_pem: host.serverCertPem,
        });
        host.currentGame = 0;
        host.sub = t('Online');
        persistHosts();
      } catch (err) {
        if (!(err && err.cancelled)) {
          quitErr = friendlyError(err, t('Could not quit the game on your PC.'));
        }
      }
    }
    navigate('home');
    if (quitErr) {
      appState.error = quitErr;
      render();
    }
  }

  // Standard CSS transform scaling (replaces non-standard style.zoom for Chromium 69-120).
  function applyTvScale() {
    var rootEl = document.getElementById('app');
    if (!rootEl) return;
    rootEl.style.width = '1280px';
    rootEl.style.height = '720px';
    var sx = (win.innerWidth || 1920) / 1280;
    var sy = (win.innerHeight || 1080) / 720;
    var scale = Math.min(sx, sy);
    if (!(scale > 0)) scale = 1;
    rootEl.style.transformOrigin = 'top left';
    rootEl.style.transform = 'scale(' + scale + ')';
  }

  // ONE unified ShellBar on every page (left: 64px, right: 64px, top: 36px — >=5% TV safe area).
  function renderShellBar(activeDest) {
    var host = getActiveHost();
    var hasGames = appState.apps.length > 0 || previewMode;
    var items = [];
    if (hasGames || activeDest === 'home') items.push(['home', t('Games'), 'nav-games', 'home']);
    items.push(['pcs', t('PCs'), 'nav-pcs', 'pcs']);
    items.push(['settings', t('Settings'), 'nav-settings', 'settings']);

    var tabsHtml = items.map(function (it, idx) {
      var isOn = it[3] === activeDest;
      var isFx = appState.focusId === it[2];
      return (
        '<button class="tab tab-h press ' + (isOn ? 'on' : '') + (isFx ? ' fx' : '') +
        '" data-focus-id="' + it[2] + '" data-nav="' + it[3] + '"' +
        (idx > 0 ? ' style="margin-left:4px"' : '') + '>' +
        icon(it[0], 20, isOn ? 2 : 1.8) + '<span>' + esc(it[1]) + '</span></button>'
      );
    }).join('');

    var pcPill = host
      ? glass(
          'chrome',
          { style: 'border-radius:var(--radius-group);height:48px;flex:none;margin-right:12px' },
          '<button class="press' + (appState.focusId === 'nav-pc-pill' ? ' fx' : '') +
            '" data-focus-id="nav-pc-pill" data-nav="pcs" style="height:48px;display:flex;align-items:center;padding:0 14px 0 16px;border-radius:var(--radius-control);font:600 15px/20px Figtree;white-space:nowrap"><span class="dot' +
            (host.state === 'offline' ? ' off' : '') + '" style="margin-right:9px"></span><span style="margin-right:8px">' + esc(host.name) + '</span>' + icon('down', 16, 2.2) + '</button>',
        )
      : '';

    var rightBtn = activeDest === 'pcs'
      ? glass(
          'chrome',
          { style: 'border-radius:var(--radius-control);height:48px;flex:none' },
          '<button class="press' + (appState.focusId === 'btn-add-pc' ? ' fx' : '') +
            '" data-focus-id="btn-add-pc" data-action="open-add-pc" style="height:48px;display:flex;align-items:center;padding:0 16px;border-radius:var(--radius-control);font:600 15px/20px Figtree">' +
            icon('plus', 19) + '<span style="margin-left:8px">' + esc(t('Add PC')) + '</span></button>',
        )
      : glass(
          'chrome',
          { style: 'width:48px;height:48px;border-radius:var(--radius-control);flex:none' },
          '<button class="press' + (appState.focusId === 'nav-search' ? ' fx' : '') +
            '" data-focus-id="nav-search" data-nav="apps" aria-label="' + esc(t('Library')) + '" style="width:48px;height:48px;display:grid;place-items:center;border-radius:var(--radius-control)">' +
            icon('search', 20) + '</button>',
        );

    return (
      '<header style="position:absolute;left:64px;right:64px;top:36px;height:48px;display:flex;align-items:center;z-index:6">' +
      '<div style="display:flex;align-items:center;font:700 20px/24px Figtree;letter-spacing:-.02em;margin-right:18px">' +
      mark(30) + '<span style="margin-left:10px">Nightjar</span></div>' +
      glass('chrome', { style: 'border-radius:var(--radius-group);height:48px;flex:none' },
        '<div style="display:flex;align-items:center;height:48px;padding:0 2px">' + tabsHtml + '</div>') +
      '<div style="flex:1"></div>' +
      pcPill + rightBtn +
      '</header>'
    );
  }

  function renderErrorBanner() {
    if (!appState.error) return '';
    return (
      '<div data-banner="error" style="position:absolute;left:64px;right:64px;bottom:36px;z-index:9;padding:12px 18px;border-radius:var(--radius-control);' +
      'background:rgba(38,14,19,.96);border:1px solid var(--color-dangerBorder);color:var(--color-dangerText);font:600 15px/20px Figtree">' +
      esc(appState.error) + '</div>'
    );
  }

  // Unsupported TV screen (Q2: Tizen < 6.0 / Chrome < 76 / missing WebAssembly or CSPRNG).
  function renderUnsupportedTv() {
    return (
      '<section style="position:absolute;left:64px;right:64px;top:140px;max-width:720px">' +
      '<div style="display:flex;align-items:center;margin-bottom:24px">' + mark(40) +
      '<span style="margin-left:14px;font:700 26px/30px Figtree">Nightjar</span></div>' +
      '<div class="t-hero" style="font-size:36px;line-height:42px">' + esc(t('This TV is not supported')) + '</div>' +
      '<p class="t-body sec" style="margin-top:16px;font-size:20px;line-height:28px">' + esc(appState.unsupportedReason) + '</p>' +
      '<div style="margin-top:32px"><button class="play press fx" data-focus-id="unsupported-exit" data-action="exit-app" style="height:54px;padding:0 28px;font-size:18px">' +
      icon('exit', 22) + '<span>' + esc(t('Quit')) + '</span></button></div></section>'
    );
  }

  // Page 1: Android TV Showcase Home
  function renderHome() {
    var host = getActiveHost();
    var apps = appState.apps;
    if (apps.length === 0) {
      return (
        renderShellBar('home') +
        renderErrorBanner() +
        '<section style="position:absolute;left:64px;right:64px;top:160px;max-width:620px">' +
        '<div class="t-hero">' + esc(t('No PCs added yet.')) + '</div>' +
        '<p class="t-body sec" style="margin-top:12px;font-size:18px;line-height:26px">' +
        esc(t('Add a PC running Rubylight on your network to see your games here.')) + '</p>' +
        '<div style="margin-top:28px"><button class="play press' + (appState.focusId === 'btn-add-pc' ? ' fx' : '') +
        '" data-focus-id="btn-add-pc" data-action="open-add-pc" style="height:56px;padding:0 28px;font-size:18px">' +
        icon('plus', 22) + '<span>' + esc(t('Add PC')) + '</span></button></div></section>' +
        renderModal()
      );
    }

    var featured = getSelectedApp() || apps[0];
    var isRunning = Boolean(host && host.currentGame && host.currentGame === featured.id);
    var stageMeta = (host ? host.name : 'PC') + (isRunning ? ' · ' + t('Running') : '');
    var shelfApps = apps.slice(0, 7);

    return (
      renderShellBar('home') +
      renderErrorBanner() +
      '<section style="position:absolute;left:64px;right:64px;top:114px;height:212px;display:flex;align-items:center;justify-content:space-between">' +
      '<div style="flex:1;min-width:0;margin-right:32px">' +
      (isRunning ? '<span class="chip tint" style="margin-bottom:10px"><span class="dot"></span><span>' + esc(t('Running')) + '</span></span>' : '') +
      '<div class="t-hero" style="font-size:42px;line-height:48px">' + esc(featured.title) + '</div>' +
      '<div class="t-body sec" style="margin-top:8px;font-size:18px">' + esc(stageMeta) + '</div>' +
      '<div class="nj-flex-row" style="margin-top:22px">' +
      '<button class="play press' + (appState.focusId === 'stage-play' ? ' fx' : '') +
      '" data-focus-id="stage-play" data-action="launch-selected" style="height:52px;min-width:190px;font-size:18px;padding:0 26px">' +
      icon('play', 22) + '<span>' + esc(isRunning ? t('Resume') : t('Play')) + '</span></button>' +
      '<button class="ctl press' + (appState.focusId === 'stage-details' ? ' fx' : '') +
      '" data-focus-id="stage-details" data-nav="game" style="height:52px;font-size:16px;padding:0 22px">' +
      icon('more', 20) + '<span>' + esc(t('Details')) + '</span></button>' +
      '</div></div>' +
      '<div style="flex:none;width:440px;height:210px;border-radius:var(--radius-panel);overflow:hidden;position:relative;background:' + tileFill(featured.title) + '">' +
      (featured.coverUrl
        ? '<img src="' + esc(featured.coverUrl) + '" alt="" style="width:100%;height:100%;object-fit:cover">'
        : '<i class="disc" style="width:240px;height:240px;right:32px;top:24px"></i>') +
      '<div class="lip"></div></div></section>' +
      '<section style="position:absolute;left:64px;right:64px;top:352px">' +
      '<div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:14px">' +
      '<h2 class="t-section" style="font-size:20px">' + esc(t('Library')) + '</h2>' +
      '<button class="t-sub sec press" data-nav="apps" style="padding:4px 8px">' + esc(t('All games')) + ' ›</button></div>' +
      '<div style="display:flex;align-items:flex-start">' +
      shelfApps.map(function (g, i) {
        var fid = 'item-' + i;
        return coverCard(g, {
          w: 142,
          focused: appState.focusId === fid,
          focusId: fid,
          action: 'pick-home-' + i,
          running: Boolean(host && host.currentGame === g.id),
          wrapStyle: i > 0 ? 'margin-left:22px;' : '',
        });
      }).join('') +
      '</div></section>' +
      '<footer class="nj-flex-row nj-flex-row-lg" style="position:absolute;left:64px;bottom:36px">' +
      hint(t('OK'), isRunning ? t('Resume') : t('Play')) +
      hint(t('Back'), t('Quit')) +
      '</footer>' +
      renderModal()
    );
  }

  // Page 2: PCs (unified ShellBar + saved & auto-discovered PCs + Remove PC + Add PC)
  function renderPcs() {
    var hosts = appState.hosts;
    var discovered = appState.discoveredHosts;
    var focusedHost = hosts[appState.activeHostIndex] || null;
    var cards = hosts.map(function (pc, i) {
      var fid = 'pc-' + i;
      var isFx = appState.focusId === fid;
      return (
        '<button class="group press ' + (isFx ? 'fx' : '') + '" data-focus-id="' + fid + '" data-action="open-pc-' + i +
        '" style="flex:0 0 258px;border-radius:var(--radius-panel);background:var(--tint-groupOnSky-fill);text-align:center;' +
        (i > 0 ? 'margin-left:20px;' : '') +
        (isFx ? 'transform:scale(var(--focus-scaleControl));z-index:3;' : '') + '">' +
        '<div style="display:flex;flex-direction:column;align-items:center;padding:26px 16px 24px;' +
        (pc.state === 'offline' && !isFx ? 'opacity:.85' : '') + '">' +
        pcScreen(pc.name, pc.state || 'online', 184) +
        '<div class="t-section" style="margin-top:18px;white-space:nowrap">' + esc(pc.name) + '</div>' +
        '<div class="t-body ' + (pc.state === 'online' ? '' : 'sec') + ' num" style="display:flex;align-items:center;margin-top:4px;white-space:nowrap">' +
        (pc.state === 'online' ? '<span class="dot" style="margin-right:8px"></span>' : pc.state === 'offline' ? '<span class="dot off" style="margin-right:8px"></span>' : '<span style="margin-right:8px">' + icon('lock', 15) + '</span>') +
        esc(pc.sub || t('Online')) + '</div></div></button>'
      );
    }).join('');

    var discCards = discovered.map(function (pc, i) {
      var fid = 'disc-' + i;
      var isFx = appState.focusId === fid;
      var marginLeft = hosts.length > 0 || i > 0 ? 'margin-left:20px;' : '';
      return (
        '<button class="group press ' + (isFx ? 'fx' : '') + '" data-focus-id="' + fid + '" data-action="pair-disc-' + i +
        '" style="flex:0 0 258px;border-radius:var(--radius-panel);background:var(--tint-groupOnSky-fill);text-align:center;' +
        marginLeft +
        (isFx ? 'transform:scale(var(--focus-scaleControl));z-index:3;' : '') + '">' +
        '<div style="display:flex;flex-direction:column;align-items:center;padding:26px 16px 24px">' +
        pcScreen(pc.name, 'unpaired', 184) +
        '<div class="t-section" style="margin-top:18px;white-space:nowrap">' + esc(pc.name) + '</div>' +
        '<div class="t-body sec num" style="display:flex;align-items:center;margin-top:4px;white-space:nowrap">' +
        '<span style="margin-right:8px">' + icon('lock', 15) + '</span>' + esc(pc.host) + '</div></div></button>'
      );
    }).join('');

    var bodyHtml = '';
    var heading = focusedHost ? focusedHost.name : t('PCs');
    var hintHtml = '';

    if (hosts.length > 0) {
      hintHtml =
        '<div class="nj-flex-row nj-flex-row-lg" style="margin-top:12px">' +
        hint(t('OK'), focusedHost && focusedHost.state === 'unpaired' ? t('Pair') : t('Open')) +
        hint(t('Back'), t('Games')) + '</div>';
      var removeBtn =
        '<div class="nj-flex-row" style="margin-top:26px">' +
        '<button class="ctl press' + (appState.focusId === 'btn-search-again' ? ' fx' : '') +
        '" data-focus-id="btn-search-again" data-action="search-lan" style="height:48px;padding:0 22px;font-size:16px">' +
        icon('wifi', 18) + '<span>' + esc(t('Search again')) + '</span></button>' +
        (focusedHost && !previewMode
          ? '<button class="ctl danger press' + (appState.focusId === 'btn-remove-pc' ? ' fx' : '') +
            '" data-focus-id="btn-remove-pc" data-action="ask-remove-pc" style="height:48px;padding:0 22px;font-size:16px">' +
            icon('trash', 18) + '<span>' + esc(t('Remove PC')) + '</span></button>'
          : '') +
        '</div>';
      bodyHtml =
        '<div style="display:flex;margin-top:34px;align-items:stretch">' + cards + discCards + '</div>' +
        removeBtn;
    } else if (discovered.length > 0) {
      var activeDisc = discovered[0];
      if (/^disc-(\d+)$/.test(appState.focusId) && discovered[Number(RegExp.$1)]) {
        activeDisc = discovered[Number(RegExp.$1)];
      }
      heading = activeDisc ? activeDisc.name : t('PCs');
      hintHtml =
        '<div class="nj-flex-row nj-flex-row-lg" style="margin-top:12px">' +
        hint(t('OK'), t('Pair')) + hint(t('Back'), t('Quit')) + '</div>';
      bodyHtml =
        '<div style="display:flex;margin-top:28px;align-items:stretch">' + discCards + '</div>' +
        '<div class="nj-flex-row" style="margin-top:28px">' +
        '<button class="ctl press' + (appState.focusId === 'btn-search-again' ? ' fx' : '') +
        '" data-focus-id="btn-search-again" data-action="search-lan" style="height:48px;padding:0 22px;font-size:16px">' +
        icon('wifi', 18) + '<span>' + esc(t('Search again')) + '</span></button>' +
        '<button class="ctl press' + (appState.focusId === 'btn-enter-address' ? ' fx' : '') +
        '" data-focus-id="btn-enter-address" data-action="open-add-pc" style="height:48px;padding:0 22px;font-size:16px">' +
        icon('plus', 18) + '<span>' + esc(t('Enter address')) + '</span></button></div>';
    } else if (appState.discoveryState === 'searching') {
      heading = t('Searching for PCs…');
      bodyHtml =
        '<div style="margin-top:20px"><p class="t-body sec" style="font-size:18px;max-width:600px">' +
        esc(t('Looking for other PCs on this network')) + '</p>' +
        '<div class="nj-flex-row" style="margin-top:24px">' +
        '<button class="ctl press' + (appState.focusId === 'btn-enter-address' ? ' fx' : '') +
        '" data-focus-id="btn-enter-address" data-action="open-add-pc" style="height:54px;padding:0 26px;font-size:18px">' +
        icon('plus', 20) + '<span>' + esc(t('Enter address')) + '</span></button></div></div>';
    } else {
      heading = t('No PC found yet');
      bodyHtml =
        '<div style="margin-top:20px"><p class="t-body sec" style="font-size:18px;max-width:640px">' +
        esc(t('Is Rubylight running on your PC? Both have to be in the same network.')) + '</p>' +
        '<div class="nj-flex-row" style="margin-top:26px">' +
        '<button class="play press' + (appState.focusId === 'btn-search-again' ? ' fx' : '') +
        '" data-focus-id="btn-search-again" data-action="search-lan" style="height:54px;padding:0 28px;font-size:18px">' +
        icon('wifi', 20) + '<span>' + esc(t('Search again')) + '</span></button>' +
        '<button class="ctl press' + (appState.focusId === 'btn-enter-address' ? ' fx' : '') +
        '" data-focus-id="btn-enter-address" data-action="open-add-pc" style="height:54px;padding:0 26px;font-size:18px">' +
        icon('plus', 20) + '<span>' + esc(t('Enter address')) + '</span></button></div></div>';
    }

    return (
      renderShellBar('pcs') +
      renderErrorBanner() +
      '<section style="position:absolute;left:64px;right:64px;top:120px">' +
      '<div class="t-hero" style="font-size:34px;line-height:40px">' + esc(heading) + '</div>' +
      hintHtml +
      bodyHtml +
      '</section>' +
      renderModal()
    );
  }

  // Page 3: All Games / Library grid (supports >14 games via 14-item pages)
  function renderApps() {
    var host = getActiveHost();
    var apps = appState.apps;
    var pageSize = 14;
    var totalPages = Math.max(1, Math.ceil(apps.length / pageSize));
    if (appState.appsPage >= totalPages) appState.appsPage = totalPages - 1;
    if (appState.appsPage < 0) appState.appsPage = 0;
    var start = appState.appsPage * pageSize;
    var pageApps = apps.slice(start, start + pageSize);
    var focused = getSelectedApp() || { title: t('Library') };

    var row1 = pageApps.slice(0, 7);
    var row2 = pageApps.slice(7, 14);
    function renderRow(items, rowOffset) {
      return (
        '<div style="display:flex;align-items:flex-start;' + (rowOffset > 0 ? 'margin-top:18px;' : '') + '">' +
        items.map(function (g, col) {
          var globalIdx = start + rowOffset + col;
          var fid = 'app-' + globalIdx;
          return coverCard(g, {
            w: 140,
            focused: appState.focusId === fid,
            focusId: fid,
            action: 'launch-app-' + globalIdx,
            running: Boolean(host && host.currentGame === g.id),
            wrapStyle: col > 0 ? 'margin-left:28px;' : '',
          });
        }).join('') +
        '</div>'
      );
    }

    var pagerHtml = totalPages > 1
      ? '<div class="nj-flex-row" style="align-items:center">' +
        '<button class="ctl press' + (appState.focusId === 'apps-prev' ? ' fx' : '') +
        '" data-focus-id="apps-prev" data-action="apps-prev" style="height:40px;min-height:40px;padding:0 14px;font-size:14px">' +
        icon('left', 16, 2.2) + '</button>' +
        '<span class="t-sub sec num">' + (appState.appsPage + 1) + ' / ' + totalPages + '</span>' +
        '<button class="ctl press' + (appState.focusId === 'apps-next' ? ' fx' : '') +
        '" data-focus-id="apps-next" data-action="apps-next" style="height:40px;min-height:40px;padding:0 14px;font-size:14px">' +
        icon('right', 16, 2.2) + '</button></div>'
      : '';

    return (
      renderShellBar('home') +
      renderErrorBanner() +
      '<section style="position:absolute;left:64px;right:64px;top:114px">' +
      '<div style="display:flex;align-items:center;justify-content:space-between">' +
      '<div><div class="t-hero" style="font-size:32px;line-height:38px">' + esc(focused.title) + '</div>' +
      '<div class="nj-flex-row nj-flex-row-lg" style="margin-top:10px">' +
      hint(t('OK'), t('Play')) + hint(t('Back'), t('Games')) + '</div></div>' +
      pagerHtml + '</div>' +
      '<div style="margin-top:24px">' +
      renderRow(row1, 0) +
      (row2.length > 0 ? renderRow(row2, 7) : '') +
      '</div></section>' +
      renderModal()
    );
  }

  // Page 4: Game Details (only real working actions: Play/Resume, Quit game, Stream settings)
  function renderGame() {
    var host = getActiveHost();
    var g = getSelectedApp() || { id: 2, title: 'Racing Game' };
    var isRunning = Boolean(host && host.currentGame === g.id);
    var s = appState.settings;
    var summary = s.resolution + ', ' + s.fps + ' FPS, ' + (s.autoBitrate ? t('Automatic bitrate') : s.bitrateMbps + ' Mbps');
    return (
      renderShellBar('home') +
      renderErrorBanner() +
      '<section style="position:absolute;left:64px;right:64px;top:128px;display:flex;align-items:flex-start">' +
      coverCard(g, { w: 168, showTitle: false, running: isRunning, wrapStyle: 'margin-right:36px;' }) +
      '<div style="flex:1;min-width:0">' +
      '<div class="nj-flex-row nj-flex-row-sm">' +
      (isRunning ? '<span class="chip tint" style="height:34px;font-size:15px;padding:0 14px"><span class="dot"></span><span>' + esc(t('Running')) + '</span></span>' : '') +
      '<span class="chip tint" style="height:34px;font-size:15px;padding:0 14px">' + esc(host ? host.name : 'PC') + '</span></div>' +
      '<div class="t-hero" style="margin-top:14px">' + esc(g.title) + '</div>' +
      '<div class="nj-flex-row" style="margin-top:26px">' +
      '<button class="play press' + (appState.focusId === 'game-play' ? ' fx' : '') +
      '" data-focus-id="game-play" data-action="launch-selected" style="height:56px;min-width:220px;font-size:19px;padding:0 30px">' +
      icon('play', 24) + '<span>' + esc(isRunning ? t('Resume') : t('Play')) + '</span></button>' +
      '<button class="ctl danger press' + (appState.focusId === 'game-quit' ? ' fx' : '') +
      '" data-focus-id="game-quit" data-action="quit-game" style="height:56px;font-size:17px;padding:0 24px">' +
      icon('power', 20) + '<span>' + esc(t('Quit game')) + '</span></button></div>' +
      '<div class="group" style="margin-top:28px;background:var(--tint-groupOnArt-fill)">' +
      row(t('Stream settings'), {
        sub: summary,
        chev: true,
        focusId: 'game-settings',
        action: 'go-settings',
        cls: appState.focusId === 'game-settings' ? 'fx' : '',
        style: 'min-height:62px;padding:10px 20px',
      }) +
      '</div></div></section>' +
      renderModal()
    );
  }

  // Page 5: Settings (3 real working categories: Video, Audio, Streaming)
  function renderSettings() {
    var s = appState.settings;
    var cats = [
      ['video', t('Video')],
      ['speaker', t('Audio')],
      ['stream', t('Streaming')],
    ];
    var delayLabel = s.delayMode === 'ultra-low' ? t('Lowest delay') : t('Safe delay');
    var audioLabel =
      s.audioChannels === '7.1 surround'
        ? t('7.1 surround')
        : s.audioChannels === '5.1 surround'
          ? t('5.1 surround')
          : t('Stereo');
    var codecLabel = s.codec === 'Automatic' ? t('Automatic') : s.codec;

    var panelTitle = cats[appState.settingsCat] ? cats[appState.settingsCat][1] : t('Video');
    var panelBody = '';
    if (appState.settingsCat === 0) {
      panelBody =
        '<div class="group" style="margin-top:14px;background:var(--tint-group-fill)">' +
        row(t('Delay mode'), { right: dd(delayLabel, appState.focusId === 'set-delay', 'set-delay', 'toggle-delay') }) +
        row(t('Resolution'), { right: dd(s.resolution, appState.focusId === 'set-res', 'set-res', 'toggle-res') }) +
        row(t('Frame rate'), { right: dd(s.fps + ' FPS', appState.focusId === 'set-fps', 'set-fps', 'toggle-fps') }) +
        row(t('HDR'), { focusId: 'set-hdr', action: 'toggle-hdr', right: sw(s.hdr, appState.focusId === 'set-hdr') }) +
        row(t('Codec'), { right: dd(codecLabel, appState.focusId === 'set-codec', 'set-codec', 'toggle-codec') }) +
        '</div>';
    } else if (appState.settingsCat === 1) {
      panelBody =
        '<div class="group" style="margin-top:14px;background:var(--tint-group-fill)">' +
        row(t('Audio'), { right: dd(audioLabel, appState.focusId === 'set-audio', 'set-audio', 'toggle-audio') }) +
        '</div>';
    } else {
      panelBody =
        '<div class="group" style="margin-top:14px;background:var(--tint-group-fill)">' +
        row(t('Automatic bitrate'), {
          sub: s.autoBitrate ? t('Automatic') : s.bitrateMbps + ' Mbps',
          focusId: 'set-bitrate',
          action: 'toggle-bitrate',
          right: sw(s.autoBitrate, appState.focusId === 'set-bitrate'),
        }) +
        row(t('Bitrate'), {
          right: dd(s.bitrateMbps + ' Mbps', appState.focusId === 'set-bitrate-step', 'set-bitrate-step', 'cycle-bitrate'),
        }) +
        row(t('Performance overlay'), {
          focusId: 'set-stats',
          action: 'toggle-stats',
          right: sw(s.showStats, appState.focusId === 'set-stats'),
        }) +
        '</div>';
    }

    return (
      renderShellBar('settings') +
      renderErrorBanner() +
      '<div style="position:absolute;left:64px;top:114px;width:232px" class="group"><div style="padding:6px">' +
      cats.map(function (c, i) {
        var on = i === appState.settingsCat;
        var fid = 'cat-' + i;
        return (
          '<button class="press' + (appState.focusId === fid ? ' fx' : '') + '" data-focus-id="' + fid + '" data-action="cat-' + i +
          '" style="width:100%;height:46px;display:flex;align-items:center;padding:0 12px;border-radius:var(--radius-control);font:' +
          (on ? 600 : 400) + ' 15px/20px Figtree;' +
          (on ? 'background:var(--tint-selected-fill);color:var(--color-onSelected);box-shadow:inset 0 0 0 1px var(--tint-selected-rimTop)' : 'color:var(--color-label)') +
          '">' + icon(c[0], 20) + '<span style="margin-left:12px">' + esc(c[1]) + '</span></button>'
        );
      }).join('') + '</div></div>' +
      '<section style="position:absolute;left:328px;top:110px;right:64px">' +
      '<div class="t-large">' + esc(panelTitle) + '</div>' +
      panelBody +
      '</section>' +
      renderModal()
    );
  }

  // Page 6: Stream — transparent over live <video> (gradient ONLY in ?preview=1).
  // No live numbers unless the player turned on Performance overlay; HUD shows REAL stats.
  function renderStream() {
    var s = appState.settings;
    var g = getSelectedApp() || { title: 'Racing Game' };
    var st = appState.streamStats;
    var fpsText = st && st.fps_measured > 0 ? st.fps_measured.toFixed(1) + ' FPS' : s.fps + ' FPS';
    var codecText = appState.activeCodecName || (s.codec === 'Automatic' ? 'HEVC' : s.codec);
    var driftText = st && typeof st.av_drift_ms === 'number' ? Math.round(Math.abs(st.av_drift_ms)) + ' ms' : '--';
    var framesText = st && typeof st.video_frames_decoded === 'number' ? st.video_frames_decoded + ' f' : '';

    var hud = s.showStats
      ? '<div data-hud="stats" style="position:absolute;left:64px;top:36px;border-radius:var(--radius-control);height:36px;background:var(--surface-hud-fill);box-shadow:inset 0 0 0 1px var(--surface-hud-rim)">' +
        '<div class="num" style="display:flex;align-items:center;height:36px;padding:0 14px;font:600 15px/20px Figtree"><span class="dot" style="margin-right:9px"></span>' +
        esc(fpsText) + '<span style="opacity:.5;margin:0 8px">·</span>' + esc(driftText) +
        '<span style="opacity:.5;margin:0 8px">·</span>' + esc(codecText) +
        (s.hdr ? ' HDR' : '') +
        (framesText ? '<span style="opacity:.5;margin:0 8px">·</span>' + esc(framesText) : '') +
        '</div></div>'
      : '';

    var codecBanner = appState.codecNoticeVisible && appState.codecNotice
      ? '<div data-notice="codec" style="position:absolute;left:64px;bottom:36px;border-radius:var(--radius-control);padding:10px 16px;background:var(--surface-hud-fill);box-shadow:inset 0 0 0 1px var(--surface-hud-rim);font:600 15px/20px Figtree">' +
        esc(appState.codecNotice) + '</div>'
      : '';

    var audioLabel =
      s.audioChannels === '7.1 surround'
        ? t('7.1 surround')
        : s.audioChannels === '5.1 surround'
          ? t('5.1 surround')
          : t('Stereo');

    var overlay = appState.streamOverlayOpen
      ? glass(
          'menu',
          { style: 'position:absolute;right:64px;top:36px;bottom:36px;width:440px;border-radius:var(--radius-control)' },
          '<div style="height:648px;display:flex;flex-direction:column;padding:20px">' +
            '<div style="display:flex;align-items:center">' +
            coverCard(g, { w: 42, showTitle: false, style: 'border-radius:9px', wrapStyle: 'margin-right:14px;' }) +
            '<div style="flex:1;min-width:0;margin-right:10px"><div class="t-title">' + esc(g.title) + '</div>' +
            '<div class="t-sub sec num" style="font-size:14px">' + esc(s.resolution) + ' · ' + s.fps + ' FPS</div></div>' +
            '<button class="ctl round press' + (appState.focusId === 'ov-close' ? ' fx' : '') + '" data-focus-id="ov-close" data-action="close-overlay" style="width:46px;min-height:46px;height:46px">' + icon('x', 20, 2.2) + '</button></div>' +
            (appState.codecNotice
              ? '<div class="t-sub sec" style="margin-top:14px;padding:10px 12px;border-radius:var(--radius-control);background:var(--surface-controlCenter-card-fill)">' +
                esc(appState.codecNotice) + '</div>'
              : '') +
            '<div class="nj-flex-col" style="margin-top:16px">' +
            streamCard('bars', t('Performance overlay'), s.showStats ? t('On') : t('Off'), s.showStats, 'ov-stats', 'toggle-stats') +
            streamCard('speaker', t('Audio'), audioLabel, true, 'ov-audio', 'toggle-audio') +
            streamCard('refresh', t('Request keyframe'), codecText, false, 'ov-idr', 'request-idr') +
            '</div>' +
            '<div class="nj-flex-col" style="margin-top:auto">' +
            '<button class="play press' + (appState.focusId === 'ov-return' ? ' fx' : '') + '" data-focus-id="ov-return" data-action="close-overlay" style="width:100%;height:50px">' + esc(t('Return to stream')) + '</button>' +
            '<div class="nj-flex-row">' +
            '<button class="ctl press' + (appState.focusId === 'ov-disconnect' ? ' fx' : '') + '" data-focus-id="ov-disconnect" data-action="disconnect" style="flex:1;height:48px">' + icon('exit', 20) + '<span>' + esc(t('Leave')) + '</span></button>' +
            '<button class="ctl press' + (appState.focusId === 'ov-quit' ? ' fx' : '') + '" data-focus-id="ov-quit" data-action="quit-game" style="flex:1;height:48px;color:var(--color-dangerText);background:var(--color-dangerSoftFill);box-shadow:inset 0 0 0 1.5px var(--color-dangerBorder)">' + icon('power', 20) + '<span>' + esc(t('Quit game')) + '</span></button>' +
            '</div></div></div>',
        )
      : '';

    var bgStyle = appState.streamActive && !previewMode
      ? 'background:transparent'
      : 'background:radial-gradient(circle at 30% 40%, #24213a 0%, #0d0c14 70%)';

    return (
      '<div class="stream-root" style="position:absolute;top:0;right:0;bottom:0;left:0;' + bgStyle + '">' +
      hud + codecBanner + overlay + '</div>'
    );
  }

  function streamCard(ic, title, sub, on, focusId, action) {
    var fx = appState.focusId === focusId;
    return (
      '<button class="ctl press ' + (fx ? 'fx' : '') + '" data-focus-id="' + focusId + '"' +
      (action ? ' data-action="' + action + '"' : '') +
      ' style="width:100%;justify-content:flex-start;height:66px;border-radius:var(--radius-control);padding:0 14px;text-align:left;' +
      (on ? 'background:var(--surface-controlCenter-card-fillOn);border:1px solid var(--surface-controlCenter-card-rimOn)' : 'background:var(--surface-controlCenter-card-fill);border:1px solid var(--surface-controlCenter-card-rim)') +
      '"><span style="color:' + (on ? 'var(--color-moonInk)' : 'var(--color-label)') + ';display:grid;place-items:center">' + icon(ic, 22) + '</span>' +
      '<span style="flex:1;min-width:0;display:flex;flex-direction:column;margin-left:12px"><span style="font:600 15px/19px Figtree">' + esc(title) +
      '</span><span class="sec" style="font:400 13px/16px Figtree;margin-top:2px">' + esc(sub) + '</span></span>' + icon('right', 16) + '</button>'
    );
  }

  var ADDR_KEYS = [
    '1', '2', '3', '⌫',
    '4', '5', '6', '.',
    '7', '8', '9', ':',
    'Clear', '0', 'Pair',
  ];

  function renderModal() {
    if (!appState.modal) return '';

    if (appState.modal === 'exit-confirm') {
      return (
        '<div style="position:absolute;top:0;right:0;bottom:0;left:0;background:rgba(0,0,0,.72);z-index:20;display:grid;place-items:center">' +
        glass(
          'panel',
          { style: 'width:460px;border-radius:var(--radius-sheet);padding:28px 30px;text-align:center' },
          '<div class="t-title" style="font-size:24px">' + esc(t('Quit Nightjar?')) + '</div>' +
          '<div class="t-sub sec" style="margin-top:10px">' + esc(t('Press Quit to close Nightjar and return to Samsung TV.')) + '</div>' +
          '<div class="nj-flex-row" style="justify-content:center;margin-top:24px">' +
          '<button class="play press' + (appState.focusId === 'exit-stay' ? ' fx' : '') + '" data-focus-id="exit-stay" data-action="exit-stay" style="height:48px;min-width:130px;padding:0 24px">' + esc(t('Stay')) + '</button>' +
          '<button class="ctl danger press' + (appState.focusId === 'exit-quit' ? ' fx' : '') + '" data-focus-id="exit-quit" data-action="exit-app" style="height:48px;min-width:130px;padding:0 24px">' + esc(t('Quit')) + '</button>' +
          '</div>',
        ) + '</div>'
      );
    }

    if (appState.modal === 'remove-pc') {
      var victim = appState.hosts[appState.removePcIndex];
      var victimName = victim ? victim.name : 'PC';
      return (
        '<div style="position:absolute;top:0;right:0;bottom:0;left:0;background:rgba(0,0,0,.72);z-index:20;display:grid;place-items:center">' +
        glass(
          'panel',
          { style: 'width:480px;border-radius:var(--radius-sheet);padding:28px 30px;text-align:center' },
          '<div class="t-title" style="font-size:24px">' + esc(t('Remove PC')) + '</div>' +
          '<div class="t-sub sec" style="margin-top:10px">' + esc(victimName) + '</div>' +
          '<div class="nj-flex-row" style="justify-content:center;margin-top:24px">' +
          '<button class="ctl press' + (appState.focusId === 'remove-cancel' ? ' fx' : '') + '" data-focus-id="remove-cancel" data-action="remove-cancel" style="height:48px;min-width:130px;padding:0 24px">' + esc(t('Cancel')) + '</button>' +
          '<button class="ctl danger press' + (appState.focusId === 'remove-confirm' ? ' fx' : '') + '" data-focus-id="remove-confirm" data-action="remove-confirm" style="height:48px;min-width:130px;padding:0 24px">' + esc(t('Remove')) + '</button>' +
          '</div>',
        ) + '</div>'
      );
    }

    if (appState.modal === 'pair-pin') {
      var pcLabel = appState.pendingPc ? (appState.pendingPc.name || appState.pendingPc.host) : 'PC';
      return (
        '<div style="position:absolute;top:0;right:0;bottom:0;left:0;background:rgba(0,0,0,.72);z-index:20;display:grid;place-items:center">' +
        glass(
          'panel',
          { style: 'width:520px;border-radius:var(--radius-sheet);padding:28px 30px;text-align:center' },
          '<div class="t-title" style="font-size:24px">' + esc(t('Pair')) + ' · ' + esc(pcLabel) + '</div>' +
          '<div class="t-sub sec" style="margin-top:8px">' + esc(t('Enter this code on your PC.')) + '</div>' +
          '<div class="num" style="margin-top:20px;padding:18px 20px;border-radius:var(--radius-control);background:var(--tint-control-fill);font:700 42px/48px Figtree;letter-spacing:.38em;color:var(--color-label)">' +
          esc(appState.pinInput || '····') + '</div>' +
          (appState.modalError ? '<div style="margin-top:12px;color:var(--color-dangerText);font:600 15px/20px Figtree">' + esc(appState.modalError) + '</div>' : '') +
          (appState.modalBusy ? '<div class="t-sub sec" style="margin-top:12px">' + esc(t('Waiting for the PC…')) + '</div>' : '') +
          '<div class="nj-flex-row" style="justify-content:center;margin-top:22px">' +
          (!appState.modalBusy
            ? '<button class="play press' + (appState.focusId === 'pair-retry' ? ' fx' : '') + '" data-focus-id="pair-retry" data-action="pair-retry" style="height:48px;padding:0 24px">' + esc(t('Try again')) + '</button>'
            : '') +
          '<button class="ctl press' + (appState.focusId === 'pair-cancel' ? ' fx' : '') + '" data-focus-id="pair-cancel" data-action="pair-cancel" style="height:48px;padding:0 24px">' + esc(t('Cancel')) + '</button>' +
          '</div>',
        ) + '</div>'
      );
    }

    var valueText = appState.addressInput || t('Address');
    return (
      '<div style="position:absolute;top:0;right:0;bottom:0;left:0;background:rgba(0,0,0,.72);z-index:20;display:grid;place-items:center">' +
      glass(
        'panel',
        { style: 'width:480px;border-radius:var(--radius-sheet);padding:26px 28px' },
        '<div class="t-title" style="font-size:24px">' + esc(t('Enter address')) + '</div>' +
        '<div class="t-sub sec" style="margin-top:6px">' + esc(t('Use remote number keys or arrows, or paste https://host:47990.')) + '</div>' +
        '<div class="num" style="margin-top:16px;padding:14px 18px;border-radius:var(--radius-control);background:var(--tint-control-fill);font:600 22px/28px Figtree;letter-spacing:.02em;color:' +
        (appState.addressInput ? 'var(--color-label)' : 'var(--color-labelSecondary)') + '">' +
        esc(valueText) + '</div>' +
        (appState.modalError ? '<div style="margin-top:10px;color:var(--color-dangerText);font:600 14px/19px Figtree">' + esc(appState.modalError) + '</div>' : '') +
        '<div style="display:grid;grid-template-columns:repeat(4,1fr);grid-gap:8px;margin-top:18px">' +
        ADDR_KEYS.map(function (k, idx) {
          var fid = 'key-' + idx;
          var isPrimary = k === 'Pair';
          var label = k === 'Clear' ? t('Clear') : k === 'Pair' ? t('Pair') : k;
          var span = isPrimary ? 'grid-column:span 2;' : '';
          var cls = (isPrimary ? 'play' : 'ctl') + ' press' + (appState.focusId === fid ? ' fx' : '');
          return '<button class="' + cls + '" data-focus-id="' + fid + '" data-action="modal-key-' + idx +
            '" style="height:48px;min-height:48px;padding:0 8px;font-size:16px;' + span + '">' + esc(label) + '</button>';
        }).join('') +
        '</div>' +
        '<div class="nj-flex-row nj-flex-row-lg" style="margin-top:16px">' + hint(t('OK'), t('Select')) + hint(t('Back'), t('Cancel')) + '</div>',
      ) + '</div>'
    );
  }

  // Deterministic 2D focus grid per screen/modal so Arrows + OK reach every control.
  function focusRows() {
    if (appState.unsupportedReason) {
      return [['unsupported-exit']];
    }
    if (appState.modal === 'exit-confirm') {
      return [['exit-stay', 'exit-quit']];
    }
    if (appState.modal === 'remove-pc') {
      return [['remove-cancel', 'remove-confirm']];
    }
    if (appState.modal === 'add-pc') {
      return [
        ['key-0', 'key-1', 'key-2', 'key-3'],
        ['key-4', 'key-5', 'key-6', 'key-7'],
        ['key-8', 'key-9', 'key-10', 'key-11'],
        ['key-12', 'key-13', 'key-14'],
      ];
    }
    if (appState.modal === 'pair-pin') {
      return [appState.modalBusy ? ['pair-cancel'] : ['pair-retry', 'pair-cancel']];
    }
    var hasGames = appState.apps.length > 0 || previewMode;
    var topBar = [];
    if (hasGames || appState.page === 'home') topBar.push('nav-games');
    topBar.push('nav-pcs', 'nav-settings');
    if (getActiveHost()) topBar.push('nav-pc-pill');
    topBar.push(appState.page === 'pcs' ? 'btn-add-pc' : 'nav-search');

    if (appState.page === 'home') {
      if (appState.apps.length === 0) return [topBar, ['btn-add-pc']];
      var shelf = appState.apps.slice(0, 7).map(function (_g, i) { return 'item-' + i; });
      return [topBar, ['stage-play', 'stage-details'], shelf];
    }
    if (appState.page === 'pcs') {
      if (appState.hosts.length > 0) {
        var rowCards = appState.hosts.map(function (_h, i) { return 'pc-' + i; })
          .concat(appState.discoveredHosts.map(function (_d, i) { return 'disc-' + i; }));
        var actions = ['btn-search-again'];
        if (!previewMode) actions.push('btn-remove-pc');
        return [topBar, rowCards, actions];
      }
      if (appState.discoveredHosts.length > 0) {
        var discRow = appState.discoveredHosts.map(function (_d, i) { return 'disc-' + i; });
        return [topBar, discRow, ['btn-search-again', 'btn-enter-address']];
      }
      if (appState.discoveryState === 'searching') {
        return [topBar, ['btn-enter-address']];
      }
      return [topBar, ['btn-search-again', 'btn-enter-address']];
    }
    if (appState.page === 'apps') {
      var pageSize = 14;
      var totalPages = Math.max(1, Math.ceil(appState.apps.length / pageSize));
      var start = appState.appsPage * pageSize;
      var slice = appState.apps.slice(start, start + pageSize);
      var r1 = slice.slice(0, 7).map(function (_g, i) { return 'app-' + (start + i); });
      var r2 = slice.slice(7, 14).map(function (_g, i) { return 'app-' + (start + 7 + i); });
      var rows = [topBar];
      if (totalPages > 1) rows.push(['apps-prev', 'apps-next']);
      if (r1.length) rows.push(r1);
      if (r2.length) rows.push(r2);
      return rows;
    }
    if (appState.page === 'game') {
      return [topBar, ['game-play', 'game-quit'], ['game-settings']];
    }
    if (appState.page === 'settings') {
      if (appState.settingsCat === 0) {
        return [
          topBar,
          ['cat-0', 'set-delay'],
          ['cat-1', 'set-res'],
          ['cat-2', 'set-fps'],
          ['cat-2', 'set-hdr'],
          ['cat-2', 'set-codec'],
        ];
      }
      if (appState.settingsCat === 1) {
        return [
          topBar,
          ['cat-0', 'set-audio'],
          ['cat-1', 'set-audio'],
          ['cat-2', 'set-audio'],
        ];
      }
      return [
        topBar,
        ['cat-0', 'set-bitrate'],
        ['cat-1', 'set-bitrate-step'],
        ['cat-2', 'set-stats'],
      ];
    }
    if (appState.page === 'stream' && appState.streamOverlayOpen) {
      return [['ov-close'], ['ov-stats'], ['ov-audio'], ['ov-idr'], ['ov-return'], ['ov-disconnect', 'ov-quit']];
    }
    return [topBar];
  }

  function moveFocus(dir) {
    // Allow automatic page advance in Library when pressing Down at bottom or Up at top.
    if (appState.page === 'apps' && !appState.modal) {
      var pageSize = 14;
      var totalPages = Math.max(1, Math.ceil(appState.apps.length / pageSize));
      if (totalPages > 1 && /^app-(\d+)$/.test(appState.focusId)) {
        var curIdx = Number(RegExp.$1);
        var rel = curIdx - appState.appsPage * pageSize;
        if (dir === 'down' && rel >= 7 && appState.appsPage + 1 < totalPages) {
          appState.appsPage += 1;
          var nextIdx = Math.min(appState.apps.length - 1, appState.appsPage * pageSize + (rel - 7));
          appState.selectedAppIndex = nextIdx;
          appState.focusId = 'app-' + nextIdx;
          render();
          return;
        }
        if (dir === 'up' && rel < 7 && appState.appsPage > 0) {
          appState.appsPage -= 1;
          var prevIdx = appState.appsPage * pageSize + 7 + rel;
          appState.selectedAppIndex = prevIdx;
          appState.focusId = 'app-' + prevIdx;
          render();
          return;
        }
      }
    }

    var rows = focusRows().filter(function (r) { return r.length > 0; });
    if (rows.length === 0) return;
    var rIdx = 0;
    var cIdx = 0;
    var found = false;
    for (var r = 0; r < rows.length; r++) {
      var c = rows[r].indexOf(appState.focusId);
      if (c >= 0) { rIdx = r; cIdx = c; found = true; break; }
    }
    if (!found) {
      appState.focusId = rows[0][0];
    } else if (dir === 'right') {
      cIdx = Math.min(rows[rIdx].length - 1, cIdx + 1);
      appState.focusId = rows[rIdx][cIdx];
    } else if (dir === 'left') {
      cIdx = Math.max(0, cIdx - 1);
      appState.focusId = rows[rIdx][cIdx];
    } else if (dir === 'down') {
      rIdx = Math.min(rows.length - 1, rIdx + 1);
      cIdx = Math.min(rows[rIdx].length - 1, cIdx);
      appState.focusId = rows[rIdx][cIdx];
    } else if (dir === 'up') {
      rIdx = Math.max(0, rIdx - 1);
      cIdx = Math.min(rows[rIdx].length - 1, cIdx);
      appState.focusId = rows[rIdx][cIdx];
    }
    if (/^item-(\d+)$/.test(appState.focusId)) {
      appState.selectedAppIndex = Number(RegExp.$1);
    } else if (/^app-(\d+)$/.test(appState.focusId)) {
      appState.selectedAppIndex = Number(RegExp.$1);
    } else if (/^pc-(\d+)$/.test(appState.focusId)) {
      appState.activeHostIndex = Number(RegExp.$1);
    } else if (/^cat-(\d+)$/.test(appState.focusId)) {
      appState.settingsCat = Number(RegExp.$1);
    }
    render();
  }

  function activateFocused() {
    var root = document.getElementById('app');
    if (!root) return;
    var el = root.querySelector('[data-focus-id="' + appState.focusId + '"]');
    if (!el) return;
    var nav = el.getAttribute('data-nav');
    var act = el.getAttribute('data-action');
    if (nav) navigate(nav);
    else if (act) handleAction(act);
  }

  function navigate(page) {
    if (page !== 'pcs') stopAutoDiscovery();
    appState.page = page;
    appState.modal = null;
    appState.error = '';
    if (page === 'home') appState.focusId = appState.apps.length > 0 ? 'item-' + Math.min(appState.selectedAppIndex, 6) : 'btn-add-pc';
    else if (page === 'pcs') {
      if (appState.hosts.length > 0) appState.focusId = 'pc-' + appState.activeHostIndex;
      else if (appState.discoveredHosts.length > 0) appState.focusId = 'disc-0';
      else if (appState.discoveryState === 'searching') appState.focusId = 'btn-enter-address';
      else appState.focusId = 'btn-search-again';
    } else if (page === 'apps') {
      appState.appsPage = Math.floor(appState.selectedAppIndex / 14);
      appState.focusId = 'app-' + appState.selectedAppIndex;
    } else if (page === 'game') appState.focusId = 'game-play';
    else if (page === 'settings') {
      appState.focusId = appState.settingsCat === 0 ? 'set-delay' : appState.settingsCat === 1 ? 'set-audio' : 'set-bitrate';
    } else if (page === 'stream') appState.focusId = 'ov-return';
    render();
  }

  function handleAction(action) {
    var s = appState.settings;
    if (action === 'exit-stay') {
      appState.modal = null;
      appState.focusId = appState.page === 'home' && appState.apps.length > 0 ? 'item-0' : 'btn-search-again';
      render();
    } else if (action === 'exit-app') {
      if (bridge && typeof bridge.exitApp === 'function') bridge.exitApp();
      runtimeState.exitRequested = true;
    } else if (action === 'ask-remove-pc') {
      if (appState.hosts.length > 0) {
        appState.removePcIndex = appState.activeHostIndex;
        appState.modal = 'remove-pc';
        appState.focusId = 'remove-confirm';
        render();
      }
    } else if (action === 'remove-cancel') {
      appState.modal = null;
      appState.removePcIndex = -1;
      appState.focusId = 'btn-remove-pc';
      render();
    } else if (action === 'remove-confirm') {
      removeSavedPc(appState.removePcIndex);
    } else if (action === 'apps-prev') {
      if (appState.appsPage > 0) {
        appState.appsPage -= 1;
        appState.selectedAppIndex = appState.appsPage * 14;
        appState.focusId = 'app-' + appState.selectedAppIndex;
        render();
      }
    } else if (action === 'apps-next') {
      var maxPage = Math.max(0, Math.ceil(appState.apps.length / 14) - 1);
      if (appState.appsPage < maxPage) {
        appState.appsPage += 1;
        appState.selectedAppIndex = appState.appsPage * 14;
        appState.focusId = 'app-' + appState.selectedAppIndex;
        render();
      }
    } else if (action === 'open-add-pc') {
      stopAutoDiscovery();
      var prefix = bridge && typeof bridge.subnetPrefixFromIp === 'function'
        ? bridge.subnetPrefixFromIp(bridge.getLocalIp())
        : '';
      appState.modal = 'add-pc';
      appState.addressInput = prefix;
      appState.modalError = '';
      appState.focusId = 'key-5';
      render();
    } else if (action === 'search-lan') {
      startAutoDiscovery();
    } else if (/^pair-disc-(\d+)$/.test(action)) {
      var d = appState.discoveredHosts[Number(RegExp.$1)];
      if (d) {
        beginPairingPc({
          name: d.name,
          host: d.host,
          httpPort: d.httpPort,
          httpsPort: d.httpsPort,
        });
      }
    } else if (action === 'pair-retry') {
      if (appState.pendingPc) beginPairingPc(appState.pendingPc);
    } else if (action === 'pair-cancel') {
      if (workerClient) workerClient.cancelAll();
      appState.modal = null;
      appState.modalBusy = false;
      appState.pendingPc = null;
      appState.focusId = appState.discoveredHosts.length > 0 ? 'disc-0' : (appState.hosts.length > 0 ? 'pc-0' : 'btn-search-again');
      render();
    } else if (/^modal-key-(\d+)$/.test(action)) {
      var idx = Number(RegExp.$1);
      if (appState.modal === 'add-pc') {
        var k = ADDR_KEYS[idx];
        if (k === '⌫') appState.addressInput = appState.addressInput.slice(0, -1);
        else if (k === 'Clear') appState.addressInput = '';
        else if (k === 'Pair') {
          var parsed = parsePcAddress(appState.addressInput);
          if (!parsed) {
            appState.modalError = t('That address is not valid');
          } else {
            beginPairingPc(parsed);
            return;
          }
        } else {
          appState.addressInput += k;
          appState.modalError = '';
        }
        render();
      }
    } else if (/^pick-home-(\d+)$/.test(action)) {
      appState.selectedAppIndex = Number(RegExp.$1);
      var app = getSelectedApp();
      if (app) {
        var h = getActiveHost();
        launchOrResumeApp(app, Boolean(h && h.currentGame === app.id));
      }
    } else if (/^launch-app-(\d+)$/.test(action)) {
      appState.selectedAppIndex = Number(RegExp.$1);
      var a2 = getSelectedApp();
      if (a2) {
        var h2 = getActiveHost();
        launchOrResumeApp(a2, Boolean(h2 && h2.currentGame === a2.id));
      }
    } else if (action === 'launch-selected') {
      var a3 = getSelectedApp();
      if (a3) {
        var h3 = getActiveHost();
        launchOrResumeApp(a3, Boolean(h3 && h3.currentGame === a3.id));
      }
    } else if (/^open-pc-(\d+)$/.test(action)) {
      appState.activeHostIndex = Number(RegExp.$1);
      var pc = getActiveHost();
      if (pc && pc.serverCertPem) {
        refreshHostLibrary(pc).then(function () { navigate('home'); }).catch(function (err) {
          appState.error = friendlyError(err);
          render();
        });
      } else if (pc && pc.state === 'unpaired') {
        appState.modal = 'add-pc';
        appState.addressInput = pc.host || '';
        appState.focusId = 'key-5';
        render();
      } else {
        navigate('home');
      }
    } else if (action === 'toggle-delay') {
      s.delayMode = s.delayMode === 'ultra-low' ? 'low' : 'ultra-low';
      persistSettings();
      render();
    } else if (action === 'toggle-res') {
      s.resolution = s.resolution === '3840 × 2160' ? '1920 × 1080' : '3840 × 2160';
      persistSettings();
      render();
    } else if (action === 'toggle-fps') {
      s.fps = s.fps === 60 ? 120 : 60;
      persistSettings();
      render();
    } else if (action === 'toggle-hdr') {
      s.hdr = !s.hdr;
      persistSettings();
      render();
    } else if (action === 'toggle-bitrate') {
      s.autoBitrate = !s.autoBitrate;
      persistSettings();
      render();
    } else if (action === 'cycle-bitrate') {
      var steps = [10, 20, 40, 60, 80, 100];
      var nextIdx = (steps.indexOf(s.bitrateMbps) + 1) % steps.length;
      s.bitrateMbps = steps[nextIdx];
      s.autoBitrate = false;
      persistSettings();
      render();
    } else if (action === 'toggle-codec') {
      var order = ['Automatic', 'HEVC', 'AV1', 'H.264'];
      s.codec = order[(order.indexOf(s.codec) + 1) % order.length];
      persistSettings();
      render();
    } else if (action === 'toggle-audio') {
      var aOrder = ['Stereo', '5.1 surround', '7.1 surround'];
      s.audioChannels = aOrder[(aOrder.indexOf(s.audioChannels) + 1) % aOrder.length];
      persistSettings();
      render();
    } else if (action === 'toggle-stats') {
      s.showStats = !s.showStats;
      persistSettings();
      render();
    } else if (action === 'request-idr') {
      if (workerClient && appState.streamActive) {
        workerClient.requestIdr().catch(function () {});
      }
      appState.streamOverlayOpen = false;
      render();
    } else if (action === 'go-settings') {
      navigate('settings');
    } else if (action === 'close-overlay') {
      appState.streamOverlayOpen = false;
      render();
    } else if (action === 'disconnect') {
      disconnectStream('');
    } else if (action === 'quit-game') {
      quitRunningGame();
    } else if (/^cat-(\d+)$/.test(action)) {
      appState.settingsCat = Number(RegExp.$1);
      render();
    }
  }

  function render() {
    var root = document.getElementById('app');
    if (!root) return;
    applyTvScale();
    runtimeState.page = appState.page;
    runtimeState.settings = appState.settings;
    root.classList.remove('home-frame');
    if (appState.unsupportedReason) {
      root.innerHTML = renderUnsupportedTv();
    } else if (appState.page === 'home') root.innerHTML = renderHome();
    else if (appState.page === 'pcs') root.innerHTML = renderPcs();
    else if (appState.page === 'apps') root.innerHTML = renderApps();
    else if (appState.page === 'game') root.innerHTML = renderGame();
    else if (appState.page === 'settings') root.innerHTML = renderSettings();
    else if (appState.page === 'stream') root.innerHTML = renderStream();
    else root.innerHTML = renderHome();

    root.querySelectorAll('[data-nav]').forEach(function (el) {
      el.addEventListener('click', function (ev) {
        ev.preventDefault();
        navigate(el.getAttribute('data-nav'));
      });
    });
    root.querySelectorAll('[data-action]').forEach(function (el) {
      el.addEventListener('click', function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        handleAction(el.getAttribute('data-action'));
      });
    });
  }

  var lastPadBtns = 0;
  function pollMenuGamepad() {
    if (appState.streamActive && !appState.streamOverlayOpen) return;
    if (!inputApi || !navigator || typeof navigator.getGamepads !== 'function') return;
    var pads = navigator.getGamepads() || [];
    for (var i = 0; i < pads.length; i++) {
      if (!inputApi.isRealGamepad(pads[i])) continue;
      var st = inputApi.mapStandardGamepad(pads[i]);
      var pressed = st.buttons & ~lastPadBtns;
      lastPadBtns = st.buttons;
      if (pressed & inputApi.BTN.LEFT) moveFocus('left');
      else if (pressed & inputApi.BTN.RIGHT) moveFocus('right');
      else if (pressed & inputApi.BTN.UP) moveFocus('up');
      else if (pressed & inputApi.BTN.DOWN) moveFocus('down');
      else if (pressed & inputApi.BTN.A) activateFocused();
      else if (pressed & inputApi.BTN.B) handleBackKey();
      break;
    }
  }

  function handleBackKey() {
    runtimeState.backCount += 1;
    if (appState.unsupportedReason) {
      if (bridge && typeof bridge.exitApp === 'function') bridge.exitApp();
      return;
    }
    if (appState.streamStarting) {
      streamStartGen += 1;
      appState.streamStarting = false;
      setLiveVideoLayer(false);
      setScreenSaverOff(false);
      if (workerClient) workerClient.cancelAll();
      render();
    } else if (appState.modal) {
      if (appState.modal === 'pair-pin' && workerClient) {
        workerClient.cancelAll();
      }
      appState.modal = null;
      appState.modalBusy = false;
      appState.pendingPc = null;
      appState.removePcIndex = -1;
      if (appState.page === 'home') {
        appState.focusId = appState.apps.length > 0 ? 'item-0' : 'btn-add-pc';
      } else {
        appState.focusId = appState.hosts.length > 0 ? 'pc-0' : (appState.discoveredHosts.length > 0 ? 'disc-0' : 'btn-search-again');
      }
      render();
    } else if (appState.discoveryState === 'searching') {
      stopAutoDiscovery(true);
      appState.focusId = appState.discoveredHosts.length > 0 ? 'disc-0' : 'btn-search-again';
      render();
    } else if (appState.page === 'stream') {
      appState.streamOverlayOpen = !appState.streamOverlayOpen;
      if (appState.streamOverlayOpen) appState.focusId = 'ov-return';
      render();
    } else if (appState.page !== 'home' && appState.hosts.length > 0) {
      navigate('home');
    } else {
      // Samsung Seller Office requirement: Back on root screen shows Exit confirmation dialog.
      appState.modal = 'exit-confirm';
      appState.focusId = 'exit-stay';
      render();
    }
  }

  win.NightjarTizenApp = {
    navigate: navigate,
    handleAction: handleAction,
    disconnectStream: disconnectStream,
    startAutoDiscovery: startAutoDiscovery,
    stopAutoDiscovery: stopAutoDiscovery,
    parsePcAddress: parsePcAddress,
    userFacingError: userFacingError,
    friendlyError: friendlyError,
    resolveSettingsForEngine: resolveSettingsForEngine,
    getWorkerClient: function () { return workerClient; },
    getState: function () { return appState; },
    render: render,
    setPreviewData: function () {
      previewMode = true;
      appState.hosts = DEMO_PCS.slice();
      appState.apps = DEMO_APPS.slice();
      appState.selectedAppIndex = 1;
      appState.activeHostIndex = 0;
      render();
    },
  };

  function boot() {
    try {
      if (bridge) {
        runtimeState.capabilities = bridge.probeCapabilities();
        runtimeState.compatibility = bridge.checkTvCompatibility();
        runtimeState.remoteKeys = bridge.registerRemoteKeys();
        runtimeState.savedHost = bridge.loadSavedHost();
        if (runtimeState.compatibility && !runtimeState.compatibility.supported && !previewMode) {
          appState.unsupportedReason = runtimeState.compatibility.reason;
          appState.focusId = 'unsupported-exit';
        }
      }
      runtimeState.ready = true;
    } catch (err) {
      runtimeState.lastError = String(err);
    }

    document.addEventListener('keydown', function (event) {
      if (appState.streamActive && !appState.streamOverlayOpen) {
        if (bridge && bridge.isBackKeyEvent(event)) {
          event.preventDefault();
          handleBackKey();
          return;
        }
        if (inputCtrl && inputCtrl.handleKeyEvent(event, true)) {
          event.preventDefault();
        }
        return;
      }

      if (bridge && bridge.isBackKeyEvent(event)) {
        event.preventDefault();
        handleBackKey();
        return;
      }
      if (event.key === 'ArrowRight') {
        event.preventDefault();
        appState.keyPressCount += 1;
        moveFocus('right');
      } else if (event.key === 'ArrowLeft') {
        event.preventDefault();
        appState.keyPressCount += 1;
        moveFocus('left');
      } else if (event.key === 'ArrowDown') {
        event.preventDefault();
        appState.keyPressCount += 1;
        moveFocus('down');
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        appState.keyPressCount += 1;
        moveFocus('up');
      } else if (event.key === 'Enter') {
        event.preventDefault();
        appState.keyPressCount += 1;
        activateFocused();
      } else if (appState.modal === 'add-pc' && (event.key === 'Backspace' || event.keyCode === 8)) {
        event.preventDefault();
        appState.keyPressCount += 1;
        appState.addressInput = appState.addressInput.slice(0, -1);
        appState.modalError = '';
        render();
      } else if (appState.modal === 'add-pc' && ((event.keyCode >= 48 && event.keyCode <= 57) || (event.keyCode >= 96 && event.keyCode <= 105))) {
        event.preventDefault();
        appState.keyPressCount += 1;
        var digit = event.keyCode >= 96 ? String(event.keyCode - 96) : String(event.keyCode - 48);
        appState.addressInput += digit;
        appState.modalError = '';
        render();
      } else if (appState.modal === 'add-pc' && event.key && event.key.length === 1 && !event.ctrlKey && !event.metaKey) {
        event.preventDefault();
        appState.keyPressCount += 1;
        appState.addressInput += event.key;
        appState.modalError = '';
        render();
      }
    });

    document.addEventListener('paste', function (event) {
      if (appState.modal === 'add-pc' && event.clipboardData) {
        var text = event.clipboardData.getData('text');
        if (text) {
          event.preventDefault();
          appState.addressInput = text.trim();
          appState.modalError = '';
          render();
        }
      }
    });

    document.addEventListener('keyup', function (event) {
      if (appState.streamActive && !appState.streamOverlayOpen && inputCtrl) {
        inputCtrl.handleKeyEvent(event, false);
      }
    });

    document.addEventListener('visibilitychange', function () {
      runtimeState.visibility = document.visibilityState;
      if (appState.streamActive && workerClient) {
        if (document.visibilityState === 'hidden') {
          setScreenSaverOff(false);
          workerClient.pauseStream().catch(function () {});
          if (inputCtrl) inputCtrl.setPaused(true);
        } else {
          workerClient
            .resumeStream()
            .then(function () {
              if (appState.streamActive) setScreenSaverOff(true);
            })
            .catch(function (err) {
              if (appState.streamActive) {
                disconnectStream(friendlyError(err, t('Could not resume the stream.')));
              }
            });
          if (inputCtrl) inputCtrl.setPaused(false);
        }
      }
    });

    setInterval(pollMenuGamepad, 50);
    win.addEventListener('resize', applyTvScale);
    render();
    if (!appState.unsupportedReason && !previewMode && appState.hosts.length === 0 && appState.page === 'pcs') {
      startAutoDiscovery();
    }
  }

  boot();
})();
