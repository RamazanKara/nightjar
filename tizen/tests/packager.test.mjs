// Unit tests for the Tizen `.wgt` packager, icon generator, manifest verifier,
// and runtime bridge helper. Runs in plain Node with zero external dependencies.

import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { buildWgt, rewriteIndexHtml, stampConfigXml } from '../tools/build.mjs';
import { renderIconPng } from '../tools/icon.mjs';
import { readZipEntries, verifyWgtBuffer } from '../tools/verify-wgt.mjs';
import { createWgtZip } from '../tools/wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');

function loadBridge(globals = {}) {
  const code = readFileSync(join(HERE, 'app', 'tizen-bridge.js'), 'utf8');
  const context = {
    console,
    navigator: { userAgent: 'Tizen 9.0', getGamepads: () => [] },
    location: { origin: 'null', protocol: 'file:' },
    isSecureContext: true,
    ...globals,
  };
  context.globalThis = context;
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

test('buildWgt packages the shell slice and passes verifyWgtBuffer', () => {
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
    assert.ok(verified.entryNames.includes('tizen-bridge.js'));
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

test('verifyWgtBuffer rejects non-public privileges, forced use.game.mode, and allow-navigation', () => {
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
    ['leak.js.map', Buffer.from('{}')],
  ]);
  const res = verifyWgtBuffer(bad);
  assert.equal(res.ok, false);
  assert.ok(res.errors.some((e) => e.includes('allow-navigation')));
  assert.ok(res.errors.some((e) => e.includes('non-allowlisted privilege')));
  assert.ok(res.errors.some((e) => e.includes('use.game.mode')));
  assert.ok(res.errors.some((e) => e.includes('leak.js.map')));
});

test('tizen-bridge validates host addresses and builds ws/wss signalling URLs', () => {
  const bridge = loadBridge();
  assert.equal(bridge.signalUrlForHost('192.168.1.20'), 'ws://192.168.1.20:8000/');
  assert.equal(bridge.signalUrlForHost('192.168.1.20:9100'), 'ws://192.168.1.20:9100/');
  assert.equal(bridge.signalUrlForHost('[fd00::20]'), 'ws://[fd00::20]:8000/');
  assert.equal(bridge.signalUrlForHost('gaming-pc.local'), 'ws://gaming-pc.local:8000/');
  assert.equal(bridge.signalUrlForHost('192.168.1.20', { tls: true }), 'wss://192.168.1.20:47991/play/signal');

  for (const bad of ['', '   ', 'http://192.168.1.20', '192.168.1.20/foo', 'user@192.168.1.20', '192.168.1.20:99999', '192.168.1.20:abc', 'bad..host']) {
    assert.equal(bridge.signalUrlForHost(bad), null, `expected null for ${JSON.stringify(bad)}`);
  }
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
  assert.equal(bridge.saveHost('192.168.1.20'), false);

  const reg = bridge.registerRemoteKeys();
  assert.equal(reg.available, true);
  assert.ok(reg.registered.includes('ColorF0Red'));
  assert.deepEqual(Array.from(reg.failed), ['MediaRewind']);
  assert.equal(calls.length, bridge.REMOTE_KEYS.length);
});
