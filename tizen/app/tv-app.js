// Nightjar Samsung Tizen TV UI — shares Nightjar's canonical TV design tokens
// (`client/design/tokens.json` -> `tokens.css`), shared stylesheet (`client/design/prototype/glass.css`),
// Figtree fonts, and Nightjar mark (pulled directly by `tools/build.mjs`, zero copies).
// Wires TV remote navigation, plain-words Delay mode setting, and Nightjar's WASM engine.
(function () {
  'use strict';

  var bridge = globalThis.NightjarTizen;
  var wasmApi = globalThis.NightjarTizenWasm;
  var inputApi = globalThis.NightjarTizenInput;

  var ICONS = {
    home: '<path d="M6.8 7.5h10.4a4.6 4.6 0 0 1 4.5 3.7l.8 4.2a2.7 2.7 0 0 1-4.7 2.3l-1.6-1.9H8.8l-1.6 1.9a2.7 2.7 0 0 1-4.7-2.3l.8-4.2a4.6 4.6 0 0 1 4.5-3.7Z"/><path d="M8.2 10.2v3M6.7 11.7h3"/><circle cx="15.3" cy="12.9" r=".5" fill="currentColor"/><circle cx="17.3" cy="10.9" r=".5" fill="currentColor"/>',
    pcs: '<rect x="2.8" y="4" width="18.4" height="12.6" rx="2.8"/><path d="M12 16.6V20M8 20h8"/>',
    settings: '<circle cx="12" cy="12" r="3.1"/><path d="M12 2.9v2.3M12 18.8v2.3M21.1 12h-2.3M5.2 12H2.9M18.4 5.6l-1.6 1.6M7.2 16.8l-1.6 1.6M18.4 18.4l-1.6-1.6M7.2 7.2 5.6 5.6"/>',
    screens: '<rect x="2" y="4" width="15" height="12" rx="1.5"/><rect x="8" y="8" width="14" height="12" rx="1.5" fill="var(--color-moon)"/>',
    gear: '<circle cx="12" cy="12" r="3.6"/><path d="M10 2h4l.6 2.3 2 .8 2.1-1.2 2.8 3-1.2 2 .8 2 1.4.4v2.8l-1.9.5-.8 2 1.1 1.9-2.8 2.7-2.1-1.1-1.9.8-.5 1.6h-3.2l-.5-1.6-2-.8-2 1.1-2.8-2.7 1.1-1.9-.8-2-1.9-.5v-2.8l1.4-.4.8-2-1.2-2 2.8-3 2.1 1.2 2-.8Z"/>',
    search: '<circle cx="11" cy="11" r="6.6"/><path d="m16 16 4.6 4.6"/>',
    right: '<path d="m9.5 5.5 6.5 6.5-6.5 6.5"/>',
    down: '<path d="m5.5 9.5 6.5 6.5 6.5-6.5"/>',
    back: '<path d="M14.5 5.5 8 12l6.5 6.5"/>',
    play: '<path d="M8 5.4c0-1 1.1-1.6 2-1.1l10.4 6.6c.8.5.8 1.7 0 2.2L10 19.7c-.9.5-2-.1-2-1.1Z" fill="currentColor" stroke="none"/>',
    star: '<path d="m12 3.6 2.6 5.4 5.9.8-4.3 4.1 1 5.9L12 17l-5.2 2.8 1-5.9-4.3-4.1 5.9-.8Z"/>',
    x: '<path d="m6 6 12 12M18 6 6 18"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    check: '<path d="m5 12.5 4.6 4.6L19 7.5"/>',
    keyboard: '<rect x="2.6" y="6" width="18.8" height="12" rx="2.8"/><path d="M6.5 10h.01M10 10h.01M14 10h.01M17.5 10h.01M8 14.2h8"/>',
    mouse: '<rect x="6.4" y="2.8" width="11.2" height="18.4" rx="5.6"/><path d="M12 6.5v3.4"/>',
    pad: '<path d="M6.8 7.5h10.4a4.6 4.6 0 0 1 4.5 3.7l.8 4.2a2.7 2.7 0 0 1-4.7 2.3l-1.6-1.9H8.8l-1.6 1.9a2.7 2.7 0 0 1-4.7-2.3l.8-4.2a4.6 4.6 0 0 1 4.5-3.7Z"/>',
    power: '<path d="M12 3.4v8"/><path d="M6.6 6.8a8 8 0 1 0 10.8 0"/>',
    bars: '<path d="M5 20v-7M12 20V5M19 20v-11"/>',
    video: '<rect x="2.8" y="5" width="13" height="14" rx="3"/><path d="m15.8 10.4 5.4-3v9.2l-5.4-3"/>',
    display: '<circle cx="12" cy="12" r="3.6"/><path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6 7 7M17 17l1.4 1.4M5.6 18.4 7 17M17 7l1.4-1.4"/>',
    speaker: '<path d="M4 9.6v4.8h3.2l5 4V5.6l-5 4Z"/><path d="M16 9a4.2 4.2 0 0 1 0 6M18.6 6.4a8 8 0 0 1 0 11.2"/>',
    stream: '<path d="M4 8.5a11 11 0 0 1 16 0"/><path d="M7.6 12.2a6 6 0 0 1 8.8 0"/><path d="M12 15.5v5"/>',
    app: '<rect x="4" y="4" width="16" height="16" rx="4.5"/><path d="M9 12h6"/>',
    moon: '<path d="M20 14.2A8.4 8.4 0 0 1 9.8 4a8.4 8.4 0 1 0 10.2 10.2Z"/>',
    more: '<circle cx="5.5" cy="12" r="1.3" fill="currentColor"/><circle cx="12" cy="12" r="1.3" fill="currentColor"/><circle cx="18.5" cy="12" r="1.3" fill="currentColor"/>',
    lock: '<rect x="5" y="10.5" width="14" height="10" rx="3"/><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5"/>',
    mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3"/>',
    exit: '<path d="M10 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20H10"/><path d="M15 8l4 4-4 4M19 12H10"/>',
  };

  function icon(name, size, strokeWidth) {
    var s = size || 24;
    var w = strokeWidth || 1.8;
    return (
      '<svg width="' +
      s +
      '" height="' +
      s +
      '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="' +
      w +
      '" stroke-linecap="round" stroke-linejoin="round" style="flex:none;display:block">' +
      (ICONS[name] || '') +
      '</svg>'
    );
  }

  function mark(size) {
    var s = size || 32;
    return '<img width="' + s + '" height="' + s + '" src="./assets/nightjar.svg" alt="" style="flex:none;display:block">';
  }

  // Exact Nightjar FNV-1a palette hash shared with the prototype and native clients.
  var DISC_AT = [
    [0.74, 0.62],
    [0.26, 0.7],
    [0.8, 0.42],
    [0.5, 0.78],
  ];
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
  function tileCard(name, opts) {
    var o = opts || {};
    var w = o.w || 127;
    var pair = DISC_AT[(fnv(name) >>> 8) % 4];
    var parts = String(name).split(/\s+/);
    var longest = 1;
    for (var i = 0; i < parts.length; i++) if (parts[i].length > longest) longest = parts[i].length;
    var scale = longest * 0.5 * 0.16 > 0.8 ? 'var(--tile-titleMinScale)' : 'var(--tile-titleScale)';
    var d = 'calc(' + w + 'px * var(--tile-discScale))';
    var badge = o.running ? '<span class="badge"><span class="dot"></span></span>' : '';
    return (
      '<div style="flex:none;width:' +
      w +
      'px">' +
      '<div class="cover na ' +
      (o.cls || '') +
      '" style="background:' +
      tileFill(name) +
      ';' +
      (o.style || '') +
      '">' +
      '<i class="disc" style="width:' +
      d +
      ';height:' +
      d +
      ';left:calc(' +
      w +
      'px * ' +
      pair[0] +
      ' - ' +
      d +
      ' / 2);top:calc(' +
      w * 1.5 +
      'px * ' +
      pair[1] +
      ' - ' +
      d +
      ' / 2)"></i>' +
      '<div class="na-t" style="left:calc(' +
      w +
      'px * var(--tile-insetScale));right:calc(' +
      w +
      'px * var(--tile-insetScale));top:calc(' +
      w +
      'px * var(--tile-insetScale));font-size:calc(' +
      w +
      'px * ' +
      scale +
      ')">' +
      esc(name) +
      '</div>' +
      '<div class="lip"></div>' +
      badge +
      '</div></div>'
    );
  }

  function landscapeTile(name) {
    return (
      '<div class="landscape" style="overflow:hidden;background:' +
      tileFill(name) +
      '">' +
      '<i class="disc" style="width:280px;height:280px;right:48px;top:36px"></i>' +
      '<div style="position:absolute;left:32px;bottom:28px;font:700 32px/38px Figtree;color:#fff;letter-spacing:-.02em">' +
      esc(name) +
      '</div>' +
      '<span class="bookmark" aria-hidden="true">' +
      icon('screens', 23, 1.5) +
      '</span>' +
      '</div>'
    );
  }

  function pcScreen(name, state, w) {
    var width = w || 204;
    var h = Math.round(width * 0.62);
    var r = Math.max(5, Math.round(width * 0.075));
    var face = state === 'offline' ? 'background:var(--pc-off)' : 'background:' + tileFill(name);
    var glyph =
      state === 'offline'
        ? icon('moon', Math.round(width * 0.3), 1.7)
        : state === 'unpaired'
          ? icon('lock', Math.round(width * 0.3), 1.8)
          : '';
    return (
      '<div style="flex:none;width:' +
      width +
      'px">' +
      '<div class="pc ' +
      state +
      '" style="height:' +
      h +
      'px;border-radius:' +
      r +
      'px;' +
      face +
      '">' +
      '<i class="disc" style="width:' +
      width * 0.7 +
      'px;height:' +
      width * 0.7 +
      'px;left:' +
      width * 0.42 +
      'px;top:' +
      h * 0.2 +
      'px"></i>' +
      '<span style="position:relative">' +
      glyph +
      '</span></div>' +
      '<div class="pc-neck" style="width:' +
      width * 0.1 +
      'px;height:' +
      width * 0.07 +
      'px"></div>' +
      '<div class="pc-base" style="width:' +
      width * 0.3 +
      'px;height:' +
      Math.max(2, width * 0.028) +
      'px"></div></div>'
    );
  }

  function glass(mat, opts, inner) {
    var o = opts || {};
    return (
      '<div class="g ' +
      mat +
      ' ' +
      (o.cls || '') +
      '" style="' +
      (o.style || '') +
      '"><div class="g-c">' +
      inner +
      '</div></div>'
    );
  }

  function capsuleNav(activeIndex, height) {
    var h = height || 52;
    var items = [
      ['home', 'Home', 'home'],
      ['pcs', 'PCs', 'pcs'],
      ['settings', 'Settings', 'settings'],
    ];
    return glass(
      'chrome',
      { style: 'border-radius:var(--radius-group);height:' + h + 'px;flex:none' },
      '<div style="display:flex;align-items:center;height:' +
        h +
        'px;gap:0">' +
        items
          .map(function (it, i) {
            return (
              '<button class="tab tab-h press ' +
              (i === activeIndex ? 'on' : '') +
              '" data-nav="' +
              it[2] +
              '">' +
              icon(it[0], 22, i === activeIndex ? 2 : 1.8) +
              '<span>' +
              it[1] +
              '</span></button>'
            );
          })
          .join('') +
        '</div>',
    );
  }

  function pcCapsule(name, height) {
    var h = height || 52;
    return glass(
      'chrome',
      { style: 'border-radius:var(--radius-group);height:' + h + 'px;flex:none' },
      '<button class="press" data-nav="pcs" style="height:' +
        h +
        'px;display:flex;align-items:center;gap:9px;padding:0 14px 0 16px;border-radius:var(--radius-control);font:600 15px/20px Figtree;white-space:nowrap"><span class="dot"></span>' +
        esc(name) +
        icon('down', 17, 2.2) +
        '</button>',
    );
  }

  function roundGlass(ic, height, action) {
    var h = height || 52;
    return glass(
      'chrome',
      { style: 'width:' + h + 'px;height:' + h + 'px;border-radius:var(--radius-control);flex:none' },
      '<button class="press" ' +
        (action ? 'data-action="' + action + '"' : '') +
        ' style="width:' +
        h +
        'px;height:' +
        h +
        'px;display:grid;place-items:center;border-radius:var(--radius-control)">' +
        icon(ic, 22) +
        '</button>',
    );
  }

  function hint(keyText, label) {
    var wide = keyText.length > 2 ? ' wide' : '';
    return '<span class="hint"><span class="key' + wide + '">' + esc(keyText) + '</span>' + esc(label) + '</span>';
  }

  function row(title, opts) {
    var o = opts || {};
    return (
      '<div class="row press ' +
      (o.cls || '') +
      '" style="' +
      (o.style || '') +
      '" ' +
      (o.action ? 'data-action="' + o.action + '"' : '') +
      '>' +
      '<div class="ti"><div class="t-body" style="font-weight:600;font-size:16px">' +
      esc(title) +
      '</div>' +
      (o.sub ? '<div class="t-sub sec num">' + esc(o.sub) + '</div>' : '') +
      '</div>' +
      (o.val || o.chev
        ? '<span class="val t-body num">' + esc(o.val || '') + (o.chev ? icon('right', 16, 2.2) : '') + '</span>'
        : '') +
      (o.right || '') +
      '</div>'
    );
  }

  function sw(on) {
    return '<span class="sw ' + (on ? 'on' : '') + '"></span>';
  }

  function slider(pct) {
    return '<div class="sl"><b style="width:' + pct + '%"></b><u style="left:' + pct + '%"></u></div>';
  }

  function dd(val, fx, action) {
    return (
      '<button class="ctl press ' +
      (fx ? 'fx' : '') +
      '" ' +
      (action ? 'data-action="' + action + '"' : '') +
      ' style="min-height:48px;height:48px;padding:0 12px 0 16px;font:400 15px/20px Figtree;gap:8px;min-width:210px;justify-content:space-between"><span class="num">' +
      esc(val) +
      '</span>' +
      icon('down', 16, 2.2) +
      '</button>'
    );
  }

  function esc(str) {
    return String(str == null ? '' : str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  // Persistent TV settings (plain words; no forced Game Mode).
  var SETTINGS_KEY = 'nightjar.tizen.settings.v1';
  var DEFAULT_SETTINGS = {
    delayMode: 'ultra-low', // 'ultra-low' | 'low' (safe mode for 2025-2026 Tizen 9/10 sets)
    resolution: '3840 × 2160',
    fps: 60, // 60 | 120 (144 excluded per TV EMSS limit)
    hdr: true,
    autoBitrate: true,
    bitrateMbps: 50,
    codec: 'Automatic',
    audioChannels: '5.1 surround',
  };

  function loadSettings() {
    try {
      var raw = globalThis.localStorage && globalThis.localStorage.getItem(SETTINGS_KEY);
      if (!raw) return Object.assign({}, DEFAULT_SETTINGS);
      return Object.assign({}, DEFAULT_SETTINGS, JSON.parse(raw));
    } catch (_err) {
      return Object.assign({}, DEFAULT_SETTINGS);
    }
  }

  function saveSettings(s) {
    try {
      if (globalThis.localStorage) {
        globalThis.localStorage.setItem(SETTINGS_KEY, JSON.stringify(s));
      }
    } catch (_err) {}
  }

  var PCS = [
    { name: 'Living-room PC', state: 'online', sub: 'Racing Game', go: 'Resume', alt: 'Quit game' },
    { name: 'Studio PC', state: 'online', sub: 'Online, 5 ms', go: 'Open', alt: 'More' },
    { name: 'Office PC', state: 'offline', sub: 'Offline', go: 'Wake', alt: 'More' },
    { name: 'Game-room PC', state: 'unpaired', sub: 'Not paired', go: 'Pair', alt: 'More' },
  ];

  var APPS = [
    'Desktop',
    'Racing Game',
    'Big Picture',
    'Ocean Explorer',
    'Photo Frame',
    'Open World',
    'Retro Arcade',
    'Game Launcher',
    'Media Center',
    'Space Sim',
    'Ember Keep',
    'Karaoke Night',
    'Music Studio',
    'Frostline',
    'Arcade Box',
  ];

  var query = new URLSearchParams(globalThis.location ? globalThis.location.search : '');
  var initialPage = query.get('page') || 'home';

  var appState = {
    page: initialPage,
    pcFocus: 0,
    appFocus: 1,
    homeFocus: 0,
    settingsCat: 0,
    settings: loadSettings(),
    streamTab: 0,
    streamOverlayOpen: true,
    pairModalOpen: false,
    pairHostInput: (bridge && bridge.loadSavedHost()) || '',
    pairStatus: '',
  };

  var runtimeState = {
    ready: false,
    capabilities: null,
    remoteKeys: null,
    savedHost: null,
    visibility: typeof document !== 'undefined' ? document.visibilityState : 'visible',
    backCount: 0,
    lastError: null,
    page: initialPage,
    settings: appState.settings,
  };
  globalThis.__nightjarTizenState = runtimeState;

  function applyTvScale() {
    var root = document.getElementById('app');
    if (!root) return;
    root.style.width = '1280px';
    root.style.height = '720px';
    var sx = (globalThis.innerWidth || 1920) / 1280;
    var sy = (globalThis.innerHeight || 1080) / 720;
    var zoom = Math.min(sx, sy);
    root.style.zoom = String(zoom > 0 ? zoom : 1);
  }

  function renderHome() {
    var libraryItems = APPS.slice(2, 9);
    return (
      '<main class="home">' +
      '<div class="brand">' +
      mark(34) +
      'Nightjar</div>' +
      '<nav class="destinations">' +
      '<a href="#home" data-nav="home" aria-current="page">Games</a>' +
      '<a href="#apps" data-nav="apps">Library</a>' +
      '</nav>' +
      '<button class="tool press" data-nav="apps" aria-label="Search">' +
      icon('search', 26, 1.7) +
      '</button>' +
      '<nav class="pc-tools">' +
      '<a class="pc-link press" href="#pcs" data-nav="pcs">' +
      icon('pcs', 26, 1.6) +
      '<span class="dot"></span>Living-room PC</a>' +
      '<a class="tool press" href="#settings" data-nav="settings" aria-label="Settings">' +
      icon('gear', 25, 1.55) +
      '</a></nav>' +
      '<div class="home-page">' +
      '<section class="feature running">' +
      landscapeTile('Racing Game') +
      '<div class="feature-copy">' +
      '<h1>Racing Game</h1>' +
      '<div class="metadata sec"><span>Living-room PC</span><span aria-hidden="true">·</span>Running</div>' +
      '<div class="launch">' +
      '<button class="play press" data-nav="stream">' +
      icon('play', 24) +
      'Resume</button>' +
      '<button class="tool press" data-nav="game" aria-label="Game details">' +
      icon('more', 26, 1.4) +
      '</button></div></div></section>' +
      '<div class="library-heading">' +
      '<h2>Library</h2>' +
      '<button class="tool press" aria-label="Previous games" disabled>' +
      icon('back') +
      '</button>' +
      '<button class="tool press" data-nav="apps" aria-label="Next games">' +
      icon('right') +
      '</button></div>' +
      '<div class="library">' +
      libraryItems
        .map(function (name, idx) {
          var focused = idx === appState.homeFocus ? ' fx' : '';
          return (
            '<button class="game-item' +
            focused +
            '" data-nav="game">' +
            '<div class="cover na" style="width:100%;aspect-ratio:1;border-radius:var(--radius-panel);background:' +
            tileFill(name) +
            '">' +
            '<i class="disc" style="width:92px;height:92px;right:14px;bottom:14px"></i>' +
            '<div class="na-t" style="left:14px;right:14px;top:14px;font-size:18px">' +
            esc(name) +
            '</div><div class="lip"></div></div>' +
            '<span>' +
            esc(name) +
            '</span></button>'
          );
        })
        .join('') +
      '</div>' +
      '<footer>' +
      hint('OK', 'Play') +
      hint('Hold OK', 'Options') +
      '</footer></div></main>'
    );
  }

  function renderPcs() {
    var focused = PCS[appState.pcFocus] || PCS[0];
    return (
      '<div style="position:absolute;left:48px;right:48px;top:30px;display:flex;align-items:center;gap:10px;z-index:6">' +
      capsuleNav(1, 52) +
      '<div style="flex:1"></div>' +
      roundGlass('plus', 52, 'open-pair') +
      '</div>' +
      '<div style="position:absolute;left:48px;top:108px;right:300px">' +
      '<div class="t-hero" style="font-size:32px;line-height:38px">' +
      esc(focused.name) +
      '</div>' +
      '<div style="display:flex;gap:18px;align-items:center;margin-top:12px">' +
      hint('OK', focused.go) +
      hint('Hold OK', focused.alt) +
      '</div></div>' +
      '<div style="position:absolute;left:48px;right:48px;top:286px;display:flex;gap:20px">' +
      PCS.map(function (pc, i) {
        var isFx = i === appState.pcFocus;
        return (
          '<div class="group press ' +
          (isFx ? 'fx' : '') +
          '" data-pc-index="' +
          i +
          '" style="flex:1;min-width:0;border-radius:var(--radius-panel);background:var(--tint-groupOnSky-fill);' +
          (isFx ? 'transform:scale(var(--focus-scaleControl));z-index:3;' : '') +
          '">' +
          '<div style="display:flex;flex-direction:column;align-items:center;padding:28px 16px 26px;' +
          (pc.state === 'offline' && !isFx ? 'opacity:.86' : '') +
          '">' +
          pcScreen(pc.name, pc.state, 204) +
          '<div class="t-section" style="margin-top:20px;text-align:center;white-space:nowrap">' +
          esc(pc.name) +
          '</div>' +
          '<div class="t-body ' +
          (pc.state === 'online' ? '' : 'sec') +
          ' num" style="display:flex;align-items:center;gap:8px;margin-top:4px;white-space:nowrap">' +
          (pc.state === 'online'
            ? '<span class="dot"></span>'
            : pc.state === 'offline'
              ? '<span class="dot off"></span>'
              : icon('lock', 16)) +
          esc(pc.sub) +
          '</div></div></div>'
        );
      }).join('') +
      '</div>'
    );
  }

  function renderApps() {
    var fname = APPS[appState.appFocus] || APPS[0];
    return (
      '<div style="position:absolute;left:48px;right:48px;top:30px;display:flex;align-items:center;gap:10px;z-index:6">' +
      capsuleNav(0, 52) +
      '<div style="flex:1"></div>' +
      pcCapsule('Studio PC', 52) +
      roundGlass('search', 52) +
      '</div>' +
      '<div style="position:absolute;left:48px;top:108px;right:48px;z-index:2">' +
      '<div class="t-hero" style="font-size:32px;line-height:38px">' +
      esc(fname) +
      '</div>' +
      '<div style="display:flex;gap:18px;align-items:center;margin-top:12px">' +
      hint('OK', 'Play') +
      hint('Hold OK', 'More') +
      '</div></div>' +
      '<div style="position:absolute;left:48px;right:48px;top:236px;display:grid;grid-template-columns:repeat(8,127px);gap:20px 24px">' +
      APPS.map(function (name, i) {
        var isFx = i === appState.appFocus;
        return tileCard(name, {
          w: 127,
          cls: isFx ? 'fx' : '',
          style: isFx ? 'transform:scale(var(--focus-scaleCoverTv));z-index:4' : '',
          running: name === 'Racing Game',
        });
      }).join('') +
      '</div>'
    );
  }

  function renderGame() {
    var s = appState.settings;
    var summary = s.resolution + ', ' + s.fps + ' FPS, ' + s.bitrateMbps + ' Mbps';
    return (
      '<div style="position:absolute;left:160px;top:108px">' +
      tileCard('Racing Game', { w: 124, running: true }) +
      '</div>' +
      '<div style="position:absolute;left:316px;right:160px;top:108px">' +
      '<div style="display:flex;gap:8px">' +
      '<span class="chip tint" style="height:36px;font-size:16px;padding:0 15px"><span class="dot"></span>Running</span>' +
      '<span class="chip tint" style="height:36px;font-size:16px;padding:0 15px">Steam</span></div>' +
      '<div class="t-hero" style="margin-top:14px">Racing Game</div>' +
      '<div class="t-body" style="font-size:20px;line-height:26px;color:var(--color-labelSecondary);display:flex;align-items:center;gap:9px;margin-top:6px">' +
      icon('pcs', 22) +
      'Living-room PC</div>' +
      '<div style="display:flex;gap:14px;margin-top:30px;align-items:center">' +
      '<button class="play press fx" data-nav="stream" style="height:64px;min-width:240px;font-size:21px;padding:0 34px">' +
      icon('play', 26) +
      'Resume</button>' +
      '<button class="ctl press" style="height:64px;font-size:18px;padding:0 26px">' +
      icon('star', 23) +
      'Favourite</button>' +
      '<button class="ctl danger press" data-nav="home" style="height:64px;font-size:18px;padding:0 26px">' +
      icon('power', 23) +
      'Quit game</button></div>' +
      '<div class="group" style="margin-top:32px;background:var(--tint-groupOnArt-fill)">' +
      row('Stream settings', {
        sub: summary,
        chev: true,
        action: 'go-settings',
        style: 'min-height:68px;padding:12px 22px',
      }) +
      row('Quit game when I leave', { right: sw(false), style: 'min-height:68px;padding:12px 22px' }) +
      row('Hide this game', { right: sw(false), style: 'min-height:68px;padding:12px 22px' }) +
      '</div></div>'
    );
  }

  function renderSettings() {
    var s = appState.settings;
    var cats = [
      ['video', 'Video'],
      ['display', 'Display and image'],
      ['pad', 'Controls'],
      ['speaker', 'Audio'],
      ['stream', 'Streaming'],
      ['app', 'App'],
    ];
    var delayLabel = s.delayMode === 'ultra-low' ? 'Lowest delay' : 'Safe delay (compatibility)';
    var delaySub =
      s.delayMode === 'ultra-low'
        ? 'Fastest picture on most Samsung TVs'
        : 'Avoids black screen on some 2025-2026 Samsung TVs';

    return (
      '<div style="position:absolute;left:48px;right:48px;top:24px;display:flex;align-items:center;gap:14px;z-index:6">' +
      '<div style="display:flex;align-items:center;gap:10px;font:600 19px/24px Figtree;margin-right:6px">' +
      mark(30) +
      'Nightjar</div>' +
      capsuleNav(2, 48) +
      '<div style="flex:1"></div>' +
      '<span class="t-sub sec">Samsung TV · Native Engine</span>' +
      '</div>' +
      '<div style="position:absolute;left:48px;top:92px;width:236px" class="group"><div style="padding:6px">' +
      cats
        .map(function (c, i) {
          var on = i === appState.settingsCat;
          return (
            '<button class="press" data-cat="' +
            i +
            '" style="width:100%;height:48px;display:flex;align-items:center;gap:12px;padding:0 12px;border-radius:var(--radius-control);font:' +
            (on ? 600 : 400) +
            ' 15px/20px Figtree;' +
            (on
              ? 'background:var(--tint-selected-fill);color:var(--color-onSelected);box-shadow:inset 0 0 0 1px var(--tint-selected-rimTop)'
              : 'color:var(--color-label)') +
            '">' +
            icon(c[0], 20) +
            esc(c[1]) +
            '</button>'
          );
        })
        .join('') +
      '</div></div>' +
      '<div style="position:absolute;left:316px;top:88px;right:48px">' +
      '<div class="t-large">Video</div>' +
      '<div class="group" style="margin-top:14px;background:var(--tint-group-fill)">' +
      row('Delay mode', {
        sub: delaySub,
        right: dd(delayLabel, true, 'toggle-delay'),
        action: 'toggle-delay',
      }) +
      row('Resolution', {
        right: dd(s.resolution, false, 'toggle-res'),
        action: 'toggle-res',
      }) +
      row('Frame rate', {
        right: dd(s.fps + ' FPS', false, 'toggle-fps'),
        action: 'toggle-fps',
      }) +
      row('HDR10', { right: sw(s.hdr), action: 'toggle-hdr' }) +
      '</div>' +
      '<div class="group" style="margin-top:14px;background:var(--tint-group-fill)">' +
      row('Automatic bitrate', { sub: s.bitrateMbps + ' Mbps now', right: sw(s.autoBitrate) }) +
      row('Codec', { right: dd(s.codec, false, 'toggle-codec') }) +
      row('Audio channels', {
        sub: 'Decoded on TV to 48 kHz PCM',
        right: dd(s.audioChannels, false, 'toggle-audio'),
      }) +
      '</div></div>'
    );
  }

  function renderStream() {
    var s = appState.settings;
    var delayWord = s.delayMode === 'ultra-low' ? 'Lowest delay' : 'Safe delay';
    var tabs = ['Quick', 'Picture', 'Audio', 'Controls & PC'];
    var tabPill = function (label, idx) {
      var on = idx === appState.streamTab;
      return (
        '<button class="ctl press" data-stream-tab="' +
        idx +
        '" style="flex:1;min-height:48px;height:48px;padding:0 10px;border-radius:var(--radius-control);font:600 13px/16px Figtree;' +
        (on
          ? 'color:var(--color-onSelected);background:var(--tint-selected-fill);box-shadow:inset 0 0 0 1px var(--tint-selected-rimTop)'
          : 'color:var(--color-labelSecondary);background:transparent') +
        '">' +
        esc(label) +
        '</button>'
      );
    };
    var menuCard = function (ic, title, sub, on, fx) {
      return (
        '<button class="ctl press ' +
        (fx ? 'fx' : '') +
        '" style="flex:1;justify-content:flex-start;gap:12px;height:68px;border-radius:var(--radius-control);padding:0 14px;text-align:left;' +
        (on
          ? 'background:var(--surface-controlCenter-card-fillOn);border:1px solid var(--surface-controlCenter-card-rimOn)'
          : 'background:var(--surface-controlCenter-card-fill);border:1px solid var(--surface-controlCenter-card-rim)') +
        '"><span style="color:' +
        (on ? 'var(--color-moonInk)' : 'var(--color-label)') +
        ';display:grid;place-items:center">' +
        icon(ic, 22) +
        '</span><span style="flex:1;min-width:0;display:flex;flex-direction:column;gap:2px"><span style="font:600 15px/19px Figtree;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">' +
        esc(title) +
        '</span><span class="sec" style="font:400 13px/16px Figtree">' +
        esc(sub) +
        '</span></span>' +
        icon('right', 16) +
        '</button>'
      );
    };
    return (
      '<div style="position:absolute;inset:0;background:radial-gradient(circle at 30% 40%, #24213a 0%, #0d0c14 70%)">' +
      '<div style="position:absolute;left:24px;top:22px;border-radius:var(--radius-control);height:36px;background:var(--surface-hud-fill);box-shadow:inset 0 0 0 1px var(--surface-hud-rim)">' +
      '<div class="num" style="display:flex;align-items:center;gap:9px;height:36px;padding:0 14px;font:600 15px/20px Figtree"><span class="dot"></span>LIVE · ' +
      s.fps +
      '.0 FPS<span style="opacity:.5">·</span>5 ms<span style="opacity:.5">·</span>HEVC HDR<span style="opacity:.5">·</span>' +
      esc(delayWord) +
      '</div></div>' +
      glass(
        'menu',
        { style: 'position:absolute;right:24px;top:24px;bottom:24px;width:456px;border-radius:var(--radius-control)' },
        '<div style="height:672px;display:flex;flex-direction:column;padding:20px">' +
          '<div style="display:flex;align-items:center;gap:14px;padding:0 2px">' +
          tileCard('Racing Game', { w: 44, style: 'border-radius:9px' }) +
          '<div style="flex:1;min-width:0"><div class="t-title">Racing Game</div><div class="t-sub sec num" style="font-size:14px">' +
          esc(s.resolution) +
          ' · ' +
          s.fps +
          ' FPS · ' +
          esc(s.audioChannels) +
          '</div></div>' +
          '<button class="ctl round press" data-nav="home" style="width:48px;min-height:48px;height:48px">' +
          icon('x', 20, 2.2) +
          '</button></div>' +
          '<div style="display:flex;gap:6px;margin-top:14px;padding:4px;border-radius:var(--radius-control);background:var(--surface-controlCenter-rail-fill);box-shadow:inset 0 0 0 1px var(--surface-controlCenter-card-rim)">' +
          tabs.map(tabPill).join('') +
          '</div>' +
          '<div style="display:flex;gap:10px;margin-top:14px">' +
          menuCard('keyboard', 'Keyboard', 'Open', false, true) +
          menuCard('bars', 'Stats', 'On', true, false) +
          '</div>' +
          '<div style="display:flex;gap:10px;margin-top:10px">' +
          menuCard('mouse', 'Mouse', 'Trackpad', false, false) +
          menuCard('speaker', 'Audio', s.audioChannels, true, false) +
          '</div>' +
          '<div class="group" style="margin-top:14px;background:var(--surface-controlCenter-card-fill)">' +
          '<div class="row" style="display:block;padding:12px 16px 8px">' +
          '<div style="display:flex;justify-content:space-between"><span class="t-body" style="font-weight:600;font-size:16px">Bitrate</span><span class="t-body num sec" style="font-size:15px">' +
          s.bitrateMbps +
          ' Mbps</span></div>' +
          slider(Math.min(100, Math.round((s.bitrateMbps / 120) * 100))) +
          '</div></div>' +
          '<div style="margin-top:auto;display:flex;flex-direction:column;gap:10px">' +
          '<button class="play press" data-nav="stream" style="width:100%;height:50px">Return to stream</button>' +
          '<div style="display:flex;gap:10px">' +
          '<button class="ctl press" data-nav="home" style="flex:1;height:48px">' +
          icon('exit', 20) +
          'Disconnect</button>' +
          '<button class="ctl press" data-nav="home" style="flex:1;height:48px;color:var(--color-dangerText);background:var(--color-dangerSoftFill);box-shadow:inset 0 0 0 1.5px var(--color-dangerBorder)">' +
          icon('power', 20) +
          'Quit game</button>' +
          '</div></div></div>',
      ) +
      '</div>'
    );
  }

  function render() {
    var root = document.getElementById('app');
    if (!root) return;
    applyTvScale();
    runtimeState.page = appState.page;
    runtimeState.settings = appState.settings;
    if (appState.page === 'home') {
      root.classList.add('home-frame');
      root.innerHTML = renderHome();
    } else {
      root.classList.remove('home-frame');
      if (appState.page === 'pcs') root.innerHTML = renderPcs();
      else if (appState.page === 'apps') root.innerHTML = renderApps();
      else if (appState.page === 'game') root.innerHTML = renderGame();
      else if (appState.page === 'settings') root.innerHTML = renderSettings();
      else if (appState.page === 'stream') root.innerHTML = renderStream();
      else root.innerHTML = renderHome();
    }
    bindDomEvents(root);
  }

  function navigate(page) {
    appState.page = page;
    render();
  }

  function handleAction(action) {
    var s = appState.settings;
    if (action === 'toggle-delay') {
      s.delayMode = s.delayMode === 'ultra-low' ? 'low' : 'ultra-low';
      saveSettings(s);
      render();
    } else if (action === 'toggle-res') {
      s.resolution = s.resolution === '3840 × 2160' ? '1920 × 1080' : '3840 × 2160';
      saveSettings(s);
      render();
    } else if (action === 'toggle-fps') {
      s.fps = s.fps === 60 ? 120 : 60;
      saveSettings(s);
      render();
    } else if (action === 'toggle-hdr') {
      s.hdr = !s.hdr;
      saveSettings(s);
      render();
    } else if (action === 'toggle-audio') {
      s.audioChannels =
        s.audioChannels === 'Stereo'
          ? '5.1 surround'
          : s.audioChannels === '5.1 surround'
            ? '7.1 surround'
            : 'Stereo';
      saveSettings(s);
      render();
    } else if (action === 'go-settings') {
      navigate('settings');
    }
  }

  function bindDomEvents(root) {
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
    root.querySelectorAll('[data-pc-index]').forEach(function (el) {
      el.addEventListener('click', function () {
        appState.pcFocus = Number(el.getAttribute('data-pc-index'));
        render();
      });
    });
    root.querySelectorAll('[data-cat]').forEach(function (el) {
      el.addEventListener('click', function () {
        appState.settingsCat = Number(el.getAttribute('data-cat'));
        render();
      });
    });
  }

  // Expose navigation helper for tests and remote automation.
  globalThis.NightjarTizenApp = {
    navigate: navigate,
    handleAction: handleAction,
    getState: function () {
      return appState;
    },
    hasWasmApi: Boolean(wasmApi),
    hasInputApi: Boolean(inputApi),
  };

  function boot() {
    try {
      if (bridge) {
        runtimeState.capabilities = bridge.probeCapabilities();
        runtimeState.remoteKeys = bridge.registerRemoteKeys();
        runtimeState.savedHost = bridge.loadSavedHost();
      }
      runtimeState.ready = true;
    } catch (err) {
      runtimeState.lastError = String(err);
    }

    document.addEventListener('keydown', function (event) {
      if (bridge && bridge.isBackKeyEvent(event)) {
        event.preventDefault();
        runtimeState.backCount += 1;
        if (appState.page !== 'home') {
          navigate('home');
        }
        return;
      }
      if (appState.page === 'pcs') {
        if (event.key === 'ArrowRight') {
          appState.pcFocus = Math.min(PCS.length - 1, appState.pcFocus + 1);
          render();
        } else if (event.key === 'ArrowLeft') {
          appState.pcFocus = Math.max(0, appState.pcFocus - 1);
          render();
        }
      } else if (appState.page === 'apps') {
        if (event.key === 'ArrowRight') {
          appState.appFocus = Math.min(APPS.length - 1, appState.appFocus + 1);
          render();
        } else if (event.key === 'ArrowLeft') {
          appState.appFocus = Math.max(0, appState.appFocus - 1);
          render();
        } else if (event.key === 'ArrowDown') {
          appState.appFocus = Math.min(APPS.length - 1, appState.appFocus + 8);
          render();
        } else if (event.key === 'ArrowUp') {
          appState.appFocus = Math.max(0, appState.appFocus - 8);
          render();
        }
      }
    });

    document.addEventListener('visibilitychange', function () {
      runtimeState.visibility = document.visibilityState;
    });

    globalThis.addEventListener('resize', applyTvScale);
    render();
  }

  boot();
})();
