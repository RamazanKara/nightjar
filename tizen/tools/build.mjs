// Builds an unsigned Samsung Tizen TV `.wgt` package for Nightjar.
//
// Usage:
//   node tools/build.mjs                      # package native Tizen WASM TV app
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
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  generateTokensCss,
  GLASS_CSS_PATH,
} from '../../design/prototype/tokens-css.mjs';
import { renderIconPng } from './icon.mjs';
import { createWgtZip } from './wgt.mjs';

const HERE = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT_DIR = resolve(HERE, '..');
const STRINGS_DIR = join(CLIENT_DIR, 'protocol', 'desktop-config', 'src', 'strings');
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

/**
 * Extract all `t('...')` / `t("...")` English UI keys referenced by `tv-app.js` and
 * compile a compact M69-compatible `locales.js` directly from Nightjar's canonical
 * shared 15-language string tables (`client/protocol/desktop-config/src/strings/*.jsonl`).
 * Zero translation tables are duplicated inside `client/tizen/`.
 */
export function generateLocalesJs(appSourcePaths = [join(HERE, 'app', 'tv-app.js')]) {
  const keys = new Set();
  const singleRe = /\bt\(\s*'((?:\\'|[^'])+)'/g;
  const doubleRe = /\bt\(\s*"((?:\\"|[^"])+)"/g;
  for (const srcPath of appSourcePaths) {
    if (!existsSync(srcPath)) continue;
    const text = readFileSync(srcPath, 'utf8');
    for (const m of text.matchAll(singleRe)) {
      keys.add(m[1].replace(/\\'/g, "'").replace(/\\\\/g, '\\'));
    }
    for (const m of text.matchAll(doubleRe)) {
      keys.add(m[1].replace(/\\"/g, '"').replace(/\\\\/g, '\\'));
    }
  }

  const tables = {};
  const supported = ['en'];
  if (existsSync(STRINGS_DIR)) {
    const files = readdirSync(STRINGS_DIR)
      .filter((f) => f.endsWith('.jsonl'))
      .sort();
    for (const file of files) {
      const lang = basename(file, '.jsonl').replace(/_/g, '-');
      supported.push(lang);
      const dict = {};
      const lines = readFileSync(join(STRINGS_DIR, file), 'utf8').split('\n');
      for (const line of lines) {
        const trimmed = line.trim();
        if (!trimmed) continue;
        try {
          const pair = JSON.parse(trimmed);
          if (Array.isArray(pair) && pair.length >= 2 && keys.has(pair[0]) && pair[1]) {
            dict[pair[0]] = pair[1];
          }
        } catch {
          // Ignore malformed line if any.
        }
      }
      tables[lang] = dict;
      const missing = [];
      for (const k of keys) {
        if (!dict[k]) missing.push(k);
      }
      if (missing.length > 0) {
        throw new Error(`Locale ${lang} missing ${missing.length} Tizen UI string(s): ${missing.slice(0, 5).join(', ')}`);
      }
    }
  }

  return `// Auto-generated at package time from client/protocol/desktop-config/src/strings/*.jsonl.
// All 15 Nightjar languages (en + 14 translated tables); strictly ES2017 / Chromium M69-safe.
(function (root) {
  'use strict';

  var SUPPORTED = ${JSON.stringify(supported)};
  var TABLES = ${JSON.stringify(tables)};

  function normalizeLang(raw) {
    if (!raw || typeof raw !== 'string') return 'en';
    var lower = raw.trim().toLowerCase().replace(/_/g, '-');
    if (lower.indexOf('zh') === 0) {
      if (lower.indexOf('tw') !== -1 || lower.indexOf('hk') !== -1 || lower.indexOf('mo') !== -1 || lower.indexOf('hant') !== -1) {
        return 'zh-hant';
      }
      return 'zh-hans';
    }
    if (lower.indexOf('pt') === 0) return 'pt-br';
    if (TABLES[lower]) return lower;
    var base = lower.split('-')[0];
    if (TABLES[base]) return base;
    return 'en';
  }

  function detectInitialLang() {
    try {
      if (root.location && root.location.search) {
        var m = /[?&]lang=([^&]+)/i.exec(root.location.search);
        if (m && m[1]) return normalizeLang(decodeURIComponent(m[1]));
      }
    } catch (_e) {}
    var nav = root.navigator || {};
    var cand = (nav.languages && nav.languages[0]) || nav.language || 'en';
    return normalizeLang(cand);
  }

  var activeLang = detectInitialLang();

  function setLang(code) {
    activeLang = normalizeLang(code);
    try {
      if (root.document && root.document.documentElement) {
        root.document.documentElement.setAttribute('lang', activeLang);
      }
    } catch (_e) {}
    return activeLang;
  }

  function t(en) {
    var dict = activeLang !== 'en' ? TABLES[activeLang] : null;
    var text = (dict && dict[en]) || en;
    if (arguments.length > 1) {
      var args = Array.prototype.slice.call(arguments, 1);
      var idx = 0;
      text = text.replace(/\\{(\\d*)\\}/g, function (_m, n) {
        var i = n === '' ? idx++ : Number(n);
        return args[i] != null ? String(args[i]) : '';
      });
    }
    return text;
  }

  setLang(activeLang);

  root.NightjarLocales = {
    SUPPORTED: SUPPORTED,
    TABLES: TABLES,
    normalizeLang: normalizeLang,
    getLang: function () { return activeLang; },
    setLang: setLang,
    t: t,
  };
})(typeof self !== 'undefined' ? self : (typeof window !== 'undefined' ? window : (typeof global !== 'undefined' ? global : this)));
`;
}

/**
 * Make shared `glass.css` Chromium M69/M76 compatible without modifying the shared
 * prototype source file: replace `inset:0` (Chrome 87+), strip `aspect-ratio` (Chrome 88+,
 * since `tv-app.js` sets explicit 2:3 pixel heights on `.cover`), and replace flex `gap`
 * (Chrome 84+, handled via explicit margins in `tizen-compat.css`).
 */
export function makeM69CompatibleCss(css) {
  return css
    .replace(/\binset\s*:\s*0\b/g, 'top:0;right:0;bottom:0;left:0')
    .replace(/\baspect-ratio\s*:[^;}\n]+;?/g, '')
    .replace(/([;{]\s*)gap\s*:[^;}\n]+;?/g, '$1');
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

  // Pull Nightjar's canonical shared TV design tokens, stylesheet, 15-language string tables,
  // mark, and fonts directly from client/design/ and client/protocol/ (zero copies in client/tizen/).
  if (!dist) {
    writeFileSync(join(stageDir, 'tokens.css'), generateTokensCss());
    const sharedGlass = makeM69CompatibleCss(
      readFileSync(GLASS_CSS_PATH, 'utf8').replaceAll(
        '../../protocol/desktop/assets/',
        './assets/',
      ),
    );
    writeFileSync(join(stageDir, 'glass.css'), sharedGlass);
    writeFileSync(join(stageDir, 'locales.js'), generateLocalesJs());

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
