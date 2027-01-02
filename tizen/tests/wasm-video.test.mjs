// End-to-end Node.js tests executing the real compiled `nightjar_tizen_wasm.wasm`
// (`wasm32-wasip1`) against STRICT stubbed Samsung `tizentvwasm` objects:
//   - H.264 1080p60 & HEVC 4K60 Main10 HDR10 RTP+FEC video playback
//   - Strict EMSS state machine (`detached -> sourceclosed -> add*TrackAsync -> open ->
//     open-pending -> video.play -> sourceopen + trackopen -> await close -> destroy`)
//   - Strict ValidateVideoConfig rejecting broken MIME/level strings & no-AV1 TVs
//   - Legacy Tizen 5.5 error messages (no `.name`) & rejecting `packet.sessionId`
//   - Fail-closed CSPRNG (`random_get` without `crypto.getRandomValues` refuses keygen)
//   - Zero `i64` over JS<->WASM border (`clock_time_get` runs through pure-MVP Wasm thunk)

import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { createTizenWasmStub, validateEmssVideoConfig } from './tizen-stub.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const WASM_PATH = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);
const QUIRKS_PATH = join(HERE, 'app', 'tizen-tv-quirks.js');
const RUNTIME_PATH = join(HERE, 'app', 'tizen-wasm-runtime.js');
const EMSS_HOST_PATH = join(HERE, 'app', 'tizen-emss-host.js');
const FIXTURE_PATH = join(HERE, 'tests', 'fixtures', 'video_streams.json');

function loadRuntimeAndEmss(extraGlobals = {}) {
  const sandbox = {
    globalThis: null,
    console,
    setTimeout,
    clearTimeout,
    TextDecoder,
    TextEncoder,
    Uint8Array,
    DataView,
    Map,
    Array,
    Object,
    Math,
    Date,
    Error,
    TypeError,
    Promise,
    WebAssembly,
    crypto: globalThis.crypto,
    performance: globalThis.performance,
    URL: {
      createObjectURL: () => 'blob:tizen-stub/emss-0',
      revokeObjectURL: () => {},
    },
    ...extraGlobals,
  };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(readFileSync(QUIRKS_PATH, 'utf8'), sandbox, { filename: QUIRKS_PATH });
  vm.runInNewContext(readFileSync(RUNTIME_PATH, 'utf8'), sandbox, { filename: RUNTIME_PATH });
  vm.runInNewContext(readFileSync(EMSS_HOST_PATH, 'utf8'), sandbox, { filename: EMSS_HOST_PATH });
  return {
    runtime: sandbox.NightjarTizenWasm,
    emssHost: sandbox.NightjarTizenEmssHost,
  };
}

function hexToBytes(hex) {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function assertPayloadMatches(actual, expected) {
  assert.ok(
    actual.length >= expected.length,
    `decoded payload shorter than expected (${actual.length} < ${expected.length})`,
  );
  assert.deepEqual(actual.subarray(0, expected.length), expected);
  for (let i = expected.length; i < actual.length; i++) {
    assert.equal(actual[i], 0, `unexpected non-zero trailing byte at offset ${i}`);
  }
}

test('compiled nightjar_tizen_wasm.wasm plays back H.264 1080p60 RTP+FEC stream into stubbed EMSS', async () => {
  assert.ok(existsSync(WASM_PATH), `Missing built wasm at ${WASM_PATH}`);
  const fixtures = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8'));
  const stream = fixtures.h264_1080p60;
  const { runtime } = loadRuntimeAndEmss();
  const stub = createTizenWasmStub();
  const videoElement = { src: '', playCalled: false, play() { this.playCalled = true; return Promise.resolve(); } };

  const mod = await runtime.instantiate(readFileSync(WASM_PATH), {
    tizentvwasm: stub.tizentvwasm,
    videoElement,
    isWorker: true,
  });

  const info = mod.engineInfo();
  assert.equal(info.crate, 'nightjar-tizen-wasm');
  assert.equal(info.target, 'wasm32-wasip1');
  assert.equal(info.emss_setup_timeout_ms, 5000);

  // Verify WASI clock_time_get (through 56-byte pure-MVP i64 thunk) & random_get pass cleanly.
  const selfTest = mod.probeSelfTest();
  assert.deepEqual({ ...selfTest }, { ok: true, monotonic_ok: true, realtime_ok: true, random_ok: true });

  mod.openVideo({
    videoFormat: stream.videoFormat,
    width: stream.width,
    height: stream.height,
    fps: stream.fps,
    packetSize: stream.packetSize,
    latencyMode: 2,
  });

  for (const [nowUs, hex] of stream.datagrams) {
    mod.pushVideoDatagram(hexToBytes(hex), nowUs);
  }
  const stats = mod.videoStats();
  mod.closeVideo();

  assert.equal(stub.recorded.sources.length, 1);
  assert.deepEqual(stub.recorded.sources[0].constructorArgs, [
    'latency-mode-ultra-low',
    'rendering-mode-media-element',
  ]);
  assert.equal(stub.recorded.sources[0].closed, true);
  assert.equal(stub.recorded.sources[0].destroyed, true);
  assert.equal(videoElement.playCalled, true);

  const videoTrack = stub.recorded.sources[0].tracks.find((t) => t.kind === 'video');
  assert.ok(videoTrack, 'expected EMSS video track');
  assert.equal(videoTrack.config.mimeType, stream.expectedMime);
  assert.equal(videoTrack.config.decodingMode, 'hardware');
  assert.equal(videoTrack.config.width, 1920);
  assert.equal(videoTrack.config.height, 1080);
  assert.equal(videoTrack.config.framerateNum, 60);
  assert.equal(videoTrack.config.framerateDen, 1);

  assert.equal(stats.frames_submitted, stream.expectedFrames.length);
  assert.equal(stats.keyframes_submitted, 1);
  assert.equal(stats.fec_recovered_packets, stream.expectedFecRecovered);
  assert.equal(stats.append_errors, 0);

  assert.equal(stub.recorded.appendedPackets.length, stream.expectedFrames.length);
  let lastPts = -1;
  for (let i = 0; i < stream.expectedFrames.length; i++) {
    const got = stub.recorded.appendedPackets[i];
    const want = stream.expectedFrames[i];
    assert.equal(got.trackId, videoTrack.trackId);
    assert.equal(got.packet.isKeyFrame, want.keyframe);
    assert.equal(got.packet.sessionId, 1);
    assert.ok(got.packet.pts > lastPts, `PTS must strictly increase at frame ${i}`);
    lastPts = got.packet.pts;
    assertPayloadMatches(got.data, hexToBytes(want.payloadHex));
  }
});

test('compiled nightjar_tizen_wasm.wasm plays back 4K60 HEVC Main10 HDR10 RTP+FEC stream', async () => {
  const fixtures = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8'));
  const stream = fixtures.hevc_4k60_hdr10;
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

  for (const [nowUs, hex] of stream.datagrams) {
    mod.pushVideoDatagram(hexToBytes(hex), nowUs);
  }
  const stats = mod.videoStats();
  mod.closeVideo();

  const videoTrack = stub.recorded.sources[0].tracks[0];
  assert.equal(videoTrack.config.mimeType, 'video/mp4; codecs="hev1.2.4.L153.B0"');
  assert.equal(stats.frames_submitted, stream.expectedFrames.length);
  assert.equal(stats.fec_recovered_packets, stream.expectedFecRecovered);
});

test('strict EMSS state machine enforces detached->sourceclosed->addAsync->open->play->trackopen->await close->destroy', async () => {
  const { emssHost } = loadRuntimeAndEmss();
  const stub = createTizenWasmStub({ strictStateMachine: true });
  const pair = stub.createVideoAndUrlPair();
  const host = emssHost.createEmssHost({ tizentvwasm: stub.tizentvwasm, URL: pair.URL });

  // Strict ValidateVideoConfig rejects broken strings from REVIEW-TIZEN.md.
  assert.notEqual(
    validateEmssVideoConfig({ mimeType: 'video/mp4; codecs="avc1.640028"', width: 1920, height: 1080, framerateNum: 60 }),
    'ConfigSupported',
  );
  assert.notEqual(
    validateEmssVideoConfig({ mimeType: 'video/mp4; codecs="hvc1.1.6.L153.B0"', width: 3840, height: 2160, framerateNum: 60 }),
    'ConfigSupported',
  );
  assert.notEqual(
    validateEmssVideoConfig({ mimeType: 'video/av1', width: 3840, height: 2160, framerateNum: 60 }),
    'ConfigSupported',
  );
  assert.notEqual(
    validateEmssVideoConfig({ mimeType: 'video/mp4; codecs="hev1.2.4.L153.B0"', width: 3840, height: 2160, framerateNum: 120 }),
    'ConfigSupported',
  );

  // Open with exact emss.rs 4K120 Main10 MIME passes strict state machine!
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
  assert.ok(handles.transitions.includes('init:detached'));
  assert.ok(handles.transitions.includes('sourceclosed'));
  assert.ok(handles.transitions.includes('sourceopenpending'));
  assert.ok(handles.transitions.includes('video.play'));
  assert.ok(handles.transitions.includes('sourceopen'));
  assert.ok(handles.transitions.includes('trackopen:video'));
  assert.ok(handles.transitions.includes('trackopen:audio'));

  // Close must await async source.close() before destroy() (no CloseInProgressError!).
  await host.close();
  assert.equal(stub.recorded.sources[0].closed, true);
  assert.equal(stub.recorded.sources[0].destroyed, true);
});

test('legacy Tizen 5.5 omits packet.sessionId and classifies message-only append errors without err.name', async () => {
  const fixtures = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8'));
  const stream = fixtures.h264_1080p60;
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
  for (const [nowUs, hex] of stream.datagrams) {
    mod.pushVideoDatagram(hexToBytes(hex), nowUs);
  }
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
  assert.equal(selfTest.random_ok, false, 'random_get must fail closed when CSPRNG is absent');
  assert.equal(selfTest.ok, false);
  assert.throws(() => mod.generateIdentity(), /random|rng|failed|key/i);
});

test('fails safely on unsupported 144 FPS, TV-rejected codec, and missing tizentvwasm', async () => {
  const { runtime } = loadRuntimeAndEmss();
  const wasmBytes = readFileSync(WASM_PATH);

  const stub1 = createTizenWasmStub();
  const mod1 = await runtime.instantiate(wasmBytes, { tizentvwasm: stub1.tizentvwasm });
  assert.throws(
    () => mod1.openVideo({ videoFormat: 0x0100, width: 3840, height: 2160, fps: 144 }),
    /max 120 FPS/,
  );
  assert.equal(stub1.recorded.sources.length, 0);

  const stub2 = createTizenWasmStub({ rejectVideoMime: 'video/mp4; codecs="hev1.2.4.L153.B0"' });
  const mod2 = await runtime.instantiate(wasmBytes, { tizentvwasm: stub2.tizentvwasm });
  assert.throws(
    () => mod2.openVideo({ videoFormat: 0x0200, width: 3840, height: 2160, fps: 60 }),
    /rejected/,
  );

  const mod3 = await runtime.instantiate(wasmBytes, { tizentvwasm: undefined });
  assert.throws(
    () => mod3.openVideo({ videoFormat: 0x0001, width: 1920, height: 1080, fps: 60 }),
    /unavailable/,
  );
});
