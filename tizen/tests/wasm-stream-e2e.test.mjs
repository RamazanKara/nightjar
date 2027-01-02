// End-to-end Slice 4 integration test running the compiled `nightjar_tizen_wasm.wasm`
// against our real Rubylight loopback host (`tizen_test_host`) over stubbed
// `tizentvwasm` (EMSS + SocketsManager) and `NightjarTizenInput`:
//   1. First picture + decoded Opus->S16LE PCM audio + Gamepad/Samsung remote input + rumble
//   2. 60 s sustained stream without a growing queue
//   3. Lost-packet run (video + audio UDP drops -> FEC/IDR + Opus PLC recovery)
//   4. TV app pause/resume (visibilitychange hidden/visible)
//   5. Host gone detection, clean reconnect, and clean shutdown

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { createLoopbackSocketsManager } from './tizen-sockets-bridge.mjs';
import { createTizenWasmStub } from './tizen-stub.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const REPO_ROOT = resolve(HERE, '..', '..');
const WASM_PATH = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);
const HOST_BIN = join(REPO_ROOT, 'target', 'debug', 'examples', 'tizen_test_host');
const SOAK_SECS = Number(process.env.NIGHTJAR_SOAK_SECS || 60);

await import(join(HERE, 'app', 'tizen-wasm-runtime.js'));
await import(join(HERE, 'app', 'tizen-input.js'));

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const nowUs = () => Math.round(performance.now() * 1000);

function startTestHost(extraEnv = {}) {
  const proc = spawn(HOST_BIN, [], {
    env: { ...process.env, NIGHTJAR_TEST_PIN: '4321', ...extraEnv },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let stderr = '';
  let buf = '';
  const lineWaiters = [];
  proc.stderr.on('data', (d) => {
    stderr += d.toString('utf8');
  });
  proc.stdout.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    let nl;
    while ((nl = buf.indexOf('\n')) !== -1) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      for (let i = 0; i < lineWaiters.length; i++) {
        if (lineWaiters[i].match(line)) {
          const [w] = lineWaiters.splice(i, 1);
          w.resolve(line);
          break;
        }
      }
    }
  });

  function waitLine(prefix, timeoutMs = 15_000) {
    return new Promise((resolvePromise, reject) => {
      const timer = setTimeout(() => {
        reject(new Error(`Timed out waiting for ${prefix} from tizen_test_host\nstderr:\n${stderr}`));
      }, timeoutMs);
      lineWaiters.push({
        match: (line) => line.startsWith(prefix),
        resolve: (line) => {
          clearTimeout(timer);
          resolvePromise(line.slice(prefix.length));
        },
      });
    });
  }

  async function ready() {
    const raw = await waitLine('READY:');
    return JSON.parse(raw);
  }

  async function stats() {
    const p = waitLine('STATS:', 5000);
    proc.stdin.write('STATS\n');
    return JSON.parse(await p);
  }

  async function triggerRumble() {
    const p = waitLine('RUMBLE:', 5000);
    proc.stdin.write('RUMBLE\n');
    return Number(await p);
  }

  async function stop(killSignal = null) {
    if (proc.exitCode !== null) return;
    if (killSignal) {
      proc.kill(killSignal);
    } else {
      try {
        proc.stdin.write('QUIT\n');
        proc.stdin.end();
      } catch {}
    }
    await new Promise((r) => {
      const t = setTimeout(() => {
        try {
          proc.kill('SIGKILL');
        } catch {}
        r();
      }, 3000);
      proc.once('exit', () => {
        clearTimeout(t);
        r();
      });
    });
  }

  return { proc, ready, stats, triggerRumble, stop };
}

async function pumpUntil(wasm, predicate, timeoutMs = 5000, onEvents = null) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    wasm.tickStream(nowUs());
    const events = wasm.drainStreamEvents();
    if (onEvents && events.length > 0) onEvents(events);
    if (predicate(wasm.streamStats(), events)) return wasm.streamStats();
    await sleep(5);
  }
  return wasm.streamStats();
}

async function pairAndLaunch(wasm, info, identity = null, resume = false) {
  const id = identity || wasm.generateIdentity();
  let serverCert = id._serverCert;
  if (!serverCert) {
    const pair = wasm.pairHost({
      host_ip: '127.0.0.1',
      http_port: info.httpPort,
      https_port: info.httpsPort,
      pin: info.pin,
      unique_id: id.unique_id,
      certificate_pem: id.certificate_pem,
      private_key_pem: id.private_key_pem,
    });
    assert.equal(pair.status, 'paired', `pairHost failed: ${JSON.stringify(pair)}`);
    serverCert = pair.server_certificate_pem;
    id._serverCert = serverCert;
  }
  const conn = wasm.connectHost({
    host_ip: '127.0.0.1',
    http_port: info.httpPort,
    https_port: info.httpsPort,
    unique_id: id.unique_id,
    certificate_pem: id.certificate_pem,
    private_key_pem: id.private_key_pem,
    server_certificate_pem: serverCert,
    launch_app_id: info.appId,
    resume,
    width: 1920,
    height: 1080,
    fps: 60,
    bitrate_kbps: 20_000,
    run_rtsp: true,
  });
  assert.ok(conn.rtsp && conn.rtsp.video_port > 0, 'RTSP handshake must return media ports');
  return { id, conn };
}

function makeStartCfg(conn, overrides = {}) {
  const r = conn.rtsp;
  return {
    host_ip: '127.0.0.1',
    video_port: r.video_port,
    audio_port: r.audio_port,
    control_port: r.control_port,
    video_format: r.negotiated_video_format || 0x0001,
    width: 1920,
    height: 1080,
    fps: 60,
    packet_size: 1024,
    latency_mode: 2, // ultra-low
    audio_channels: 2,
    audio_packet_duration_ms: r.audio_packet_duration_ms || 5,
    opus_streams: r.opus_streams,
    opus_coupled_streams: r.opus_coupled_streams,
    opus_mapping: r.opus_mapping,
    encryption_enabled: r.encryption_enabled,
    cipher_choice: r.cipher_choice,
    audio_aead: Boolean(r.audio_aead),
    feature_flags: r.feature_flags,
    control_connect_data: r.control_connect_data,
    app_version: conn.app_version,
    rikey_hex: r.rikey_hex,
    rikeyid: r.rikeyid,
    video_ping_hex: r.video_ping_hex,
    audio_ping_hex: r.audio_ping_hex,
    host_timeout_ms: 10_000,
    ...overrides,
  };
}

test('full streaming E2E: first picture, Opus PCM audio, gamepad/remote/rumble, 60s soak, packet loss, pause/resume, host gone', { timeout: 120_000 }, async () => {
  assert.ok(existsSync(WASM_PATH), `Missing compiled wasm at ${WASM_PATH}`);
  assert.ok(existsSync(HOST_BIN), `Missing tizen_test_host at ${HOST_BIN}`);

  const wasmBytes = readFileSync(WASM_PATH);
  const bridge = await createLoopbackSocketsManager();
  const stub = createTizenWasmStub({ socketsBackend: bridge.socketsManager, maxRecordedPackets: 64 });
  const host = startTestHost();

  try {
    const info = await host.ready();
    const wasm = await globalThis.NightjarTizenWasm.instantiate(wasmBytes, {
      tizentvwasm: stub.tizentvwasm,
      isWorker: true,
      onLog: (stream, text) => console.error(`[wasm ${stream}] ${text}`),
    });

    // --- 1. First picture + decoded Opus PCM audio + Gamepad/Remote/Rumble ---
    const { id, conn } = await pairAndLaunch(wasm, info);
    wasm.startStream(makeStartCfg(conn), nowUs());

    const seenEvents = [];
    const rumbleCalls = [];
    const fakePads = [
      // Phantom zero-timestamp Tizen placeholder (must be ignored by PR #192 filter!)
      { connected: true, timestamp: 0, buttons: [{ pressed: true }], axes: [1, 1] },
      // Real controller
      {
        connected: true,
        timestamp: 1234.5,
        buttons: Array.from({ length: 17 }, (_, i) => ({
          pressed: i === 0 || i === 5, // A + RB
          value: i === 7 ? 0.8 : i === 0 || i === 5 ? 1 : 0,
        })),
        axes: [0.5, -0.5, 0, 0],
        vibrationActuator: {
          playEffect(type, params) {
            rumbleCalls.push({ type, ...params });
            return Promise.resolve('complete');
          },
        },
      },
    ];
    const inputCtrl = globalThis.NightjarTizenInput.createInputController({
      navigator: { getGamepads: () => fakePads },
      sendGamepad: (pad) => wasm.sendGamepad(pad),
      sendKey: (vk, down, mods) => wasm.sendKey(vk, down, mods),
      sendMouseMove: (dx, dy) => wasm.sendMouseMove(dx, dy),
      sendMouseButton: (b, d) => wasm.sendMouseButton(b, d),
    });

    const onEvents = (evs) => {
      for (const ev of evs) {
        seenEvents.push(ev);
        if (ev.type === 'rumble') {
          inputCtrl.handleRumble(ev.controller, ev.low, ev.high);
        }
      }
    };

    const s1 = await pumpUntil(
      wasm,
      (st) => st.video_frames_decoded >= 5 && st.audio.packets_decoded >= 5 && st.enet_connected,
      6000,
      onEvents,
    );
    assert.ok(s1.enet_connected, 'ENet control must connect');
    assert.ok(s1.video_frames_decoded >= 5, `expected video frames, got ${JSON.stringify(s1)}`);
    assert.ok(s1.audio.packets_decoded >= 5, `expected decoded Opus audio frames, got ${JSON.stringify(s1)}`);
    assert.equal(s1.audio.decode_errors, 0);
    assert.ok(s1.ttfp_ms != null && s1.ttfp_ms < 5000, `unexpected TTFP: ${s1.ttfp_ms}`);
    assert.ok(stub.recorded.counters.videoPackets >= 5);
    assert.ok(stub.recorded.counters.audioPackets >= 5);
    const firstAudioPkt = stub.recorded.appendedPackets.find((p) => p.kind === 'audio');
    assert.ok(firstAudioPkt && firstAudioPkt.data.length === 960, '5 ms stereo S16LE must be 960 bytes');
    assert.ok(firstAudioPkt.data.some((b) => b !== 0), 'decoded Opus PCM must be non-zero waveform');

    // Poll real gamepad (phantom zero-timestamp slot filtered out) + Samsung remote keys
    assert.equal(inputCtrl.pollGamepads(), 1, 'zero-timestamp phantom pad must be filtered');
    assert.equal(inputCtrl.handleKeyEvent({ keyCode: 39 }, true), true); // Samsung ArrowRight
    assert.equal(inputCtrl.handleKeyEvent({ keyCode: 39 }, false), true);
    assert.equal(inputCtrl.handleKeyEvent({ keyCode: 10252 }, true), true); // MediaPlayPause
    assert.equal(inputCtrl.handleKeyEvent({ keyCode: 10252 }, false), true);

    await pumpUntil(wasm, (st) => st.input_packets_sent >= 3, 2000, onEvents);
    await sleep(60);
    const hostStats1 = await host.stats();
    assert.ok(
      hostStats1.forwardedInputs >= 2,
      `host must receive gamepad + remote input, got ${JSON.stringify(hostStats1)}`,
    );

    // Trigger real encrypted 0x010b rumble from Rubylight host -> WASM -> vibrationActuator
    const rumbleSessions = await host.triggerRumble();
    assert.ok(rumbleSessions >= 1);
    await pumpUntil(wasm, () => rumbleCalls.length >= 1, 3000, onEvents);
    assert.ok(rumbleCalls.length >= 1, 'vibrationActuator.playEffect must be triggered by host rumble');
    assert.equal(rumbleCalls[0].type, 'dual-rumble');
    assert.ok(rumbleCalls[0].strongMagnitude > 0, `expected non-zero rumble: ${JSON.stringify(rumbleCalls[0])}`);
    console.log(
      `[E2E 1/5] First picture TTFP=${s1.ttfp_ms}ms, video=${s1.video_frames_decoded}, audio=${s1.audio.packets_decoded}, hostInputs=${hostStats1.forwardedInputs}, rumbleCalls=${rumbleCalls.length}`,
    );

    // --- 2. Lost-packet run (UDP drops on video & audio) ---
    const beforeLoss = wasm.streamStats();
    bridge.setDropPolicy({ port: info.videoPort, everyN: 5, burstStart: 10, burstCount: 6 });
    bridge.setDropPolicy({ port: info.audioSenderPort, everyN: 6, burstStart: 12, burstCount: 5 });
    const lossEnd = Date.now() + 900;
    while (Date.now() < lossEnd) {
      wasm.tickStream(nowUs());
      onEvents(wasm.drainStreamEvents());
      await sleep(5);
    }
    const dropSummary = bridge.setDropPolicy({ clear: true });
    // Pump recovery after clearing loss
    const afterLoss = await pumpUntil(
      wasm,
      (st) =>
        st.video_frames_decoded >= beforeLoss.video_frames_decoded + 15 &&
        st.audio.packets_decoded >= beforeLoss.audio.packets_decoded + 30,
      3000,
      onEvents,
    );
    assert.ok(
      afterLoss.audio.plc_frames >= 1,
      `expected Opus PLC frames during audio UDP loss: ${JSON.stringify(afterLoss.audio)}`,
    );
    assert.equal(afterLoss.audio.decode_errors, 0, 'Opus decode must have zero errors under packet loss');
    console.log(
      `[E2E 2/5] Lost-packet recovery ok: audioPlc=${afterLoss.audio.plc_frames}, idrRequests=${afterLoss.video_idr_requests}, videoFrames=${afterLoss.video_frames_decoded}, dropPolicy=${JSON.stringify(dropSummary)}`,
    );

    // --- 3. TV Pause / Resume (visibilitychange hidden -> visible) ---
    const hostBeforePause = await host.stats();
    const emssCountBeforePause = stub.recorded.sources.length;
    inputCtrl.setPaused(true);
    wasm.pauseStream();
    assert.equal(stub.recorded.sources.at(-1).closed, true, 'EMSS must close cleanly on TV pause');
    const pausedVideoCount = stub.recorded.counters.videoPackets;
    const pausedAudioCount = stub.recorded.counters.audioPackets;
    const pauseUntil = Date.now() + 400;
    while (Date.now() < pauseUntil) {
      wasm.tickStream(nowUs());
      wasm.drainStreamEvents();
      await sleep(10);
    }
    assert.equal(
      stub.recorded.counters.videoPackets,
      pausedVideoCount,
      'zero video packets may append to EMSS while TV is paused',
    );
    assert.equal(
      stub.recorded.counters.audioPackets,
      pausedAudioCount,
      'zero audio packets may append to EMSS while TV is paused',
    );
    wasm.resumeStream();
    inputCtrl.setPaused(false);
    assert.equal(
      stub.recorded.sources.length,
      emssCountBeforePause + 1,
      'EMSS must reopen fresh source on TV resume',
    );
    const afterResume = await pumpUntil(
      wasm,
      (st) =>
        stub.recorded.counters.videoPackets >= pausedVideoCount + 8 &&
        stub.recorded.counters.audioPackets >= pausedAudioCount + 10,
      3000,
      onEvents,
    );
    const hostAfterResume = await host.stats();
    assert.ok(
      hostAfterResume.idrRequests > hostBeforePause.idrRequests,
      'resume must request a fresh IDR from host',
    );
    console.log(
      `[E2E 3/5] Pause/resume ok: pauseCount=${afterResume.pause_count}, resumeCount=${afterResume.resume_count}, hostIdr=${hostBeforePause.idrRequests}->${hostAfterResume.idrRequests}`,
    );

    // --- 4. 60 s sustained run without a growing queue ---
    const soakStart = Date.now();
    const soakEnd = soakStart + SOAK_SECS * 1000;
    const samples = [];
    let nextSample = soakStart + Math.min(10_000, Math.max(2000, Math.floor((SOAK_SECS * 1000) / 6)));
    const sampleStepMs = Math.max(1000, Math.floor((SOAK_SECS * 1000) / 6));
    while (Date.now() < soakEnd) {
      const state = wasm.tickStream(nowUs());
      assert.equal(state, 1, `stream left streaming state during soak: state=${state}`);
      onEvents(wasm.drainStreamEvents());
      if (Date.now() >= nextSample) {
        const st = wasm.streamStats();
        samples.push({
          sec: Math.round((Date.now() - soakStart) / 1000),
          videoFrames: st.video_frames_decoded,
          audioFrames: st.audio.packets_decoded,
          videoQueue: st.video_queue_depth,
          pendingEvents: st.pending_events,
          appendErrors: st.video_append_errors + st.audio.append_errors,
          decodeErrors: st.audio.decode_errors,
        });
        nextSample += sampleStepMs;
      }
      await sleep(8);
    }
    const finalSoak = wasm.streamStats();
    samples.push({
      sec: Math.round((Date.now() - soakStart) / 1000),
      videoFrames: finalSoak.video_frames_decoded,
      audioFrames: finalSoak.audio.packets_decoded,
      videoQueue: finalSoak.video_queue_depth,
      pendingEvents: finalSoak.pending_events,
      appendErrors: finalSoak.video_append_errors + finalSoak.audio.append_errors,
      decodeErrors: finalSoak.audio.decode_errors,
    });
    for (let i = 1; i < samples.length; i++) {
      assert.ok(samples[i].videoFrames > samples[i - 1].videoFrames, `video stalled at sample ${i}`);
      assert.ok(samples[i].audioFrames > samples[i - 1].audioFrames, `audio stalled at sample ${i}`);
      assert.equal(samples[i].videoQueue, 0, `video queue grew at sample ${i}: ${JSON.stringify(samples[i])}`);
      assert.ok(samples[i].pendingEvents <= 64, `event queue grew: ${samples[i].pendingEvents}`);
      assert.equal(samples[i].appendErrors, 0);
      assert.equal(samples[i].decodeErrors, 0);
    }
    console.log(
      `[E2E 4/5] ${SOAK_SECS}s soak ok (${samples.length} samples): video=${samples.at(-1).videoFrames}, audio=${samples.at(-1).audioFrames}, maxQueue=0, errors=0`,
    );

    // Clean stop + Reconnect (/resume) check on live host
    wasm.stopStream();
    assert.equal(stub.recorded.sources.at(-1).closed, true);
    const { conn: reconn } = await pairAndLaunch(wasm, info, id, true);
    wasm.startStream(makeStartCfg(reconn, { host_timeout_ms: 1500 }), nowUs());
    const sReconn = await pumpUntil(
      wasm,
      (st) => st.video_frames_decoded >= 3 && st.enet_connected,
      5000,
      onEvents,
    );
    assert.ok(sReconn.video_frames_decoded >= 3, 'reconnected session must produce video');

    // --- 5. Host gone detection & clean teardown ---
    await host.stop('SIGKILL');
    let sawHostGone = false;
    const afterGone = await pumpUntil(
      wasm,
      (st, evs) => {
        if (evs.some((e) => e.type === 'host_gone')) sawHostGone = true;
        return st.state === 'host_gone';
      },
      4000,
      onEvents,
    );
    assert.equal(afterGone.state, 'host_gone', `expected host_gone, got ${JSON.stringify(afterGone)}`);
    assert.ok(sawHostGone, 'expected HostGone stream event');
    assert.equal(stub.recorded.sources.at(-1).closed, true, 'EMSS must close on host_gone');
    wasm.stopStream();
    assert.equal(
      bridge.stats.created,
      bridge.stats.closed,
      `socket leak detected: ${JSON.stringify(bridge.stats)}`,
    );
    console.log(
      `[E2E 5/5] Reconnect + host_gone + clean end ok: sockets=${bridge.stats.created}/${bridge.stats.closed} closed`,
    );
  } finally {
    await host.stop();
    await bridge.shutdown();
  }
});
