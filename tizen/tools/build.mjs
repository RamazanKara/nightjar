// Builds an unsigned Samsung Tizen TV `.wgt` package for Nightjar.
//
// Usage:
//   node tools/build.mjs                      # package minimal bootstrap shell
//   node tools/build.mjs --dist path/to/play  # package built rust/web/dist/play
//   node tools/build.mjs --version 1.2.3      # override widget version (x.y.z)
//   node tools/build.mjs --out path/out.wgt   # override output path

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
import {
  generateTokensCss,
  GLASS_CSS_PATH,
} from '../../design/prototype/tokens-css.mjs';
import { renderIconPng } from './icon.mjs';
import { createWgtZip } from './wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT_DIR = resolve(HERE, '..');
const DEFAULT_BUILD = join(HERE, 'build');
const DEFAULT_WASM = join(
  HERE,
  'wasm',
  'target',
  'wasm32-wasip1',
  'release',
  'nightjar_tizen_wasm.wasm',
);
const WEBAPIS_TAG = '<script src="$WEBAPIS/webapis/webapis.js"></script>';

function parseArgs(argv) {
  const opts = { dist: null, version: null, out: null, stage: null };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--dist') opts.dist = resolve(argv[++i]);
    else if (arg === '--version') opts.version = argv[++i];
    else if (arg === '--out') opts.out = resolve(argv[++i]);
    else if (arg === '--stage') opts.stage = resolve(argv[++i]);
    else if (arg === '--shell') opts.dist = null;
    else throw new Error(`Unknown argument: ${arg}`);
  }
  return opts;
}

function readVersion(override) {
  if (override) {
    if (!/^\d+\.\d+\.\d+$/.test(override)) {
      throw new Error(`Widget version must be numeric x.y.z, got "${override}"`);
    }
    return override;
  }
  const pkg = JSON.parse(readFileSync(join(HERE, 'package.json'), 'utf8'));
  return /\d+\.\d+\.\d+/.exec(pkg.version)?.[0] ?? '0.0.1';
}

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

/** Rewrite an HTML file to include Samsung's `$WEBAPIS` script and relative `./` paths. */
export function rewriteIndexHtml(html) {
  let out = html.replace(/(["'(])\/play\//g, '$1./');
  if (!out.includes('webapis.js')) {
    const charsetAt = out.search(/<meta\s+charset/i);
    if (charsetAt >= 0) {
      const end = out.indexOf('>', charsetAt);
      if (end >= 0) {
        out = `${out.slice(0, end + 1)}\n    ${WEBAPIS_TAG}${out.slice(end + 1)}`;
      } else {
        out = `${WEBAPIS_TAG}\n${out}`;
      }
    } else {
      out = `${WEBAPIS_TAG}\n${out}`;
    }
  }
  return out;
}

/** Stamp `<widget ... version="x.y.z">` without touching the XML declaration version. */
export function stampConfigXml(xml, version) {
  return xml.replace(/(<widget\b[^>]*\sversion=")[^"]*"/, `$1${version}"`);
}

export function buildWgt({
  dist = null,
  version = '0.0.1',
  stageDir = join(DEFAULT_BUILD, 'app'),
  outPath = join(DEFAULT_BUILD, `nightjar-tizen-${version}.wgt`),
} = {}) {
  const sourceDir = dist ? resolve(dist) : join(HERE, 'app');
  if (!existsSync(join(sourceDir, 'index.html'))) {
    throw new Error(`Missing index.html in ${sourceDir}`);
  }

  rmSync(stageDir, { recursive: true, force: true });
  mkdirSync(stageDir, { recursive: true });
  cpSync(sourceDir, stageDir, { recursive: true });

  for (const [rel, abs] of collectFiles(stageDir)) {
    if (rel.endsWith('.map')) {
      rmSync(abs);
      continue;
    }
    if (/\.(js|mjs|css)$/.test(rel)) {
      let text = readFileSync(abs, 'utf8');
      text = text.replace(/\n?\/[/*]# sourceMappingURL=\S+\s*(\*\/)?\s*$/, '\n');
      if (dist) {
        text = text.replace(/(["'`])\/play\//g, '$1./');
      }
      writeFileSync(abs, text);
    }
  }

  const indexPath = join(stageDir, 'index.html');
  writeFileSync(indexPath, rewriteIndexHtml(readFileSync(indexPath, 'utf8')));

  const bridgeTarget = join(stageDir, 'tizen-bridge.js');
  if (!existsSync(bridgeTarget)) {
    cpSync(join(HERE, 'app', 'tizen-bridge.js'), bridgeTarget);
  }

  // Pull Nightjar's canonical shared TV design tokens, stylesheet, mark, and fonts
  // directly from client/design/ and client/protocol/desktop/assets/ (zero copies in client/tizen/).
  if (!dist) {
    writeFileSync(join(stageDir, 'tokens.css'), generateTokensCss());
    const sharedGlass = readFileSync(GLASS_CSS_PATH, 'utf8').replaceAll(
      '../../protocol/desktop/assets/',
      './assets/',
    );
    writeFileSync(join(stageDir, 'glass.css'), sharedGlass);

    const assetsDir = join(stageDir, 'assets');
    mkdirSync(assetsDir, { recursive: true });
    for (const font of ['Figtree-400.ttf', 'Figtree-600.ttf', 'Figtree-700.ttf']) {
      const src = join(CLIENT_DIR, 'protocol', 'desktop', 'assets', font);
      if (existsSync(src)) cpSync(src, join(assetsDir, font));
    }
    const markSvg = join(CLIENT_DIR, 'site', 'assets', 'nightjar.svg');
    if (existsSync(markSvg)) cpSync(markSvg, join(assetsDir, 'nightjar.svg'));

    if (existsSync(DEFAULT_WASM)) {
      cpSync(DEFAULT_WASM, join(stageDir, 'nightjar_tizen_wasm.wasm'));
    }
  }

  const configXml = stampConfigXml(readFileSync(join(HERE, 'tizen', 'config.xml'), 'utf8'), version);
  writeFileSync(join(stageDir, 'config.xml'), configXml);

  const iconSource = join(HERE, 'tizen', 'icon.png');
  const iconBytes = existsSync(iconSource) ? readFileSync(iconSource) : renderIconPng();
  writeFileSync(join(stageDir, 'icon.png'), iconBytes);

  const entries = collectFiles(stageDir).sort(([a], [b]) =>
    a === 'config.xml' ? -1 : b === 'config.xml' ? 1 : a < b ? -1 : 1,
  );
  mkdirSync(dirname(outPath), { recursive: true });
  writeFileSync(outPath, createWgtZip(entries.map(([rel, abs]) => [rel, readFileSync(abs)])));

  return {
    outPath,
    stageDir,
    version,
    mode: dist ? 'dist' : 'shell',
    fileCount: entries.length,
    sizeBytes: statSync(outPath).size,
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2));
  const version = readVersion(args.version);
  const result = buildWgt({
    dist: args.dist,
    version,
    stageDir: args.stage ?? join(DEFAULT_BUILD, 'app'),
    outPath: args.out ?? join(DEFAULT_BUILD, `nightjar-tizen-${version}.wgt`),
  });
  console.log(
    `wgt: ${result.outPath} (${result.fileCount} files, ${result.sizeBytes} bytes, version ${result.version}, mode ${result.mode}, unsigned)`,
  );
}
