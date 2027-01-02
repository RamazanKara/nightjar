// Packages the two-minute unsigned Samsung TV hardware probe `.wgt`.
//
// Usage:
//   node tools/build-probe.mjs [--version 0.1.0] [--out path.wgt]

import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { rewriteIndexHtml, stampConfigXml } from './build.mjs';
import { renderIconPng } from './icon.mjs';
import { createWgtZip } from './wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const DEFAULT_BUILD = join(HERE, 'build');
const DEFAULT_WASM = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);

function collectFiles(dir, prefix = '') {
  const out = [];
  for (const name of readdirSync(dir).sort()) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) {
      out.push(...collectFiles(full, `${prefix}${name}/`));
    } else {
      out.push([`${prefix}${name}`, full]);
    }
  }
  return out;
}

export function buildProbeWgt({
  version = '0.1.0',
  stageDir = join(DEFAULT_BUILD, 'probe-stage'),
  outPath = join(DEFAULT_BUILD, `nightjar-tizen-probe-${version}.wgt`),
  wasmPath = DEFAULT_WASM,
} = {}) {
  rmSync(stageDir, { recursive: true, force: true });
  mkdirSync(stageDir, { recursive: true });

  const probeDir = join(HERE, 'probe');
  for (const name of ['index.html', 'probe.js', 'probe-worker.js']) {
    cpSync(join(probeDir, name), join(stageDir, name));
  }
  cpSync(join(HERE, 'app', 'tizen-tv-quirks.js'), join(stageDir, 'tizen-tv-quirks.js'));
  cpSync(join(HERE, 'app', 'tizen-bridge.js'), join(stageDir, 'tizen-bridge.js'));
  cpSync(join(HERE, 'app', 'tizen-emss-host.js'), join(stageDir, 'tizen-emss-host.js'));
  cpSync(join(HERE, 'app', 'tizen-wasm-runtime.js'), join(stageDir, 'tizen-wasm-runtime.js'));

  const indexPath = join(stageDir, 'index.html');
  writeFileSync(indexPath, rewriteIndexHtml(readFileSync(indexPath, 'utf8')));

  const configXml = stampConfigXml(readFileSync(join(probeDir, 'config.xml'), 'utf8'), version);
  writeFileSync(join(stageDir, 'config.xml'), configXml);

  const iconSource = join(HERE, 'tizen', 'icon.png');
  writeFileSync(
    join(stageDir, 'icon.png'),
    existsSync(iconSource) ? readFileSync(iconSource) : renderIconPng(),
  );

  let bundledWasm = false;
  if (wasmPath && existsSync(wasmPath)) {
    cpSync(wasmPath, join(stageDir, 'nightjar_tizen_wasm.wasm'));
    bundledWasm = true;
  }

  const entries = collectFiles(stageDir).sort(([a], [b]) =>
    a === 'config.xml' ? -1 : b === 'config.xml' ? 1 : a < b ? -1 : 1,
  );
  mkdirSync(dirname(outPath), { recursive: true });
  writeFileSync(outPath, createWgtZip(entries.map(([rel, abs]) => [rel, readFileSync(abs)])));

  return {
    outPath,
    stageDir,
    version,
    bundledWasm,
    fileCount: entries.length,
    sizeBytes: statSync(outPath).size,
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const result = buildProbeWgt();
  console.log(
    `probe wgt: ${result.outPath} (${result.fileCount} files, ${result.sizeBytes} bytes, wasm=${result.bundledWasm}, unsigned)`,
  );
}
