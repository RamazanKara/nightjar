// Consolidated 4x CPU-throttled headless Chromium benchmarks running in ONE browser
// session to simulate weak Samsung TV ARM SoCs:
//   1. Per-frame WASM cost (1080p60 + Stereo, 4K60 HDR10 + Stereo, 4K60 HDR10 + 5.1 Opus)
//   2. Page-to-packet input latency before (direct) vs after (dedicated Web Worker)

import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { HERE, WASM_PATH, launchChromium } from './test-harness.mjs';

test('4x CPU-throttled Chromium benchmarks: 1080p60/4K60 frame cost & page-to-packet Worker input latency', { timeout: 60_000 }, async (t) => {
  assert.ok(existsSync(WASM_PATH), `Missing compiled wasm at ${WASM_PATH}`);
  const browser = await launchChromium({ cpuThrottlingRate: 4, enablePage: false });
  if (!browser) {
    t.skip('No local Chromium found');
    return;
  }

  const runtimeSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-runtime.js'), 'utf8');
  const workerSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-worker.js'), 'utf8');
  const wasmBase64 = readFileSync(WASM_PATH).toString('base64');

  try {
    const { cdp } = browser;
    await cdp.eval(runtimeSrc);

    // --- 1. Per-frame WASM decode + RTP/FEC + Opus benchmark (1080p60, 4K60 Stereo, 4K60 5.1) ---
    const frameResult = await cdp.eval(`(async () => {
      const raw = atob(${JSON.stringify(wasmBase64)});
      const wasmBytes = new Uint8Array(raw.length);
      for (let i = 0; i < raw.length; i++) wasmBytes[i] = raw.charCodeAt(i);

      let videoAppends = 0;
      let audioAppends = 0;
      const stub = {
        availableApis: [
          { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
        ],
        ElementaryMediaStreamSource: class {
          addVideoTrack() { return { trackId: 1, sessionId: 1 }; }
          addAudioTrack() { return { trackId: 2, sessionId: 1 }; }
          open() {} close() {} flush() {} destroy() {}
        },
        SideThreadElementaryMediaTrack: {
          appendPacketSync(trackId, _pkt, data) {
            if (!(data instanceof Uint8Array)) throw new Error('bad data');
            if (trackId === 1) videoAppends++;
            else audioAppends++;
          },
        },
      };

      const mod = await globalThis.NightjarTizenWasm.instantiate(wasmBytes, { tizentvwasm: stub, isWorker: true });

      function makeVideoFrameDatagrams(frameNum, seqStart, spiStart, dataShards, packetSize, isIdr) {
        const slice = packetSize - 16;
        const data = new Uint8Array(dataShards * slice);
        const dvData = new DataView(data.buffer);
        data[0] = 1;
        data[3] = isIdr ? 2 : 1;
        dvData.setUint16(4, data.length % slice === 0 ? slice : data.length % slice, true);
        let p = 8;
        const hdr = isIdr
          ? [0,0,0,1,0x40,0x01,0x0c,0x01, 0,0,0,1,0x42,0x01,0x01,0x02, 0,0,0,1,0x44,0x01,0xc1,0x73, 0,0,0,1,0x26,0x01,0xaf,0x08]
          : [0,0,0,1,0x02,0x01,0xd0,0x10];
        data.set(hdr, p);
        p += hdr.length;
        for (let k = p; k < data.length; k++) data[k] = ((k * 17 + frameNum) & 0xff) | 1;

        const datagrams = [];
        for (let i = 0; i < dataShards; i++) {
          const buf = new Uint8Array(packetSize + 16);
          const dv = new DataView(buf.buffer);
          buf[0] = 0x90;
          dv.setUint16(2, (seqStart + i) & 0xffff, false);
          dv.setUint32(4, (frameNum * 1500) >>> 0, false);
          dv.setUint32(16, ((spiStart + i) << 8) >>> 0, true);
          dv.setUint32(20, frameNum >>> 0, true);
          buf[24] = 1 | (i === 0 ? 4 : 0) | (i === dataShards - 1 ? 2 : 0);
          buf[26] = 0x10;
          dv.setUint32(28, ((i << 12) | (dataShards << 22)) >>> 0, true);
          buf.set(data.subarray(i * slice, Math.min((i + 1) * slice, data.length)), 32);
          datagrams.push(buf);
        }
        return datagrams;
      }

      function summarize(times) {
        const s = [...times].sort((a, b) => a - b);
        const pick = (p) => s[Math.min(s.length - 1, Math.floor(s.length * p))];
        const avg = times.reduce((a, b) => a + b, 0) / times.length;
        return {
          frames: times.length,
          avgMs: Number(avg.toFixed(3)),
          p50Ms: Number(pick(0.5).toFixed(3)),
          p95Ms: Number(pick(0.95).toFixed(3)),
          p99Ms: Number(pick(0.99).toFixed(3)),
          maxMs: Number(s[s.length - 1].toFixed(3)),
          budgetPctOf16_67ms: Number(((avg / 16.667) * 100).toFixed(2)),
        };
      }

      const OPUS_STEREO_5MS = new Uint8Array([
        236, 179, 109, 121, 150, 37, 119, 249, 189, 175, 200, 158, 150, 144, 44, 111, 160, 216, 23,
        166, 184, 173, 143, 105, 51, 218, 196, 35, 7, 175, 182, 228, 16, 231, 233, 6, 11, 15, 7, 221,
        33, 113, 35, 130, 115, 116, 64, 149, 19, 250, 215, 99, 127, 217, 65, 128, 121, 158, 11, 65, 44,
      ]);
      const OPUS_51_5MS = (() => {
        const s0 = OPUS_STEREO_5MS;
        const mToc = 0xe8;
        const mPayload = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]);
        const out = new Uint8Array((1 + 1 + s0.length - 1) * 2 + (1 + 1 + mPayload.length) + (1 + mPayload.length));
        let off = 0;
        for (let k = 0; k < 2; k++) {
          out[off++] = s0[0];
          out[off++] = s0.length - 1;
          out.set(s0.subarray(1), off);
          off += s0.length - 1;
        }
        out[off++] = mToc;
        out[off++] = mPayload.length;
        out.set(mPayload, off);
        off += mPayload.length;
        out[off++] = mToc;
        out.set(mPayload, off);
        return out;
      })();

      function benchProfile({ label, width, height, fps, dataShards, audioChannels }) {
        videoAppends = 0;
        audioAppends = 0;
        const packetSize = 1024;
        mod.openVideo({ videoFormat: width >= 3840 ? 0x0200 : 0x0100, width, height, fps, packetSize, latencyMode: 2 });
        mod.openAudioBench(audioChannels, 5);
        const opusPkt = audioChannels >= 6 ? OPUS_51_5MS : OPUS_STEREO_5MS;
        const expectedPcmBytes = audioChannels * 240 * 2;
        const frameTimes = [];
        let seq = 100, spi = 0;
        for (let f = 1; f <= 100; f++) {
          const dgs = makeVideoFrameDatagrams(f, seq, spi, dataShards, packetSize, f === 1 || f % 60 === 0);
          seq = (seq + dataShards) & 0xffff;
          spi += dataShards;
          const nowUs = f * 16667;
          const t0 = performance.now();
          for (let i = 0; i < dgs.length; i++) mod.pushVideoDatagram(dgs[i], nowUs);
          const audioCount = f % 3 === 0 ? 4 : 3;
          for (let a = 0; a < audioCount; a++) {
            const pcmLen = mod.decodeAudioOpus(opusPkt, f * 0.016667 + a * 0.005, 0.005);
            if (pcmLen !== expectedPcmBytes) throw new Error('unexpected PCM len: ' + pcmLen);
            audioAppends++;
          }
          if (f > 10) frameTimes.push(performance.now() - t0);
        }
        mod.closeVideo();
        return { label, videoFramesAppended: videoAppends, audioPacketsAppended: audioAppends, totalPerFrame: summarize(frameTimes) };
      }

      return {
        p1080: benchProfile({ label: '1080p60 + Stereo Opus', width: 1920, height: 1080, fps: 60, dataShards: 30, audioChannels: 2 }),
        p4kStereo: benchProfile({ label: '4K60 HDR10 + Stereo Opus (~45 Mbps)', width: 3840, height: 2160, fps: 60, dataShards: 92, audioChannels: 2 }),
        p4k51: benchProfile({ label: '4K60 HDR10 + 5.1 Opus (~45 Mbps)', width: 3840, height: 2160, fps: 60, dataShards: 92, audioChannels: 6 }),
      };
    })()`);

    console.log('=== 4x CPU-THROTTLED CHROMIUM WASM FRAME BENCHMARK ===');
    console.log(JSON.stringify(frameResult, null, 2));
    for (const key of ['p1080', 'p4kStereo', 'p4k51']) {
      assert.ok(frameResult[key].videoFramesAppended >= 90);
      assert.ok(frameResult[key].audioPacketsAppended >= 270);
      assert.ok(frameResult[key].totalPerFrame.avgMs < 16.67, `${key} exceeded 16.67 ms budget`);
    }

    // --- 2. Input latency benchmark (direct page-thread vs dedicated Web Worker) ---
    const stubCode = `
      var nextFd = 1;
      var stubTw = {
        availableApis: [
          { name: 'ElementaryMediaStreamSource', version: '2.0', apiLevels: [1, 2, 3], features: ['base-emss', 'construct-with-modes', 'ultra-low-latency'] },
          { name: 'TizenSockets', version: '1.0', apiLevels: [1], features: [] },
        ],
        SockFlags: { SOCK_DEFAULT: 0, SOCK_NONBLOCK: 2048 }, PollFlags: { POLLIN: 1 }, ErrorCodes: Object.assign(function ErrorCodes() {}, { EAGAIN: 11, EWOULDBLOCK: 11 }),
        NetAddress: function (f, b, p) { this.family = f; this.bytes = new Uint8Array(b); this.port = p; },
        PollFd: function (fd, ev) { this.fd = fd; this.events = ev; this.revents = 0; },
        ElementaryMediaStreamSource: class {
          addVideoTrack() { return { trackId: 1, sessionId: 1 }; }
          addAudioTrack() { return { trackId: 2, sessionId: 1 }; }
          open() {} close() {} flush() {} destroy() {}
        },
        SideThreadElementaryMediaTrack: { appendPacketSync: function () {} },
        SocketsManager: {
          create: function () { return nextFd++; }, bind: function () {},
          sendTo: function (_fd, d) { return d.length; },
          recvFrom: function () { throw new Error('EAGAIN'); },
          poll: function () { return 0; }, setSockOpt: function () {},
          close: function () {}, getErrorCode: function () { return 11; },
        },
      };
    `;
    const inputResult = await cdp.eval(`(async () => {
      const raw = atob(${JSON.stringify(wasmBase64)});
      const wasmBytes = new Uint8Array(raw.length);
      for (let i = 0; i < raw.length; i++) wasmBytes[i] = raw.charCodeAt(i);
      const stubCode = ${JSON.stringify(stubCode)};
      const streamCfg = {
        host_ip: '127.0.0.1', video_port: 47998, audio_port: 48000, control_port: 47999,
        video_format: 1, width: 1920, height: 1080, fps: 60, packet_size: 1024, latency_mode: 2,
        audio_channels: 2, audio_packet_duration_ms: 5, encryption_enabled: 0, cipher_choice: 0,
        feature_flags: 0, control_connect_data: 0, app_version: '7.1.431.-1',
        rikey_hex: Array.from(crypto.getRandomValues(new Uint8Array(16))).map(b => b.toString(16).padStart(2, '0')).join(''),
        rikeyid: (crypto.getRandomValues(new Uint32Array(1))[0] & 0x7fffffff) || 1,
        host_timeout_ms: 60000,
      };
      function summarize(samples) {
        const s = [...samples].sort((a, b) => a - b);
        const avg = samples.reduce((a, b) => a + b, 0) / samples.length;
        return {
          samples: samples.length,
          avgMs: Number(avg.toFixed(3)),
          p50Ms: Number(s[Math.floor(s.length * 0.5)].toFixed(3)),
          p95Ms: Number(s[Math.min(s.length - 1, Math.floor(s.length * 0.95))].toFixed(3)),
        };
      }
      const directEnv = new Function(stubCode + '; return stubTw;')();
      const directMod = await window.NightjarTizenWasm.instantiate(wasmBytes, { tizentvwasm: directEnv, isWorker: true });
      directMod.startStream(streamCfg, Math.round(performance.now() * 1000));
      const beforeKey = [], beforePad = [];
      for (let i = 0; i < 140; i++) {
        const t0 = performance.now();
        directMod.sendKey(0x26, i % 2 === 0, 0);
        directMod.tickStream(Math.round(t0 * 1000));
        if (i >= 20) beforeKey.push(performance.now() - t0);
        const g0 = performance.now();
        directMod.sendGamepad({ number: 0, activeMask: 1, buttons: 0x1000, leftTrigger: 0, rightTrigger: 255, leftX: 16000, leftY: -12000, rightX: 0, rightY: 0 });
        directMod.tickStream(Math.round(g0 * 1000));
        if (i >= 20) beforePad.push(performance.now() - g0);
      }
      directMod.stopStream();

      const workerCode = stubCode + '\\nself.tizentvwasm = stubTw;\\n' + ${JSON.stringify(runtimeSrc)} + '\\n' + ${JSON.stringify(workerSrc)};
      const worker = new Worker(URL.createObjectURL(new Blob([workerCode], { type: 'application/javascript' })));
      const rpcPending = new Map(), ackPending = new Map();
      let rpcId = 1, trace = 1;
      worker.onmessage = (ev) => {
        const m = ev.data || {};
        if (m.type === 'rpc_result' && rpcPending.has(m.id)) {
          const p = rpcPending.get(m.id); rpcPending.delete(m.id);
          if (m.ok) p.res(m.result); else p.rej(new Error(m.error));
        } else if (m.type === 'input_ack' && ackPending.has(m.traceId)) {
          const p = ackPending.get(m.traceId); ackPending.delete(m.traceId);
          p.res(performance.now() - p.t0);
        }
      };
      const rpc = (op, payload) => new Promise((res, rej) => {
        const id = rpcId++; rpcPending.set(id, { res, rej });
        worker.postMessage(Object.assign({}, payload || {}, { op, id }));
      });
      await rpc('init', { wasmBytes });
      await rpc('stream_start', { cfg: streamCfg, emssHandles: { videoTrackId: 1, audioTrackId: 2, videoSessionId: 1, audioSessionId: 1 } });
      const afterKey = [], afterPad = [];
      for (let i = 0; i < 140; i++) {
        const kMs = await new Promise((res) => { const id = trace++; ackPending.set(id, { res, t0: performance.now() }); worker.postMessage({ op: 'input_key', vk: 0x26, down: i % 2 === 0, mods: 0, traceId: id }); });
        if (i >= 20) afterKey.push(kMs);
        const gMs = await new Promise((res) => { const id = trace++; ackPending.set(id, { res, t0: performance.now() }); worker.postMessage({ op: 'input_gamepad', pad: { number: 0, activeMask: 1, buttons: 0x1000, leftTrigger: 0, rightTrigger: 255, leftX: 16000, leftY: -12000, rightX: 0, rightY: 0 }, traceId: id }); });
        if (i >= 20) afterPad.push(gMs);
      }
      await rpc('stream_stop');
      worker.terminate();
      return { beforeDirect: { key: summarize(beforeKey), gamepad: summarize(beforePad) }, afterWorkerRoundTrip: { key: summarize(afterKey), gamepad: summarize(afterPad) } };
    })()`);

    console.log('=== 4x CPU-THROTTLED INPUT BENCHMARK (PAGE -> PACKET) ===');
    console.log(JSON.stringify(inputResult, null, 2));
    assert.ok(inputResult.afterWorkerRoundTrip.key.avgMs < 5.0);
    assert.ok(inputResult.afterWorkerRoundTrip.gamepad.avgMs < 5.0);
  } finally {
    await browser.close();
  }
});
