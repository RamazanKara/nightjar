// Headless Chromium 4x CPU-throttled benchmark measuring per-frame WASM CPU cost
// inside `nightjar_tizen_wasm.wasm` (-C target-cpu=mvp) for 1080p60 and 4K60
// (RTP reordering + Reed-Solomon FEC recovery + H.264/HEVC depacketization +
// 48 kHz Opus stereo & 5.1 surround decode to S16LE PCM + EMSS submission).

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const WASM_PATH = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);

function findChromium() {
  if (process.env.CHROME && existsSync(process.env.CHROME)) return process.env.CHROME;
  const cache = join(homedir(), '.cache', 'ms-playwright');
  if (!existsSync(cache)) return null;
  const dirs = readdirSync(cache).filter((d) => /^chromium-\d+$/.test(d)).sort().reverse();
  for (const dir of dirs) {
    for (const rel of ['chrome-linux64/chrome', 'chrome-linux/chrome']) {
      const candidate = join(cache, dir, rel);
      if (existsSync(candidate)) return candidate;
    }
  }
  return null;
}

async function waitForJson(url, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.ok) return await res.json();
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`Timed out waiting for ${url}`);
}

class CdpClient {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    ws.addEventListener('message', (event) => {
      const msg = JSON.parse(String(event.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve: res, reject: rej } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) rej(new Error(msg.error.message));
        else res(msg.result);
      }
    });
  }
  send(method, params = {}) {
    const id = this.nextId++;
    return new Promise((res, rej) => {
      this.pending.set(id, { resolve: res, reject: rej });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expression) {
    const res = await this.send('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      const msg = res.exceptionDetails.exception?.description || res.exceptionDetails.text;
      throw new Error(`Chromium eval error: ${msg}`);
    }
    return res.result?.value;
  }
}

test('4x CPU-throttled Chromium benchmark measures 1080p60 and 4K60 per-frame WASM cost', { timeout: 60_000 }, async (t) => {
  assert.ok(existsSync(WASM_PATH), `Missing compiled wasm at ${WASM_PATH}`);
  const chrome = findChromium();
  if (!chrome) {
    t.skip('No local Chromium found');
    return;
  }

  const profile = mkdtempSync(join(tmpdir(), 'nightjar-tizen-perf-'));
  const runtimeSrc = readFileSync(join(HERE, 'app', 'tizen-wasm-runtime.js'), 'utf8');
  const wasmBase64 = readFileSync(WASM_PATH).toString('base64');
  let proc = null;
  let ws = null;

  try {
    proc = spawn(
      chrome,
      [
        '--headless=new',
        '--no-sandbox',
        '--disable-gpu',
        '--disable-dev-shm-usage',
        `--user-data-dir=${profile}`,
        '--remote-debugging-port=0',
        'about:blank',
      ],
      { stdio: ['ignore', 'ignore', 'pipe'] },
    );

    const port = await new Promise((resolvePromise, reject) => {
      let buf = '';
      const timer = setTimeout(() => reject(new Error('Chromium timeout')), 10_000);
      proc.stderr.on('data', (chunk) => {
        buf += chunk.toString('utf8');
        const m = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/.exec(buf);
        if (m) {
          clearTimeout(timer);
          resolvePromise(Number(m[1]));
        }
      });
    });

    const targets = await waitForJson(`http://127.0.0.1:${port}/json/list`);
    ws = new WebSocket(targets.find((x) => x.type === 'page').webSocketDebuggerUrl);
    await new Promise((res, rej) => {
      ws.addEventListener('open', res, { once: true });
      ws.addEventListener('error', rej, { once: true });
    });

    const cdp = new CdpClient(ws);
    await cdp.send('Runtime.enable');
    // Apply 4x CPU slowdown to simulate weak Samsung TV ARM SoCs.
    await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });

    await cdp.eval(runtimeSrc);
    const result = await cdp.eval(`(async () => {
      const b64 = ${JSON.stringify(wasmBase64)};
      const raw = atob(b64);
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
          open() {}
          close() {}
          flush() {}
          destroy() {}
        },
        SideThreadElementaryMediaTrack: {
          appendPacketSync(trackId, _pkt, data) {
            if (!(data instanceof Uint8Array)) throw new Error('bad data');
            if (trackId === 1) videoAppends++;
            else audioAppends++;
          },
        },
      };

      const mod = await globalThis.NightjarTizenWasm.instantiate(wasmBytes, {
        tizentvwasm: stub,
        isWorker: true,
      });

      // Build valid GameStream V2 RTP video datagrams matching
      // client/tizen/wasm/src/video_pipeline.rs::TestPacketizer byte-for-byte.
      function makeVideoFrameDatagrams(frameNum, seqStart, spiStart, dataShards, packetSize, isIdr) {
        const slice = packetSize - 16;
        const payloadLen = dataShards * slice - 8;
        const data = new Uint8Array(payloadLen + 8);
        const dvData = new DataView(data.buffer);
        data[0] = 1;
        data[3] = isIdr ? 2 : 1; // 2=IDR, 1=PFrame
        const total = data.length;
        const last = total % slice === 0 ? slice : total % slice;
        dvData.setUint16(4, last, true);
        // Annex-B HEVC NAL start codes + headers (VPS/SPS/PPS/IDR on keyframe, TRAIL_R on P)
        let p = 8;
        if (isIdr) {
          const hdr = [
            0, 0, 0, 1, 0x40, 0x01, 0x0c, 0x01,
            0, 0, 0, 1, 0x42, 0x01, 0x01, 0x02,
            0, 0, 0, 1, 0x44, 0x01, 0xc1, 0x73,
            0, 0, 0, 1, 0x26, 0x01, 0xaf, 0x08,
          ];
          data.set(hdr, p);
          p += hdr.length;
        } else {
          data.set([0, 0, 0, 1, 0x02, 0x01, 0xd0, 0x10], p);
          p += 8;
        }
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
          const fecInfo = (((i << 12) | (dataShards << 22)) >>> 0);
          dv.setUint32(28, fecInfo, true);
          const start = i * slice;
          const end = Math.min(start + slice, data.length);
          buf.set(data.subarray(start, end), 32);
          datagrams.push(buf);
        }
        return datagrams;
      }

      function summarize(times) {
        const sorted = [...times].sort((a, b) => a - b);
        const pick = (p) => sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))];
        const avg = times.reduce((a, b) => a + b, 0) / times.length;
        return {
          frames: times.length,
          avgMs: Number(avg.toFixed(3)),
          p50Ms: Number(pick(0.5).toFixed(3)),
          p95Ms: Number(pick(0.95).toFixed(3)),
          p99Ms: Number(pick(0.99).toFixed(3)),
          maxMs: Number(sorted[sorted.length - 1].toFixed(3)),
          budgetPctOf16_67ms: Number(((avg / 16.667) * 100).toFixed(2)),
        };
      }

      // Genuine RFC 6716 5 ms 48 kHz Opus packets (stereo & 5.1 4-stream self-delimited)
      // so the 4x CPU benchmark runs directly against the release TV WASM binary (which
      // excludes OpusEncoder / nj_bench_make_opus_packet).
      const OPUS_STEREO_5MS = new Uint8Array([
        236, 179, 109, 121, 150, 37, 119, 249, 189, 175, 200, 158, 150, 144, 44, 111, 160, 216, 23,
        166, 184, 173, 143, 105, 51, 218, 196, 35, 7, 175, 182, 228, 16, 231, 233, 6, 11, 15, 7, 221,
        33, 113, 35, 130, 115, 116, 64, 149, 19, 250, 215, 99, 127, 217, 65, 128, 121, 158, 11, 65, 44,
      ]);
      // 4-stream 5.1 Opus multistream (2 coupled stereo + 2 mono, 5 ms CELT 48 kHz):
      // streams 0-2 self-delimited (TOC + 1-byte payload len), stream 3 raw TOC+payload.
      const OPUS_51_5MS = (() => {
        const s0 = OPUS_STEREO_5MS;
        const mToc = 0xe8; // CELT FB 5ms mono
        const mPayload = new Uint8Array([0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);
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
        // 0x0200 = HEVC Main10 HDR10 for 4K60, 0x0100 = HEVC for 1080p60
        const format = width >= 3840 ? 0x0200 : 0x0100;
        mod.openVideo({ videoFormat: format, width, height, fps, packetSize, latencyMode: 2 });
        mod.openAudioBench(audioChannels, 5);
        const opusPkt = audioChannels >= 6 ? OPUS_51_5MS : OPUS_STEREO_5MS;
        const expectedPcmBytes = audioChannels * 240 * 2;

        const warmup = 10;
        const measured = 90;
        const frameTimes = [];
        const videoOnlyTimes = [];
        const audioOnlyTimes = [];
        let seq = 100;
        let spi = 0;

        for (let f = 1; f <= warmup + measured; f++) {
          const isIdr = f === 1 || f % 60 === 0;
          const dgs = makeVideoFrameDatagrams(f, seq, spi, dataShards, packetSize, isIdr);
          seq = (seq + dataShards) & 0xffff;
          spi += dataShards;
          const nowUs = f * 16667;

          const t0 = performance.now();
          for (let i = 0; i < dgs.length; i++) {
            mod.pushVideoDatagram(dgs[i], nowUs);
          }
          const t1 = performance.now();
          // 60 fps = 16.67 ms/frame -> ~3.33 x 5 ms Opus packets per video frame (alternate 3 and 4).
          const audioCount = f % 3 === 0 ? 4 : 3;
          for (let a = 0; a < audioCount; a++) {
            const pcmLen = mod.decodeAudioOpus(opusPkt, f * 0.016667 + a * 0.005, 0.005);
            if (pcmLen !== expectedPcmBytes) {
              throw new Error('unexpected PCM len: ' + pcmLen + ' != ' + expectedPcmBytes);
            }
            audioAppends++;
          }
          const t2 = performance.now();

          if (f > warmup) {
            videoOnlyTimes.push(t1 - t0);
            audioOnlyTimes.push(t2 - t1);
            frameTimes.push(t2 - t0);
          }
        }
        const vStats = mod.videoStats();
        mod.closeVideo();
        return {
          label,
          width,
          height,
          fps,
          dataShards,
          approxMbps: Number((((dataShards * packetSize * 8) * fps) / 1e6).toFixed(1)),
          audioChannels,
          videoFramesAppended: videoAppends,
          audioPacketsAppended: audioAppends,
          totalPerFrame: summarize(frameTimes),
          videoPerFrame: summarize(videoOnlyTimes),
          audioPerFrame: summarize(audioOnlyTimes),
          videoStats: vStats,
        };
      }

      const p1080 = benchProfile({ label: '1080p60 + Stereo Opus', width: 1920, height: 1080, fps: 60, dataShards: 30, audioChannels: 2 });
      const p4kStereo = benchProfile({ label: '4K60 HDR10 + Stereo Opus (~45 Mbps)', width: 3840, height: 2160, fps: 60, dataShards: 92, audioChannels: 2 });
      const p4k51 = benchProfile({ label: '4K60 HDR10 + 5.1 Opus (~45 Mbps)', width: 3840, height: 2160, fps: 60, dataShards: 92, audioChannels: 6 });
      return { p1080, p4kStereo, p4k51 };
    })()`);

    console.log('=== 4x CPU-THROTTLED CHROMIUM WASM BENCHMARK ===');
    console.log(JSON.stringify(result, null, 2));

    for (const key of ['p1080', 'p4kStereo', 'p4k51']) {
      const r = result[key];
      assert.ok(r.videoFramesAppended >= 90, `${key}: expected >=90 video frames appended, got ${r.videoFramesAppended}`);
      assert.ok(r.audioPacketsAppended >= 270, `${key}: expected >=270 audio packets appended`);
      // Must stay comfortably inside the 16.67 ms 60 Hz frame budget even at 4x CPU slowdown!
      assert.ok(
        r.totalPerFrame.avgMs < 16.67,
        `${key}: avg ${r.totalPerFrame.avgMs} ms exceeded 16.67 ms 60 Hz budget under 4x slowdown`,
      );
    }
  } finally {
    ws?.close();
    if (proc && proc.exitCode === null) {
      const exited = new Promise((r) => proc.once('exit', r));
      proc.kill('SIGTERM');
      await Promise.race([exited, new Promise((r) => setTimeout(r, 2000))]);
    }
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});
