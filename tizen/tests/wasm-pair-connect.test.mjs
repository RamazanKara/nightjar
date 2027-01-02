// End-to-end Slice 2 integration test: runs the real compiled `nightjar_tizen_wasm.wasm`
// with stubbed `tizentvwasm.SocketsManager` (bridged to real loopback TCP) against our
// real Rubylight host test server (`rubylight-interop --example tizen_test_host`).
//
// Proves: RSA-2048 identity generation inside WASM, wrong-PIN rejection + cancel,
// 5-step Moonlight PIN pairing + server X.509 cert pinning + mutual-TLS pairchallenge,
// pinned mutual-TLS HTTPS `/serverinfo` + `/applist` + `/launch`, and full encrypted
// RTSP `Handshake` (`OPTIONS` -> `DESCRIBE` -> `SETUP` -> `ANNOUNCE` -> `PLAY`).

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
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
const RUNTIME_PATH = join(HERE, 'app', 'tizen-wasm-runtime.js');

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

function findTestHostBin() {
  if (process.env.NIGHTJAR_TIZEN_TEST_HOST && existsSync(process.env.NIGHTJAR_TIZEN_TEST_HOST)) {
    return process.env.NIGHTJAR_TIZEN_TEST_HOST;
  }
  const candidate = join(REPO_ROOT, 'target', 'debug', 'examples', 'tizen_test_host');
  return existsSync(candidate) ? candidate : null;
}

function startHostTestServer(binPath, pin = '4321') {
  return new Promise((resolvePromise, reject) => {
    const proc = spawn(binPath, [], {
      cwd: REPO_ROOT,
      env: { ...process.env, NIGHTJAR_TEST_PIN: pin },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    const timer = setTimeout(() => {
      proc.kill('SIGKILL');
      reject(new Error(`Timed out waiting for tizen_test_host ready JSON. stderr:\n${stderr}`));
    }, 30_000);

    proc.stderr.on('data', (chunk) => {
      stderr += chunk.toString('utf8');
    });
    proc.stdout.on('data', (chunk) => {
      stdout += chunk.toString('utf8');
      for (const line of stdout.split('\n')) {
        if (line.startsWith('READY:')) {
          clearTimeout(timer);
          try {
            const info = JSON.parse(line.slice('READY:'.length));
            resolvePromise({ proc, info, getStderr: () => stderr });
          } catch (err) {
            proc.kill('SIGKILL');
            reject(new Error(`Invalid ready JSON from tizen_test_host: ${line}\n${err}`));
          }
          return;
        }
      }
    });
    proc.on('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`tizen_test_host exited early (${code}). stderr:\n${stderr}`));
    });
  });
}

test('compiled nightjar_tizen_wasm.wasm pairs, fetches serverinfo/applist, launches and runs RTSP against Rubylight host test server', async () => {
  assert.ok(existsSync(WASM_PATH), `Missing built wasm at ${WASM_PATH}`);
  const hostBin = findTestHostBin();
  assert.ok(
    hostBin,
    'Missing tizen_test_host binary; build it with: cargo build -p rubylight-interop --example tizen_test_host',
  );

  const server = await startHostTestServer(hostBin, '4321');
  const bridge = await createLoopbackSocketsManager();
  try {
    const stub = createTizenWasmStub({ socketsBackend: bridge.socketsManager });
    const runtime = loadRuntime();
    const mod = await runtime.instantiate(readFileSync(WASM_PATH), {
      tizentvwasm: stub.tizentvwasm,
      isWorker: true,
    });

    // 1. Generate a real RSA-2048 X.509 ClientIdentity inside the WASM module.
    const identity = mod.generateIdentity();
    assert.ok(identity.unique_id.length >= 16);
    assert.ok(identity.certificate_pem.includes('BEGIN CERTIFICATE'));
    assert.ok(identity.private_key_pem.includes('BEGIN PRIVATE KEY'));

    // 2. Wrong PIN must be rejected cleanly and pairing cancelled on the host.
    const wrong = mod.pairHost({
      host_ip: '127.0.0.1',
      http_port: server.info.httpPort,
      https_port: server.info.httpsPort,
      pin: '0000',
      unique_id: identity.unique_id,
      certificate_pem: identity.certificate_pem,
      private_key_pem: identity.private_key_pem,
    });
    assert.equal(wrong.status, 'pin_wrong');

    // 3. Real PIN completes 5-step pairing, server cert pinning, and mutual-TLS pairchallenge.
    const paired = mod.pairHost({
      host_ip: '127.0.0.1',
      http_port: server.info.httpPort,
      https_port: server.info.httpsPort,
      pin: server.info.pin,
      unique_id: identity.unique_id,
      certificate_pem: identity.certificate_pem,
      private_key_pem: identity.private_key_pem,
    });
    assert.equal(paired.status, 'paired', JSON.stringify(paired));
    assert.ok(paired.server_certificate_pem.includes('BEGIN CERTIFICATE'));
    assert.ok(paired.server_cert_sha256 && paired.server_cert_sha256.length === 64);

    // 4. Connect over pinned mutual-TLS HTTPS: /serverinfo, /applist, /launch, and RTSP Handshake.
    const connected = mod.connectHost({
      host_ip: '127.0.0.1',
      http_port: server.info.httpPort,
      https_port: server.info.httpsPort,
      unique_id: identity.unique_id,
      certificate_pem: identity.certificate_pem,
      private_key_pem: identity.private_key_pem,
      server_certificate_pem: paired.server_certificate_pem,
      launch_app_id: server.info.appId,
      width: 1920,
      height: 1080,
      fps: 60,
      bitrate_kbps: 20_000,
      run_rtsp: true,
    });

    assert.equal(connected.paired, true);
    assert.equal(connected.https_port, server.info.httpsPort);
    assert.ok(connected.app_version.length > 0);
    assert.ok(connected.apps.length >= 1, 'expected at least Desktop app in /applist');
    assert.ok(connected.rtsp, 'expected RTSP outcome after /launch');
    assert.ok(connected.rtsp.session_url.startsWith('rtsp'));
    assert.ok(connected.rtsp.video_port > 0, `expected video_port > 0, got ${connected.rtsp.video_port}`);
    assert.ok(connected.rtsp.control_port > 0, `expected control_port > 0, got ${connected.rtsp.control_port}`);
    assert.ok(connected.rtsp.negotiated_video_format > 0);
    assert.notEqual(
      connected.rtsp.rikey_hex,
      '6e696768746a61722d74697a656e2d31',
      'launch MUST use a fresh CSPRNG rikey, never static nightjar-tizen-1',
    );
    assert.equal(connected.rtsp.rikey_hex.length, 32);

    // Second launch must produce a fresh random session key (never reused across launches).
    const connected2 = mod.connectHost({
      host_ip: '127.0.0.1',
      http_port: server.info.httpPort,
      https_port: server.info.httpsPort,
      unique_id: identity.unique_id,
      certificate_pem: identity.certificate_pem,
      private_key_pem: identity.private_key_pem,
      server_certificate_pem: paired.server_certificate_pem,
      launch_app_id: server.info.appId,
      resume: true,
      width: 1920,
      height: 1080,
      fps: 60,
      bitrate_kbps: 20_000,
      run_rtsp: false,
    });
    assert.ok(connected2.rtsp && connected2.rtsp.rikey_hex.length === 32);
    assert.notEqual(connected2.rtsp.rikey_hex, connected.rtsp.rikey_hex, 'consecutive launches must not reuse rikey');
    assert.ok(bridge.stats.connected >= 8, `expected TCP sockets for pair+HTTPS+RTSP, got ${bridge.stats.connected}`);
    assert.equal(bridge.stats.closed, bridge.stats.created, 'every opened socket must be closed cleanly');
  } finally {
    await bridge.shutdown();
    server.proc.stdin.end();
    await new Promise((r) => {
      const t = setTimeout(() => {
        server.proc.kill('SIGTERM');
        r();
      }, 3000);
      server.proc.once('exit', () => {
        clearTimeout(t);
        r();
      });
    });
  }
});
