// End-to-end Node.js test executing the real compiled `nightjar_tizen_wasm.wasm`
// (`wasm32-wasip1`, WebAssembly 1.0 MVP) against stubbed Samsung `tizentvwasm`
// objects and playing back recorded multi-frame GameStream RTP+FEC video streams
// (including out-of-order shards and Reed-Solomon FEC erasure recovery).

import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { createTizenWasmStub } from './tizen-stub.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const WASM_PATH = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);
const RUNTIME_PATH = join(HERE, 'app', 'tizen-wasm-runtime.js');
const FIXTURE_PATH = join(HERE, 'tests', 'fixtures', 'video_streams.json');

function loadRuntime() {
  const sandbox = {
    globalThis: null,
    console,
    TextDecoder,
    TextEncoder,
    Uint8Array,
    DataView,
    BigInt,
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
  };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(readFileSync(RUNTIME_PATH, 'utf8'), sandbox, { filename: RUNTIME_PATH });
  return sandbox.NightjarTizenWasm;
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
  const runtime = loadRuntime();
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

  mod.openVideo({
    videoFormat: stream.videoFormat,
    width: stream.width,
    height: stream.height,
    fps: stream.fps,
    packetSize: stream.packetSize,
    latencyMode: 2, // UltraLow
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
    assert.equal(got.packet.width, 1920);
    assert.equal(got.packet.height, 1080);
    assert.ok(got.packet.pts > lastPts, `PTS must strictly increase at frame ${i}`);
    assert.equal(got.packet.dts, got.packet.pts);
    lastPts = got.packet.pts;
    assertPayloadMatches(got.data, hexToBytes(want.payloadHex));
  }
});

test('compiled nightjar_tizen_wasm.wasm plays back 4K60 HEVC Main10 HDR10 RTP+FEC stream', async () => {
  const fixtures = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8'));
  const stream = fixtures.hevc_4k60_hdr10;
  const runtime = loadRuntime();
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
  assert.equal(videoTrack.config.width, 3840);
  assert.equal(videoTrack.config.height, 2160);
  assert.equal(videoTrack.config.framerateNum, 60);
  assert.equal(stats.frames_submitted, stream.expectedFrames.length);
  assert.equal(stats.fec_recovered_packets, stream.expectedFecRecovered);
  for (let i = 0; i < stream.expectedFrames.length; i++) {
    assert.equal(stub.recorded.appendedPackets[i].packet.isKeyFrame, stream.expectedFrames[i].keyframe);
    assertPayloadMatches(
      stub.recorded.appendedPackets[i].data,
      hexToBytes(stream.expectedFrames[i].payloadHex),
    );
  }
});

test('legacy 2020 Tizen 5.5 falls back to single-argument low-latency EMSS constructor', async () => {
  const fixtures = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8'));
  const stream = fixtures.h264_1080p60;
  const runtime = loadRuntime();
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
});

test('fails safely on unsupported 144 FPS, TV-rejected codec, and missing tizentvwasm', async () => {
  const runtime = loadRuntime();
  const wasmBytes = readFileSync(WASM_PATH);

  // 144 FPS rejected before touching TV hardware
  const stub1 = createTizenWasmStub();
  const mod1 = await runtime.instantiate(wasmBytes, { tizentvwasm: stub1.tizentvwasm });
  assert.throws(
    () => mod1.openVideo({ videoFormat: 0x0100, width: 3840, height: 2160, fps: 144 }),
    /max 120 FPS/,
  );
  assert.equal(stub1.recorded.sources.length, 0);

  // TV rejects codec track -> clear error, no crash
  const stub2 = createTizenWasmStub({ rejectVideoMime: 'video/mp4; codecs="hev1.2.4.L153.B0"' });
  const mod2 = await runtime.instantiate(wasmBytes, { tizentvwasm: stub2.tizentvwasm });
  assert.throws(
    () => mod2.openVideo({ videoFormat: 0x0200, width: 3840, height: 2160, fps: 60 }),
    /rejected/,
  );

  // Missing tizentvwasm (non-Tizen browser or pre-2020 TV) -> clear error
  const mod3 = await runtime.instantiate(wasmBytes, { tizentvwasm: undefined });
  assert.throws(
    () => mod3.openVideo({ videoFormat: 0x0001, width: 1920, height: 1080, fps: 60 }),
    /unavailable/,
  );
});
