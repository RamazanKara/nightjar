// Tests for the two-minute Samsung TV Tester Kit probe package:
// builds the unsigned probe .wgt, validates INSTRUCTIONS.txt (10 plain lines),
// runs the unpacked probe in headless Chromium over file:// against the STRICT
// Samsung EMSS/WebAPI stand-in, and verifies zero personal data + accurate savedTo.

import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { buildProbeWgt } from '../tools/build-probe.mjs';
import { verifyWgtBuffer } from '../tools/verify-wgt.mjs';
import {
  HERE,
  buildStrictBrowserTizenScript,
  launchChromium,
  unpackWgtToDir,
  waitUntil,
} from './test-harness.mjs';

test('tester kit INSTRUCTIONS.txt has exactly 10 plain lines and no personal data', () => {
  const text = readFileSync(join(HERE, 'probe', 'INSTRUCTIONS.txt'), 'utf8').trim();
  const lines = text.split('\n');
  assert.equal(lines.length, 10);
  assert.ok(!/experimental/i.test(text));
  assert.ok(!/192\.168\.|10\.0\.|DUID[A-Z0-9]{6}/i.test(text));
});

test('probe .wgt builds cleanly, omits use.game.mode, and produces a redacted report in strict Chromium', async (t) => {
  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-probe-'));
  const wgtPath = join(temp, 'nightjar-tizen-probe.wgt');
  const unpacked = join(temp, 'unpacked');
  let browser = null;

  try {
    const built = buildProbeWgt({
      version: '0.1.0',
      stageDir: join(temp, 'stage'),
      outPath: wgtPath,
    });
    const { entries, map } = unpackWgtToDir(wgtPath, unpacked);
    assert.equal(entries[0].name, 'config.xml');
    const configXml = map.get('config.xml').toString('utf8');
    assert.ok(configXml.includes('ntjrProbe0.NightjarProbe'));
    assert.ok(configXml.includes('http://tizen.org/privilege/filesystem.read'));
    assert.ok(configXml.includes('http://tizen.org/privilege/filesystem.write'));
    assert.ok(configXml.includes('http://developer.samsung.com/privilege/network.public'));
    assert.ok(!configXml.includes('use.game.mode'), 'probe must not force Game Mode on Tizen 9/10');
    assert.ok(map.has('probe.js') && map.has('probe-worker.js'));
    assert.ok(built.bundledWasm, 'expected built nightjar_tizen_wasm.wasm bundled into probe');

    const verified = verifyWgtBuffer(readFileSync(wgtPath));
    assert.equal(verified.ok, true, verified.errors.join('; '));

    browser = await launchChromium();
    if (!browser) {
      t.skip('No local Chromium found');
      return;
    }

    const wasmBase64 = map.get('nightjar_tizen_wasm.wasm').toString('base64');
    const runtimeSrc = map.get('tizen-wasm-runtime.js').toString('utf8');
    const probeWorkerSrc = map.get('probe-worker.js').toString('utf8');
    const workerBootstrap = `
      function StubErrorCodes() {}
      Object.defineProperties(StubErrorCodes, {
        EAGAIN: { value: 11, enumerable: false },
        EWOULDBLOCK: { value: 11, enumerable: false },
        EINPROGRESS: { value: 115, enumerable: false },
        ECONNREFUSED: { value: 111, enumerable: false },
      });
      self.tizentvwasm = {
        SockFlags: { SOCK_NONBLOCK: 2048, SOCK_CLOEXEC: 524288 },
        PollFlags: { POLLIN: 1, POLLOUT: 4 },
        ErrorCodes: StubErrorCodes,
        NetAddress: function (f, b, p) { this.family = f; this.bytes = new Uint8Array(b); this.port = p; },
        InetAddress: function (b) { this.bytes = new Uint8Array(b); },
        IpMreq: function (g, i) { this.multiaddr = g; this.interface = i; },
        PollFd: function (fd, ev) { this.fd = fd; this.events = ev; this.revents = 0; },
        SideThreadElementaryMediaTrack: {
          appendPacketSync: function (tid, pkt, data) {
            if (arguments.length < 3) throw new TypeError('3 args required');
            if (!pkt.isKeyFrame || !data.byteLength) throw new Error('bad pkt');
          },
        },
        SocketsManager: {
          create: function () { return 1; },
          bind: function () {},
          connect: function () { throw new Error('EINPROGRESS'); },
          poll: function () { return 1; },
          setSockOpt: function () {},
          getSockOpt: function () { return 111; },
          close: function () {},
          getErrorCode: function () { return 115; },
        },
      };
      ${runtimeSrc}
      ${probeWorkerSrc}
    `;

    const indexPath = join(unpacked, 'index.html');
    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      `<script>
        ${buildStrictBrowserTizenScript({ configXml, tvIp: '203.0.113.42', includeEmss: true, includeFilesystem: true })}
        window.__nightjarCreateProbeWorker = () => new Worker(URL.createObjectURL(new Blob([${JSON.stringify(workerBootstrap)}], { type: 'application/javascript' })));
        window.fetch = async (url) => {
          if (String(url).includes('nightjar_tizen_wasm.wasm')) {
            const raw = atob(${JSON.stringify(wasmBase64)});
            const b = new Uint8Array(raw.length);
            for (let i = 0; i < raw.length; i++) b[i] = raw.charCodeAt(i);
            return { ok: true, arrayBuffer: async () => b.buffer };
          }
          throw new Error('blocked');
        };
      </script>`,
    );
    writeFileSync(indexPath, html);

    const { cdp } = browser;
    await cdp.send('Page.navigate', { url: pathToFileURL(indexPath).href });
    const report = await waitUntil(() => cdp.eval('globalThis.__nightjarProbeReport || null'), 10_000, 120);

    assert.equal(report.schema, 'nightjar.tizen.probe.v3');
    assert.equal(report.personalDataIncluded, false);
    assert.equal(report.hasTizenTvWasm, true);
    assert.equal(report.networkInfo.hasLocalIp, true);
    assert.equal(report.screenSaver.toggleOk, true);
    assert.equal(report.savedTo, 'documents/nightjar-tizen-probe-report.json');
    // Strict EMSS state machine (async closed->open-pending ignoring early play) MUST pass in probe too!
    assert.equal(report.emssLive.ultraLow.ok, true, JSON.stringify(report.emssLive.ultraLow));
    assert.equal(report.emssLive.ultraLow.ctorMode, 'construct-with-modes');
    assert.equal(report.emssLive.ultraLow.addMode, 'async');
    assert.ok(report.emssLive.ultraLow.transitions.includes('sourceopenpending'));
    assert.ok(report.emssLive.ultraLow.transitions.includes('video.play'));
    assert.ok(report.emssLive.ultraLow.transitions.includes('trackopen:video'));
    assert.equal(report.emssLive.ultraLow.workerAppend.ok, true);
    assert.equal(report.emssLive.low.ok, true, JSON.stringify(report.emssLive.low));
    assert.equal(report.emssLive.low.workerAppend.ok, true);
    assert.equal(report.workerProbe.pureMvpWasmOk, true);
    assert.equal(report.workerProbe.engineWasmInstantiated, true);
    assert.equal(report.workerProbe.wasiClockAndRandom.ok, true);
    assert.equal(report.workerProbe.bind5353Ok, true);
    assert.equal(report.workerProbe.multicastJoinOk, true);
    assert.equal(report.workerProbe.errorCodes && report.workerProbe.errorCodes.EINPROGRESS, 115);
    assert.equal(report.workerProbe.errorCodes && report.workerProbe.errorCodes.ECONNREFUSED, 111);
    assert.equal(report.validators.video.hevc_4k60_hdr10, 'ConfigSupported');
    assert.equal(report.validators.audio.pcm_5_1_48k, 'ConfigSupported');

    const savedJson = await cdp.eval('window.__savedFiles["nightjar-tizen-probe-report.json"] || ""');
    assert.ok(savedJson.includes('"savedTo": "documents/nightjar-tizen-probe-report.json"'));

    const summaryBottom = await cdp.eval('document.getElementById("summary").getBoundingClientRect().bottom');
    assert.ok(summaryBottom < 1000, `probe summary overflows 1080p screen (${summaryBottom}px)`);

    const serialized = JSON.stringify(report);
    assert.ok(!/duid|serial|mac|192\.168\.|10\.0\.|127\.0\.0\.1|203\.0\.113\.42/i.test(serialized), serialized);
  } finally {
    if (browser) await browser.close();
    rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
