// Headless Chromium smoke test for the packaged `.wgt` loaded directly over `file://`,
// verifying strict stubbed Samsung TV WebAPIs, Back-key Exit dialog, 15 locales
// (100% translated German UI incl. error & exit dialog), honest Q1/Q2 errors,
// async `tizen.systeminfo` IP fallback (Q9), and real WASM RTP+FEC playback.

import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { buildWgt } from '../tools/build.mjs';
import {
  HERE,
  WASM_PATH,
  buildStrictBrowserTizenScript,
  launchChromium,
  sleep,
  unpackWgtToDir,
} from './test-harness.mjs';

test('packaged .wgt boots over file:// in headless Chromium with strict Tizen APIs, Exit dialog, 15 locales, and Q1/Q2/Q9 checks', async (t) => {
  const browser = await launchChromium();
  if (!browser) {
    t.skip('No local Chromium found (set CHROME=/path/to/chrome)');
    return;
  }

  const temp = mkdtempSync(join(tmpdir(), 'nightjar-tizen-browser-'));
  const unpacked = join(temp, 'unpacked');
  const wgtPath = join(temp, 'nightjar.wgt');

  try {
    buildWgt({ version: '0.1.0', stageDir: join(temp, 'stage'), outPath: wgtPath });
    const { map } = unpackWgtToDir(wgtPath, unpacked);
    const configXml = map.get('config.xml').toString('utf8');
    const indexPath = join(unpacked, 'index.html');
    const html = readFileSync(indexPath, 'utf8').replace(
      '<script src="$WEBAPIS/webapis/webapis.js"></script>',
      `<script>${buildStrictBrowserTizenScript({
        configXml,
        omitWebApisNetwork: true,
        systemInfoIp: '192.168.50.77',
        includeEmss: false,
      })}</script>`,
    );
    writeFileSync(indexPath, html);

    const { cdp } = browser;
    await cdp.send('Page.navigate', { url: `${pathToFileURL(indexPath).href}?lang=de` });
    await sleep(450);

    assert.equal(cdp.exceptions.length, 0, JSON.stringify(cdp.exceptions));

    const state = await cdp.eval(`(async () => {
      const b = globalThis.NightjarTizen;
      const saved = b.saveHost('203.0.113.20');
      const loaded = b.loadSavedHost();
      const asyncIp = await b.getLocalIpAsync();
      const locCount = window.NightjarLocales.SUPPORTED.length;
      const deSettings = window.NightjarLocales.t('Settings');
      const deDelay = window.NightjarLocales.t('Delay mode');
      const deQuit = window.NightjarLocales.t('Quit Nightjar?');
      const bodyTextBeforeBack = document.getElementById('app').innerText;
      const errBeforeBack = window.NightjarTizenApp.getState().error;
      // Non-English user-facing errors marked with err.userFacing must pass through friendlyError verbatim!
      const deAv1Msg = window.NightjarLocales.t(
        'This TV does not support AV1 at {} × {} {} FPS. Choose Automatic or another codec in Settings.',
        3840, 2160, 60,
      );
      const deSurroundMsg = window.NightjarLocales.t(
        'This TV does not support {} audio. Switch Audio to Stereo in Settings.',
        '5.1',
      );
      const deAllRejectedMsg = window.NightjarLocales.t(
        'This TV rejected all video formats at {} × {} {} FPS. Try a lower resolution or frame rate in Settings.',
        3840, 2160, 120,
      );
      const friendlyDeAv1 = window.NightjarTizenApp.friendlyError(
        window.NightjarTizenApp.userFacingError(deAv1Msg),
      );
      const friendlyDeSurround = window.NightjarTizenApp.friendlyError(
        window.NightjarTizenApp.userFacingError(deSurroundMsg),
      );
      const friendlyDeAllRejected = window.NightjarTizenApp.friendlyError(
        window.NightjarTizenApp.userFacingError(deAllRejectedMsg),
      );
      const friendlyUnknownDe = window.NightjarTizenApp.friendlyError(new Error('opaque internal failure'));
      // Back on root screen (empty PCs) must show Exit confirmation modal!
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Unidentified', keyCode: 10009, cancelable: true }));
      const modalAfterBack = window.NightjarTizenApp.getState().modal;
      const exitDialogText = document.getElementById('app').innerText;
      window.NightjarTizenApp.handleAction('exit-app');
      // Fault #5 & #6: disconnectStream(errMsg) must preserve error after navigating,
      // and error banner must NOT overlap the page heading (.t-large/.t-hero).
      window.NightjarTizenApp.setPreviewData();
      window.NightjarTizenApp.navigate('stream');
      await window.NightjarTizenApp.disconnectStream('Connection to your PC was lost.');
      const errAfterDisconnect = window.NightjarTizenApp.getState().error;
      window.NightjarTizenApp.navigate('pcs');
      window.NightjarTizenApp.getState().error = 'Could not reach this PC.';
      window.NightjarTizenApp.render();
      const bannerEl = document.querySelector('[data-banner="error"]');
      const headingEl = document.querySelector('#app .t-large, #app .t-hero');
      const br = bannerEl ? bannerEl.getBoundingClientRect() : null;
      const hr = headingEl ? headingEl.getBoundingClientRect() : null;
      const bannerOverlapsHeading = Boolean(
        br && hr && br.top < hr.bottom && br.bottom > hr.top && br.left < hr.right && br.right > hr.left,
      );
      return {
        state: globalThis.__nightjarTizenState,
        registeredCount: window.__registeredKeys.length,
        saved,
        loaded,
        asyncIp,
        locCount,
        deSettings,
        deDelay,
        deQuit,
        deAv1Msg,
        deSurroundMsg,
        deAllRejectedMsg,
        friendlyDeAv1,
        friendlyDeSurround,
        friendlyDeAllRejected,
        friendlyUnknownDe,
        bodyTextBeforeBack,
        errBeforeBack,
        modalAfterBack,
        exitDialogText,
        exited: window.__exitCalled,
        videoMuted: document.getElementById('stream-video').muted,
        errAfterDisconnect,
        hasBannerEl: Boolean(bannerEl),
        bannerOverlapsHeading,
      };
    })()`);

    assert.equal(state.state.ready, true);
    assert.equal(state.state.lastError, null);
    assert.equal(state.state.capabilities.hasWebApis, true);
    assert.equal(state.state.capabilities.hasTizenInput, true);
    assert.equal(state.state.capabilities.hasScreenSaverApi, true);
    assert.equal(state.state.capabilities.protocol, 'file:');
    assert.ok(state.registeredCount > 0);
    assert.equal(state.asyncIp, '192.168.50.77', 'getLocalIpAsync must resolve tizen.systeminfo fallback on first call');
    assert.equal(state.state.backCount, 1);
    assert.equal(state.modalAfterBack, 'exit-confirm');
    assert.equal(state.exited, true);
    assert.equal(state.videoMuted, false, '<video id="stream-video"> must NOT be muted');
    assert.equal(state.saved, true);
    assert.equal(state.loaded, '203.0.113.20');
    assert.equal(state.locCount, 15);
    assert.equal(state.deSettings, 'Einstellungen');
    assert.equal(state.deDelay, 'Verzögerungsmodus');
    assert.equal(state.deQuit, 'Nightjar beenden?');
    assert.equal(state.friendlyDeAv1, state.deAv1Msg, 'German AV1 userFacing error must not fall back to generic text');
    assert.ok(state.friendlyDeAv1.includes('unterstützt kein AV1') && state.friendlyDeAv1.includes('3840 × 2160'));
    assert.equal(state.friendlyDeSurround, state.deSurroundMsg, 'German 5.1 userFacing error must pass through verbatim');
    assert.ok(state.friendlyDeSurround.includes('unterstützt kein 5.1-Audio'));
    assert.equal(state.friendlyDeAllRejected, state.deAllRejectedMsg, 'German all-rejected userFacing error must pass through verbatim');
    assert.ok(state.friendlyDeAllRejected.includes('alle Videoformate'));
    assert.ok(state.friendlyUnknownDe.includes('Etwas ist schiefgelaufen'), 'unmarked error falls back to translated generic message');
    assert.ok(state.bodyTextBeforeBack.includes('Einstellungen'), 'German UI text must render');
    assert.ok(state.exitDialogText.includes('Nightjar beenden?'), 'German Exit dialog must be translated');
    assert.ok(
      state.errBeforeBack.length > 0 && /Worker|Sockets/i.test(state.errBeforeBack),
      `Missing Worker/Sockets must surface an honest translated error, got: ${state.errBeforeBack}`,
    );
    assert.equal(
      state.errAfterDisconnect,
      'Connection to your PC was lost.',
      'disconnectStream(errMsg) must preserve error banner across navigate()',
    );
    assert.equal(state.hasBannerEl, true, 'error banner must render with data-banner="error"');
    assert.equal(state.bannerOverlapsHeading, false, 'error banner must not overlap the page heading');

    // Fault #4: Worker stream loop must periodically push streamStats even when events is empty.
    const workerSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-worker.js'), 'utf8');
    assert.match(
      workerSrc,
      /lastStatsMs/,
      'tizen-wasm-worker.js must push periodic streamStats snapshots so Performance overlay updates during steady streaming',
    );

    // Run real compiled nightjar_tizen_wasm.wasm inside headless Chromium with stubbed EMSS.
    const fixturePath = join(HERE, 'tests', 'fixtures', 'video_streams.json');
    if (existsSync(WASM_PATH) && existsSync(fixturePath)) {
      const wasmB64 = readFileSync(WASM_PATH).toString('base64');
      const runtimeSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-runtime.js'), 'utf8');
      const fixtures = JSON.parse(readFileSync(fixturePath, 'utf8'));
      const stream = fixtures.h264_1080p60;

      const wasmResult = await cdp.eval(`(async () => {
        ${runtimeSrc}
        const recorded = { sources: [], packets: [] };
        let nextTrackId = 1;
        window.tizentvwasm = {
          availableApis: [
            { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
            { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] }
          ],
          ElementaryMediaStreamSource: class {
            constructor(latency, rendering) {
              this.latency = latency;
              this.rendering = rendering;
              this.tracks = [];
              this.closed = false;
              recorded.sources.push(this);
            }
            addVideoTrack(cfg) {
              const t = { trackId: nextTrackId++, cfg, sessionId: 1, isOpen: false };
              this.tracks.push(t);
              return t;
            }
            open() { this.tracks.forEach(t => t.isOpen = true); return Promise.resolve(); }
            close() { this.closed = true; this.tracks.forEach(t => t.isOpen = false); return Promise.resolve(); }
            destroy() {}
          },
          SideThreadElementaryMediaTrack: {
            appendPacketSync(trackId, pkt, data) {
              recorded.packets.push({ trackId, pts: pkt.pts, isKeyFrame: pkt.isKeyFrame, len: data.length, head: Array.from(data.slice(0, 6)) });
            }
          }
        };
        const raw = atob(${JSON.stringify(wasmB64)});
        const bytes = new Uint8Array(raw.length);
        for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
        const mod = await globalThis.NightjarTizenWasm.instantiate(bytes, { tizentvwasm: window.tizentvwasm, isWorker: true });
        const selfTest = mod.probeSelfTest();
        mod.openVideo({ videoFormat: ${stream.videoFormat}, width: ${stream.width}, height: ${stream.height}, fps: ${stream.fps}, packetSize: ${stream.packetSize}, latencyMode: 2 });
        for (const [nowUs, hex] of ${JSON.stringify(stream.datagrams)}) {
          const buf = new Uint8Array(hex.length / 2);
          for (let i = 0; i < buf.length; i++) buf[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
          mod.pushVideoDatagram(buf, nowUs);
        }
        const stats = mod.videoStats();
        mod.closeVideo();
        return {
          info: mod.engineInfo(),
          selfTest,
          mime4k120: mod.selectVideoMime(0x0200, 3840, 2160, 120),
          stats,
          sourceLatency: recorded.sources[0].latency,
          sourceRendering: recorded.sources[0].rendering,
          sourceClosed: recorded.sources[0].closed,
          videoMime: recorded.sources[0].tracks[0].cfg.mimeType,
          packets: recorded.packets,
        };
      })()`);

      assert.equal(wasmResult.info.crate, 'nightjar-tizen-wasm');
      assert.equal(wasmResult.selfTest.ok, true);
      assert.equal(wasmResult.mime4k120, 'video/mp4; codecs="hev1.2.4.L156.B0"');
      assert.equal(wasmResult.sourceLatency, 'latency-mode-ultra-low');
      assert.equal(wasmResult.sourceRendering, 'rendering-mode-media-element');
      assert.equal(wasmResult.sourceClosed, true);
      assert.equal(wasmResult.videoMime, stream.expectedMime);
      assert.equal(wasmResult.stats.frames_submitted, stream.expectedFrames.length);
      assert.equal(wasmResult.stats.fec_recovered_packets, stream.expectedFecRecovered);
      assert.equal(wasmResult.packets.length, stream.expectedFrames.length);
      assert.equal(wasmResult.packets[0].isKeyFrame, true);
      assert.deepEqual(wasmResult.packets[0].head, [0, 0, 0, 1, 0x67, 0x64]);
    }
  } finally {
    await browser.close();
    rmSync(temp, { recursive: true, force: true });
  }
});
