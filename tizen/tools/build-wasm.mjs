// Builds `nightjar_tizen_wasm.wasm` for `wasm32-wasip1` with WebAssembly 1.0 MVP
// (`-C target-cpu=mvp`) and `--remap-path-prefix` so zero local filesystem paths
// or usernames are embedded in the packaged `.wgt`.

import { spawnSync } from 'node:child_process';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const REPO_ROOT = resolve(HERE, '..', '..');
const WASM_DIR = join(HERE, 'wasm');
const HOME = homedir();
const CARGO_HOME = process.env.CARGO_HOME || join(HOME, '.cargo');

const flags = [
  '-C', 'target-cpu=mvp',
  // Compress 5-byte padded LEB128 relocations (e.g. call_indirect table index
  // 0x80 0x80 0x80 0x80 0x00 -> 0x00); without this, Tizen 6.0 and 7.0 V8
  // throw CompileError ("expected table index 0, found 128").
  '-C', 'link-arg=--compress-relocations',
  '--remap-path-prefix', `${CARGO_HOME}=/cargo`,
  '--remap-path-prefix', `${REPO_ROOT}=/nightjar`,
  '--remap-path-prefix', `${HOME}=/user`,
];

const res = spawnSync(
  'cargo',
  ['build', '-j', '4', '--target', 'wasm32-wasip1', '--release'],
  {
    cwd: WASM_DIR,
    stdio: 'inherit',
    env: {
      ...process.env,
      CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS: flags.join(' '),
    },
  },
);

if (res.status !== 0) {
  process.exit(res.status ?? 1);
}
