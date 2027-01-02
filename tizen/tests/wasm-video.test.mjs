// Node tests for the compiled `nightjar_tizen_wasm.wasm` module and strict Samsung EMSS host:
// - H.264 1080p60 & 4K60 HEVC Main10 HDR10 RTP+FEC playback into stubbed EMSS
// - 3-arg ValidateVideoConfig + ultra-low->normal fallback + 1-arg ValidateAudioConfig
// - Strict EMSS async state machine (closed -> open-pending ignoring early play -> open -> await close -> destroy)
// - Legacy Tizen 5.5 behavior & fail-closed CSPRNG security check

import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { HERE, WASM_PATH, loadTizenScriptsInVm } from './test-harness.mjs';
import { createTizenWasmStub, validateEmssVideoConfig } from './tizen-stub.mjs';
import { createLoopbackSocketsManager } from './tizen-sockets-bridge.mjs';

const FIXTURE_PATH = join(HERE, 'tests', 'fixtures', 'video_streams.json');

function hexToBytes(hex) {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

function loadRuntimeAndEmss(overrides = {}) {
  const sb = loadTizenScriptsInVm(
    ['app/tizen-tv-quirks.js', 'app/tizen-wasm-runtime.js', 'app/tizen-emss-host.js'],
    overrides,
  );
  return { runtime: sb.NightjarTizenWasm, emssHost: sb.NightjarTizenEmssHost };
}

test('compiled nightjar_tizen_wasm.wasm plays back H.264 1080p60 RTP+FEC stream into stubbed EMSS', async () => {
  assert.ok(existsSync(WASM_PATH), `Missing built wasm at ${WASM_PATH}`);
  const stream = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8')).h264_1080p60;
  const { runtime } = loadRuntimeAndEmss();
  const stub = createTizenWasmStub();

  const mod = await runtime.instantiate(readFileSync(WASM_PATH), {
    tizentvwasm: stub.tizentvwasm,
    isWorker: true,
  });
  assert.equal(mod.engineInfo().crate, 'nightjar-tizen-wasm');
  assert.equal(mod.engineInfo().target, 'wasm32-wasip1');
  const selfTest = mod.probeSelfTest();
  assert.equal(selfTest.ok, true);
  assert.equal(mod.selectVideoMime(0x0001, 1920, 1080, 60), 'video/mp4; codecs="avc1.64002A"');
  assert.equal(mod.selectVideoMime(0x0200, 3840, 2160, 120), 'video/mp4; codecs="hev1.2.4.L156.B0"');
  assert.equal(mod.selectVideoMime(0x2000, 3840, 2160, 60), 'video/mp4; codecs="av01.0.13M.10"');

  mod.openVideo({
    videoFormat: stream.videoFormat,
    width: stream.width,
    height: stream.height,
    fps: stream.fps,
    packetSize: stream.packetSize,
    latencyMode: 2,
  });
  for (const [nowUs, hex] of stream.datagrams) mod.pushVideoDatagram(hexToBytes(hex), nowUs);
  const stats = mod.videoStats();
  mod.closeVideo();

  const source = stub.recorded.sources[0];
  assert.deepEqual(source.constructorArgs, ['latency-mode-ultra-low', 'rendering-mode-media-element']);
  assert.equal(source.closed, true);
  assert.equal(source.tracks[0].config.mimeType, stream.expectedMime);
  assert.equal(stats.frames_submitted, stream.expectedFrames.length);
  assert.equal(stats.fec_recovered_packets, stream.expectedFecRecovered);
  assert.equal(stats.append_errors, 0);
  assert.equal(stub.recorded.appendedPackets.length, stream.expectedFrames.length);

  let lastPts = -1;
  for (let i = 0; i < stream.expectedFrames.length; i++) {
    const got = stub.recorded.appendedPackets[i];
    const want = stream.expectedFrames[i];
    assert.equal(got.packet.isKeyFrame, want.keyframe);
    assert.equal(got.packet.sessionId, 1);
    assert.ok(got.packet.pts > lastPts);
    lastPts = got.packet.pts;
    const expected = hexToBytes(want.payloadHex);
    assert.ok(got.data.length >= expected.length, `payload shorter than expected (${got.data.length} < ${expected.length})`);
    assert.deepEqual(got.data.subarray(0, expected.length), expected);
    for (let k = expected.length; k < got.data.length; k++) {
      assert.equal(got.data[k], 0, `non-zero trailing byte at ${k}`);
    }
  }
});

test('compiled nightjar_tizen_wasm.wasm plays back 4K60 HEVC Main10 HDR10 RTP+FEC stream', async () => {
  const stream = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8')).hevc_4k60_hdr10;
  const { runtime } = loadRuntimeAndEmss();
  const stub = createTizenWasmStub();
  const mod = await runtime.instantiate(readFileSync(WASM_PATH), {
    tizentvwasm: stub.tizentvwasm,
    isWorker: true,
  });
  mod.openVideo({
    videoFormat: stream.videoFormat,
    width: stream.width,
    height: stream.height,
    fps: stream.fps,
    packetSize: stream.packetSize,
    latencyMode: 2,
  });
  for (const [nowUs, hex] of stream.datagrams) mod.pushVideoDatagram(hexToBytes(hex), nowUs);
  const stats = mod.videoStats();
  mod.closeVideo();

  assert.equal(stub.recorded.sources[0].tracks[0].config.mimeType, 'video/mp4; codecs="hev1.2.4.L153.B0"');
  assert.equal(stats.frames_submitted, stream.expectedFrames.length);
  assert.equal(stats.fec_recovered_packets, stream.expectedFecRecovered);
});

test('probeVideoCodecs passes all 3 Samsung ValidateVideoConfig arguments and handles ultra-low fallback + ValidateAudioConfig', () => {
  const { emssHost } = loadRuntimeAndEmss();
  const candidates = [
    { formatBit: 0x0001, label: 'H.264', mimeType: 'video/mp4; codecs="avc1.64002A"', width: 1920, height: 1080, fps: 60 },
    { formatBit: 0x0100, label: 'HEVC', mimeType: 'video/mp4; codecs="hev1.1.6.L123.B0"', width: 1920, height: 1080, fps: 60 },
  ];
  const stub = createTizenWasmStub();
  const res = emssHost.probeVideoCodecs(stub.tizentvwasm, candidates, { latencyMode: 2 });
  assert.equal(res.validatorAvailable, true);
  assert.equal(res.supportedMask, 0x0101, JSON.stringify(res.results));
  assert.equal(res.latencyModeUsed, 'latency-mode-ultra-low');
  assert.equal(res.fallbackToSafeLatency, false);

  // TV rejecting ultra-low latency falls back to latency-mode-normal when allowSafeLatencyFallback is true.
  const noUltraStub = createTizenWasmStub({ rejectUltraLowVideo: true, rejectSurroundAudio: true });
  const fallbackRes = emssHost.probeVideoCodecs(noUltraStub.tizentvwasm, candidates, {
    latencyMode: 2,
    allowSafeLatencyFallback: true,
  });
  assert.equal(fallbackRes.supportedMask, 0x0101);
  assert.equal(fallbackRes.latencyModeUsed, 'latency-mode-normal');
  assert.equal(fallbackRes.fallbackToSafeLatency, true);

  // Q11 ValidateAudioConfig catches surround rejection while accepting Stereo.
  assert.equal(emssHost.probeAudioConfig(noUltraStub.tizentvwasm, 6, 48000).supported, false);
  assert.equal(emssHost.probeAudioConfig(noUltraStub.tizentvwasm, 2, 48000).supported, true);
});

test('strict EMSS state machine enforces detached->sourceclosed->addAsync->open->open-pending->play->trackopen->await close->destroy', async () => {
  const { emssHost } = loadRuntimeAndEmss();
  const stub = createTizenWasmStub({ strictStateMachine: true });
  const pair = stub.createVideoAndUrlPair();
  const host = emssHost.createEmssHost({ tizentvwasm: stub.tizentvwasm, URL: pair.URL });

  assert.notEqual(validateEmssVideoConfig({ mimeType: 'video/mp4; codecs="avc1.640028"', width: 1920, height: 1080, framerateNum: 60 }), 'ConfigSupported');
  assert.notEqual(validateEmssVideoConfig({ mimeType: 'video/mp4; codecs="hvc1.1.6.L153.B0"', width: 3840, height: 2160, framerateNum: 60 }), 'ConfigSupported');
  assert.notEqual(validateEmssVideoConfig({ mimeType: 'video/av1', width: 3840, height: 2160, framerateNum: 60 }), 'ConfigSupported');
  assert.notEqual(validateEmssVideoConfig({ mimeType: 'video/mp4; codecs="hev1.2.4.L153.B0"', width: 3840, height: 2160, framerateNum: 120 }), 'ConfigSupported');

  const handles = await host.openMedia({
    videoElement: pair.videoEl,
    mimeType: 'video/mp4; codecs="hev1.2.4.L156.B0"',
    width: 3840,
    height: 2160,
    fps: 120,
    latencyMode: 2,
    audioChannels: 6,
  });
  assert.equal(handles.ctorMode, 'construct-with-modes');
  assert.equal(handles.addMode, 'async');
  assert.equal(handles.hasNativeSessionId, true);
  assert.equal(pair.videoEl.playCalled, true);
  assert.equal(stub.recorded.counters.ignoredEarlyPlays, 0, 'must never call video.play() before open-pending');
  assert.ok(handles.transitions.indexOf('sourceopenpending') < handles.transitions.indexOf('video.play'));
  assert.ok(handles.transitions.includes('sourceopen'));
  assert.ok(handles.transitions.includes('trackopen:video'));
  assert.ok(handles.transitions.includes('trackopen:audio'));

  await host.close();
  assert.equal(stub.recorded.sources[0].closed, true);
  assert.equal(stub.recorded.sources[0].destroyed, true);
});

test('legacy Tizen 5.5 omits packet.sessionId and classifies message-only append errors without err.name', async () => {
  const stream = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8')).h264_1080p60;
  const { runtime } = loadRuntimeAndEmss();
  const stub = createTizenWasmStub({ legacyTizen55: true });
  const mod = await runtime.instantiate(readFileSync(WASM_PATH), {
    tizentvwasm: stub.tizentvwasm,
    isWorker: true,
  });
  mod.openVideo({
    videoFormat: stream.videoFormat,
    width: stream.width,
    height: stream.height,
    fps: stream.fps,
    packetSize: stream.packetSize,
    latencyMode: 2,
  });
  for (const [nowUs, hex] of stream.datagrams) mod.pushVideoDatagram(hexToBytes(hex), nowUs);
  mod.closeVideo();

  assert.deepEqual(stub.recorded.sources[0].constructorArgs, ['low-latency']);
  assert.equal(stub.recorded.appendedPackets.length, stream.expectedFrames.length);
  assert.equal(stub.recorded.appendedPackets[0].packet.sessionId, undefined);
});

test('SECURITY: random_get fails closed without crypto.getRandomValues (never falls back to Math.random)', async () => {
  const { runtime } = loadRuntimeAndEmss({ crypto: null });
  const stub = createTizenWasmStub();
  const mod = await runtime.instantiate(readFileSync(WASM_PATH), {
    tizentvwasm: stub.tizentvwasm,
    crypto: null,
    isWorker: true,
  });
  const selfTest = mod.probeSelfTest();
  assert.equal(selfTest.random_ok, false);
  assert.equal(selfTest.ok, false);
  assert.throws(() => mod.generateIdentity(), /random|rng|failed|key/i);
});

test('fails safely on unsupported 144 FPS, TV-rejected codec, and missing tizentvwasm', async () => {
  const { runtime } = loadRuntimeAndEmss();
  const wasmBytes = readFileSync(WASM_PATH);

  const stub1 = createTizenWasmStub();
  const mod1 = await runtime.instantiate(wasmBytes, { tizentvwasm: stub1.tizentvwasm });
  assert.throws(() => mod1.openVideo({ videoFormat: 0x0100, width: 3840, height: 2160, fps: 144 }), /max 120 FPS/);
  assert.equal(stub1.recorded.sources.length, 0);

  const stub2 = createTizenWasmStub({ rejectVideoMime: 'video/mp4; codecs="hev1.2.4.L153.B0"' });
  const mod2 = await runtime.instantiate(wasmBytes, { tizentvwasm: stub2.tizentvwasm });
  assert.throws(() => mod2.openVideo({ videoFormat: 0x0200, width: 3840, height: 2160, fps: 60 }), /rejected/);

  const mod3 = await runtime.instantiate(wasmBytes, { tizentvwasm: undefined });
  assert.throws(() => mod3.openVideo({ videoFormat: 0x0001, width: 1920, height: 1080, fps: 60 }), /unavailable/);
});

test('stand-in matches Samsung Tizen 6.0 emulator quirks (prototype validators, trackopen before sourceopen, ErrorCodes function, SockFlags 2048, empty poll sleep)', async () => {
  const { emssHost } = loadRuntimeAndEmss();
  const stub = createTizenWasmStub({ strictStateMachine: true, tizen60Quirks: true });
  assert.equal(typeof stub.tizentvwasm.ErrorCodes, 'function');
  assert.equal(stub.tizentvwasm.ErrorCodes.EINPROGRESS, 115);
  assert.equal(stub.tizentvwasm.SockFlags.SOCK_NONBLOCK, 2048);
  assert.equal(stub.tizentvwasm.ElementaryMediaTrack.ValidateVideoConfig, undefined);
  assert.equal(typeof stub.tizentvwasm.ElementaryMediaTrack.prototype.ValidateVideoConfig, 'function');
  assert.throws(() => stub.tizentvwasm.ElementaryMediaTrack.prototype.ValidateVideoConfig({}, 'latency-mode-ultra-low', 'rendering-mode-media-element'), TypeError);

  // probeVideoCodecs gracefully reports validatorAvailable=false on Tizen 6.0 without crashing
  const probed = emssHost.probeVideoCodecs(stub.tizentvwasm, [
    { formatBit: 0x0001, label: 'H.264', mimeType: 'video/mp4; codecs="avc1.64002A"', width: 1920, height: 1080, fps: 60 },
  ]);
  assert.equal(probed.validatorAvailable, false);
  assert.equal(probed.supportedMask, 0x0001);

  // EMSS opens cleanly when trackopen fires BEFORE sourceopen (observed on real Tizen 6.0 emulator)
  const pair = stub.createVideoAndUrlPair();
  const host = emssHost.createEmssHost({ tizentvwasm: stub.tizentvwasm, URL: pair.URL });
  const handles = await host.openMedia({
    videoElement: pair.videoEl,
    mimeType: 'video/mp4; codecs="avc1.64002A"',
    width: 1920,
    height: 1080,
    fps: 60,
    latencyMode: 2,
    audioChannels: 2,
  });
  assert.ok(handles.transitions.indexOf('trackopen:video') < handles.transitions.indexOf('sourceopen'));
  await host.close();

  // SocketsManager.poll([], 50) sleeps ~50ms and returns 0 (observed on real Tizen 6.0 emulator)
  const bridge = await createLoopbackSocketsManager();
  try {
    const t0 = performance.now();
    const rc = bridge.socketsManager.poll([], 50);
    const dt = performance.now() - t0;
    assert.equal(rc, 0);
    assert.ok(dt >= 35, `expected poll([], 50) to sleep >=35ms like Tizen emulator, got ${dt.toFixed(1)}ms`);
  } finally {
    await bridge.shutdown();
  }

  // Tizen 7.0.0 emulator ValidateVideoConfig exact verdicts
  assert.equal(validateEmssVideoConfig({ mimeType: 'video/av1', width: 3840, height: 2160, framerateNum: 60 }), 'ConfigInvalidMimeTypeError');
  assert.equal(validateEmssVideoConfig({ mimeType: 'video/mp4; codecs="av01.0.14M.10"', width: 3840, height: 2160, framerateNum: 120 }), 'ConfigInvalidFramerateError');

  // mapSocketError handles standard Linux errnos even if ErrorCodes is absent
  const { runtime } = loadRuntimeAndEmss();
  assert.equal(runtime.mapSocketError({ SocketsManager: { getErrorCode: () => 98 } }, 1), -98);
  assert.equal(runtime.mapSocketError({ SocketsManager: { getErrorCode: () => 101 } }, 1), -101);
  assert.equal(runtime.mapSocketError({ SocketsManager: { getErrorCode: () => 113 } }, 1), -113);
});
