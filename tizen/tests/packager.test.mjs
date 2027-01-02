// Unit tests for the Tizen `.wgt` packager, icon generator, manifest verifier,
// 15-language shared string compiler, M69 CSS rules, and runtime bridge helper.

import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { buildWgt, generateLocalesJs, rewriteIndexHtml, stampConfigXml } from '../tools/build.mjs';
import { renderIconPng } from '../tools/icon.mjs';
import { readZipEntries, verifyWgtBuffer } from '../tools/verify-wgt.mjs';
import { createWgtZip } from '../tools/wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');

function loadBridge(globals = {}) {
  const quirksCode = readFileSync(join(HERE, 'app', 'tizen-tv-quirks.js'), 'utf8');
  const code = readFileSync(join(HERE, 'app', 'tizen-bridge.js'), 'utf8');
  const context = {
    console,
    navigator: { userAgent: 'Mozilla/5.0 (SMART-TV; LINUX; Tizen 9.0) Chrome/120.0.0.0', getGamepads: () => [] },
    location: { origin: 'null', protocol: 'file:' },
    crypto: globalThis.crypto,
    WebAssembly: globalThis.WebAssembly,
    isSecureContext: true,
    ...globals,
  };
  context.globalThis = context;
  vm.runInNewContext(quirksCode, context);
  vm.runInNewContext(code, context);
  return context.NightjarTizen;
}

test('wgt zip writer is deterministic and verifies cleanly', () => {
  const entries = [
    ['config.xml', Buffer.from('<widget/>')],
    ['index.html', Buffer.from('<!doctype html><html></html>')],
  ];
  const a = createWgtZip(entries);
  const b = createWgtZip(entries);
  assert.deepEqual(a, b);
  const parsed = readZipEntries(a);
  assert.deepEqual(
    parsed.map((e) => e.name),
    ['config.xml', 'index.html'],
  );
  assert.equal(parsed[1].data.toString('utf8'), '<!doctype html><html></html>');
});

test('stampConfigXml updates widget version without touching XML declaration', () => {
  const xml = readFileSync(join(HERE, 'tizen', 'config.xml'), 'utf8');
  const stamped = stampConfigXml(xml, '2.3.4');
  assert.match(stamped, /<\?xml version="1\.0" encoding="UTF-8"\?>/);
  assert.match(stamped, /<widget\b[^>]*\sversion="2\.3\.4"/);
  assert.match(stamped, /required_version="6\.0"/);
});

test('rewriteIndexHtml converts /play/ paths and injects $WEBAPIS script', () => {
  const input = '<!doctype html><head><meta charset="utf-8" /><script type="module" src="/play/assets/app.js"></script><link rel="modulepreload" href="/play/assets/chunk.js"></head>';
  const out = rewriteIndexHtml(input);
  assert.ok(out.includes('$WEBAPIS/webapis/webapis.js'));
  assert.ok(out.includes('src="./assets/app.js"'));
  assert.ok(out.includes('href="./assets/chunk.js"'));
  assert.ok(!out.includes('"/play/'));
});

test('icon generator produces a 512x423 valid PNG matching tizen/icon.png', () => {
  const png = renderIconPng();
  assert.equal(png.readUInt32BE(16), 512);
  assert.equal(png.readUInt32BE(20), 423);
  assert.deepEqual(png, readFileSync(join(HERE, 'tizen', 'icon.png')));
});

test('generateLocalesJs compiles all 15 Nightjar languages from shared string tables', () => {
  const code = generateLocalesJs();
  const ctx = { navigator: { language: 'de-DE' }, location: { search: '' }, console };
  ctx.globalThis = ctx;
  vm.runInNewContext(code, ctx);
  const loc = ctx.NightjarLocales;
  assert.equal(loc.SUPPORTED.length, 15, `expected 15 languages, got ${loc.SUPPORTED.length}: ${loc.SUPPORTED}`);
  assert.equal(loc.getLang(), 'de');
  assert.equal(loc.t('Settings'), 'Einstellungen');
  assert.equal(loc.t('Remove PC'), 'PC entfernen');
  assert.equal(loc.t('Quit game'), 'Spiel beenden');
  loc.setLang('fr-FR');
  assert.notEqual(loc.t('Settings'), 'Settings');
  loc.setLang('ja-JP');
  assert.notEqual(loc.t('Settings'), 'Settings');
  loc.setLang('zh-TW');
  assert.equal(loc.getLang(), 'zh-hant');
  assert.notEqual(loc.t('Settings'), 'Settings');
  loc.setLang('pt-BR');
  assert.equal(loc.getLang(), 'pt-br');
  assert.notEqual(loc.t('Settings'), 'Settings');
});

test('buildWgt packages the native TV app with 15 locales, M69 CSS, and passes verifyWgtBuffer', () => {
  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-shell-'));
  try {
    const outPath = join(temp, 'nightjar.wgt');
    const result = buildWgt({
      version: '0.1.0',
      stageDir: join(temp, 'stage'),
      outPath,
    });
    assert.equal(result.mode, 'shell');
    const verified = verifyWgtBuffer(readFileSync(outPath));
    assert.equal(verified.ok, true, verified.errors.join('; '));
    assert.equal(verified.entryNames[0], 'config.xml');
    assert.ok(verified.entryNames.includes('tizen-tv-quirks.js'));
    assert.ok(verified.entryNames.includes('locales.js'));
    assert.ok(verified.entryNames.includes('tizen-compat.css'));
    assert.ok(verified.entryNames.includes('tizen-bridge.js'));
    assert.ok(!verified.entryNames.includes('shell.js'), 'obsolete shell.js must not exist');
    assert.ok(verified.entryNames.includes('tokens.css'), 'shared tokens.css must be generated');
    assert.ok(verified.entryNames.includes('glass.css'), 'shared glass.css must be packaged');
    assert.ok(verified.entryNames.includes('assets/nightjar.svg'), 'shared nightjar.svg mark must be packaged');
    assert.ok(verified.entryNames.includes('assets/Figtree-400.ttf'), 'shared Figtree font must be packaged');
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test('buildWgt packages a synthetic dist/play, strips maps and rewrites /play/', () => {
  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-dist-'));
  try {
    const dist = join(temp, 'dist');
    const stage = join(temp, 'stage');
    const outPath = join(temp, 'dist.wgt');
    buildWgt({ version: '0.2.0', stageDir: dist, outPath: join(temp, 'unused.wgt') });
    writeFileSync(
      join(dist, 'index.html'),
      '<!doctype html><html><head><meta charset="utf-8" /><link rel="modulepreload" href="/play/app.js"></head><body></body></html>',
    );
    writeFileSync(join(dist, 'app.js'), 'import x from "/play/chunk.js";\n//# sourceMappingURL=app.js.map\n');
    writeFileSync(join(dist, 'app.js.map'), '{}');

    buildWgt({ dist, version: '0.2.0', stageDir: stage, outPath });
    const verified = verifyWgtBuffer(readFileSync(outPath));
    assert.equal(verified.ok, true, verified.errors.join('; '));
    assert.ok(!verified.entryNames.includes('app.js.map'));
    const js = readZipEntries(readFileSync(outPath)).find((e) => e.name === 'app.js').data.toString('utf8');
    assert.ok(js.includes('"./chunk.js"'));
    assert.ok(!js.includes('sourceMappingURL'));
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test('verifyWgtBuffer rejects bad privileges, shell.js, Math.random, inset:0, and static rikey', () => {
  const badXml = readFileSync(join(HERE, 'tizen', 'config.xml'), 'utf8')
    .replace(
      '</widget>',
      '  <tizen:allow-navigation>http://*</tizen:allow-navigation>\n' +
        '  <tizen:privilege name="http://tizen.org/privilege/systemsettings"/>\n' +
        '  <tizen:metadata key="http://samsung.com/tv/metadata/use.game.mode" value="true"/>\n' +
        '</widget>',
    );
  const bad = createWgtZip([
    ['config.xml', Buffer.from(badXml)],
    ['index.html', Buffer.from('<script src="$WEBAPIS/webapis/webapis.js"></script>')],
    ['icon.png', renderIconPng()],
    ['shell.js', Buffer.from('Math.random();')],
    ['bad.css', Buffer.from('.x { inset: 0; aspect-ratio: 2/3; }')],
    ['bad.wasm', Buffer.from('nightjar-tizen-1 __wbindgen_malloc nj_bench_make_opus_packet')],
    ['leak.js.map', Buffer.from('{}')],
  ]);
  const res = verifyWgtBuffer(bad);
  assert.equal(res.ok, false);
  assert.ok(res.errors.some((e) => e.includes('allow-navigation')));
  assert.ok(res.errors.some((e) => e.includes('non-allowlisted privilege')));
  assert.ok(res.errors.some((e) => e.includes('use.game.mode')));
  assert.ok(res.errors.some((e) => e.includes('shell.js')));
  assert.ok(res.errors.some((e) => e.includes('Math.random')));
  assert.ok(res.errors.some((e) => e.includes('inset: 0')));
  assert.ok(res.errors.some((e) => e.includes('aspect-ratio')));
  assert.ok(res.errors.some((e) => e.includes('static rikey')));
  assert.ok(res.errors.some((e) => e.includes('wasm-bindgen')));
  assert.ok(res.errors.some((e) => e.includes('nj_bench_make_opus_packet')));
  assert.ok(res.errors.some((e) => e.includes('leak.js.map')));
});

test('tizen-bridge validates hosts, checks TV compatibility, and toggles screensaver', () => {
  const ssCalls = [];
  const bridge = loadBridge({
    webapis: {
      appcommon: {
        AppCommonScreenSaverState: { SCREEN_SAVER_OFF: 0, SCREEN_SAVER_ON: 1 },
        setScreenSaver: (state) => ssCalls.push(state),
      },
    },
  });
  assert.deepEqual({ ...bridge.parseHostInput('203.0.113.20') }, { host: '203.0.113.20', port: 47989 });
  assert.deepEqual({ ...bridge.parseHostInput('203.0.113.20:48000') }, { host: '203.0.113.20', port: 48000 });
  assert.deepEqual({ ...bridge.parseHostInput('[fd00::20]') }, { host: '[fd00::20]', port: 47989 });
  assert.deepEqual({ ...bridge.parseHostInput('gaming-pc.local') }, { host: 'gaming-pc.local', port: 47989 });

  for (const bad of ['', '   ', 'http://203.0.113.20', '203.0.113.20/foo', 'user@203.0.113.20', '203.0.113.20:99999', '203.0.113.20:abc', 'bad..host']) {
    assert.equal(bridge.parseHostInput(bad), null, `expected null for ${JSON.stringify(bad)}`);
  }

  assert.equal(bridge.setScreenSaver(true), true);
  assert.equal(bridge.setScreenSaver(false), true);
  assert.deepEqual(ssCalls, [0, 1]);

  assert.equal(bridge.checkTvCompatibility().supported, true);
  const oldTizen = bridge.checkTvCompatibility({
    navigator: { userAgent: 'Mozilla/5.0 (SMART-TV; LINUX; Tizen 5.5) Chrome/69.0.3497.106' },
  });
  assert.equal(oldTizen.supported, false);
  assert.equal(oldTizen.code, 'tizen-too-old');
  assert.match(oldTizen.reason, /Tizen 6\.0/);

  const noCsprng = bridge.checkTvCompatibility({ crypto: null });
  assert.equal(noCsprng.supported, false);
  assert.equal(noCsprng.code, 'no-csprng');

  // Real Samsung TV User-Agent omits 'Chrome/' and uses '<ver>/<tizen> TV Safari/...'
  const samsungM69 = bridge.checkTvCompatibility({
    navigator: {
      userAgent:
        'Mozilla/5.0 (SMART-TV; LINUX; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) 69.0.3497.106/6.0 TV Safari/537.36',
    },
  });
  assert.equal(samsungM69.supported, false);
  assert.equal(samsungM69.code, 'engine-too-old');
  assert.equal(samsungM69.chromeMajor, 69);
  assert.equal(
    bridge.extractChromiumMajor(
      'Mozilla/5.0 (SMART-TV; LINUX; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) 76.0.3809.146/6.0 TV Safari/537.36',
    ),
    76,
  );
});

test('tizen-bridge handles Back key, remote key registration and storage failures', () => {
  const calls = [];
  const bridge = loadBridge({
    localStorage: {
      getItem: () => { throw new Error('blocked'); },
      setItem: () => { throw new Error('blocked'); },
    },
    tizen: {
      tvinputdevice: {
        registerKey: (name) => {
          calls.push(name);
          if (name === 'MediaRewind') throw new Error('unsupported');
        },
      },
    },
  });
  assert.equal(bridge.isBackKeyEvent({ key: 'Unidentified', keyCode: 10009 }), true);
  assert.equal(bridge.isBackKeyEvent({ key: 'Escape', keyCode: 27 }), true);
  assert.equal(bridge.isBackKeyEvent({ key: 'ArrowUp', keyCode: 38 }), false);
  assert.equal(bridge.loadSavedHost(), null);
  assert.equal(bridge.saveHost('203.0.113.20'), false);

  const reg = bridge.registerRemoteKeys();
  assert.equal(reg.available, true);
  assert.ok(reg.registered.includes('ColorF0Red'));
  assert.deepEqual(Array.from(reg.failed), ['MediaRewind']);
  assert.equal(calls.length, bridge.REMOTE_KEYS.length);
});

test('build-wasm.mjs passes --compress-relocations and verifyWgtBuffer rejects padded LEB128 relocations (Tizen 6.0/7.0 M76/M85 CompileError)', () => {
  const buildWasmSrc = readFileSync(join(HERE, 'tools', 'build-wasm.mjs'), 'utf8');
  assert.ok(
    buildWasmSrc.includes('--compress-relocations'),
    'build-wasm.mjs must pass -C link-arg=--compress-relocations so Tizen 6.0/7.0 V8 does not throw CompileError on call_indirect table index',
  );

  // Synthetic Wasm binary with a 5-byte padded zero LEB128 (0x80 0x80 0x80 0x80 0x00)
  // as emitted by rust-lld without --compress-relocations.
  const badWasm = Buffer.from([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x11, 0x87, 0x80, 0x80, 0x80, 0x00, 0x80, 0x80, 0x80, 0x80, 0x00,
  ]);
  const badZip = createWgtZip([
    ['config.xml', Buffer.from(readFileSync(join(HERE, 'tizen', 'config.xml'), 'utf8'))],
    ['index.html', Buffer.from('<!doctype html><script src="$WEBAPIS/webapis/webapis.js"></script>')],
    ['icon.png', readFileSync(join(HERE, 'tizen', 'icon.png'))],
    ['nightjar_tizen_wasm.wasm', badWasm],
  ]);
  const res = verifyWgtBuffer(badZip);
  assert.equal(res.ok, false);
  assert.ok(
    res.errors.some((e) => e.includes('compress-relocations') || e.includes('padded')),
    `expected verifyWgtBuffer to flag padded LEB128 relocations, got: ${JSON.stringify(res.errors)}`,
  );
});
