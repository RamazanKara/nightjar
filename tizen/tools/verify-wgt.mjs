// Verifies a built Samsung Tizen `.wgt` archive without requiring Tizen Studio:
// checks ZIP central directory, CRC-32 of every entry, `config.xml` position and
// fields, public-only privileges, `icon.png` PNG dimensions (512x423), `$WEBAPIS`
// script injection, absence of `.map` files, and absence of root-relative `/play/`.

import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateRawSync } from 'node:zlib';
import { crc32 } from './wgt.mjs';

const PUBLIC_PRIVILEGES = new Set([
  'http://tizen.org/privilege/internet',
  'http://tizen.org/privilege/tv.inputdevice',
  'http://developer.samsung.com/privilege/network.public',
  'http://developer.samsung.com/privilege/productinfo',
]);

const PROBE_EXTRA_PRIVILEGES = new Set([
  'http://tizen.org/privilege/filesystem.read',
  'http://tizen.org/privilege/filesystem.write',
]);

/** Minimal ZIP reader sufficient for archives produced by `wgt.mjs` or `tizen package`. */
export function readZipEntries(buffer) {
  let eocdOffset = -1;
  for (let i = buffer.length - 22; i >= Math.max(0, buffer.length - 65557); i--) {
    if (buffer.readUInt32LE(i) === 0x06054b50) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset < 0) {
    throw new Error('Not a valid ZIP/WGT archive (missing EOCD record)');
  }

  const totalEntries = buffer.readUInt16LE(eocdOffset + 10);
  const centralOffset = buffer.readUInt32LE(eocdOffset + 16);
  const entries = [];
  let cursor = centralOffset;

  for (let i = 0; i < totalEntries; i++) {
    if (buffer.readUInt32LE(cursor) !== 0x02014b50) {
      throw new Error(`Corrupt central directory entry ${i}`);
    }
    const method = buffer.readUInt16LE(cursor + 10);
    const expectedCrc = buffer.readUInt32LE(cursor + 16);
    const compressedSize = buffer.readUInt32LE(cursor + 20);
    const uncompressedSize = buffer.readUInt32LE(cursor + 24);
    const nameLen = buffer.readUInt16LE(cursor + 28);
    const extraLen = buffer.readUInt16LE(cursor + 30);
    const commentLen = buffer.readUInt16LE(cursor + 32);
    const localOffset = buffer.readUInt32LE(cursor + 42);
    const name = buffer.subarray(cursor + 46, cursor + 46 + nameLen).toString('utf8');
    cursor += 46 + nameLen + extraLen + commentLen;

    if (buffer.readUInt32LE(localOffset) !== 0x04034b50) {
      throw new Error(`Corrupt local header for "${name}"`);
    }
    const localNameLen = buffer.readUInt16LE(localOffset + 26);
    const localExtraLen = buffer.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLen + localExtraLen;
    const rawData = buffer.subarray(dataStart, dataStart + compressedSize);
    const data = method === 0 ? rawData : method === 8 ? inflateRawSync(rawData) : null;
    if (data === null) {
      throw new Error(`Unsupported compression method ${method} for "${name}"`);
    }
    if (data.length !== uncompressedSize) {
      throw new Error(`Size mismatch for "${name}": expected ${uncompressedSize}, got ${data.length}`);
    }
    const actualCrc = crc32(data);
    if (actualCrc !== expectedCrc) {
      throw new Error(`CRC-32 mismatch for "${name}"`);
    }
    entries.push({ name, data });
  }
  return entries;
}

export function verifyWgtBuffer(buffer, options = {}) {
  const errors = [];
  const entries = readZipEntries(buffer);
  const byName = new Map(entries.map((entry) => [entry.name, entry.data]));

  if (entries.length === 0 || entries[0].name !== 'config.xml') {
    errors.push('config.xml must be the first archive entry');
  }
  if (!byName.has('index.html')) {
    errors.push('missing index.html');
  }
  if (!byName.has('icon.png')) {
    errors.push('missing icon.png');
  }

  const PRIVATE_PATTERNS = [
    [/\/home\/[a-z0-9._-]+\//i, 'local /home/<user>/ path'],
    [/\/Users\/[a-z0-9._-]+\//i, 'local /Users/<user>/ path'],
    [/[A-Z]:\\Users\\/i, 'local Windows user path'],
    [/\b192\.168\.\d+\.\d+\b/, 'private LAN IPv4'],
    [/\b10\.\d+\.\d+\.\d+\b/, 'private 10.x IPv4'],
    [/\bTESTDUID[A-Z0-9]*\b/, 'test DUID'],
  ];

  for (const { name, data } of entries) {
    if (name.endsWith('.map')) {
      errors.push(`source map must not be packaged: ${name}`);
    }
    if (name === 'shell.js') {
      errors.push('obsolete shell.js must not be packaged');
    }
    if (name.endsWith('.wasm')) {
      const latin1 = data.toString('latin1');
      for (const [re, label] of PRIVATE_PATTERNS.slice(0, 3)) {
        if (re.test(latin1)) {
          errors.push(`private path (${label}) embedded in ${name}`);
        }
      }
      if (latin1.includes('nightjar-tizen-1')) {
        errors.push(`hardcoded static rikey found in ${name}`);
      }
      if (latin1.includes('__wbindgen_')) {
        errors.push(`dead wasm-bindgen export found in ${name}`);
      }
      if (latin1.includes('nj_bench_make_opus_packet')) {
        errors.push(`benchmark-only nj_bench_make_opus_packet must not be packaged in ${name}`);
      }
      if (data.includes(Buffer.from([0x80, 0x80, 0x80, 0x80, 0x00]))) {
        errors.push(
          `padded 5-byte LEB128 relocation found in ${name} (build with -C link-arg=--compress-relocations for Tizen 6.0/7.0 V8)`,
        );
      }
    }
    if (/\.(html|js|mjs|css|xml|json|txt)$/i.test(name)) {
      const text = data.toString('utf8');
      for (const [re, label] of PRIVATE_PATTERNS) {
        if (re.test(text)) {
          errors.push(`private data (${label}) found in ${name}`);
        }
      }
      if (/\bexperimental\b/i.test(text)) {
        errors.push(`forbidden word "experimental" found in ${name}`);
      }
    }
    if (name.endsWith('.css') || name.endsWith('.html')) {
      const text = data.toString('utf8').replace(/\/\*[\s\S]*?\*\//g, '').replace(/<!--[\s\S]*?-->/g, '');
      if (/\binset\s*:\s*0\b/.test(text)) {
        errors.push(`Chromium M69-M86 incompatible CSS (inset: 0) in ${name}`);
      }
      if (/\baspect-ratio\s*:/.test(text)) {
        errors.push(`Chromium M69-M87 incompatible CSS (aspect-ratio) in ${name}`);
      }
    }
    if (name.endsWith('.js')) {
      // Enforce Chromium M69 (Tizen 5.5/6.0) ES2017 & CSS safety on packaged JS.
      const stripped = data.toString('utf8').replace(/\/\/[^\n]*/g, '').replace(/\/\*[\s\S]*?\*\//g, '');
      const M69_FORBIDDEN = [
        [/\bglobalThis\b/, 'globalThis (Chrome 71+)'],
        [/\?\./, 'optional chaining ?. (Chrome 80+)'],
        [/\?\?/, 'nullish coalescing ?? (Chrome 80+)'],
        [/\b\d+n\b/, 'BigInt literal (unsafe on M69 WASM/JS)'],
        [/\.replaceAll\s*\(/, 'String.prototype.replaceAll (Chrome 85+)'],
        [/\bObject\.fromEntries\b/, 'Object.fromEntries (Chrome 73+)'],
        [/\.style\.zoom\b/, 'non-standard style.zoom (use CSS transform scale)'],
        [/\binset\s*:\s*0\b/, 'CSS inset:0 (Chrome 87+)'],
        [/\baspect-ratio\s*:/, 'CSS aspect-ratio (Chrome 88+)'],
        [/Math\.random\s*\(/, 'Math.random() forbidden in security/TV runtime'],
      ];
      for (const [re, label] of M69_FORBIDDEN) {
        if (re.test(stripped)) {
          errors.push(`Chromium M69/security-incompatible JS (${label}) in ${name}`);
        }
      }
    }
  }

  const rawConfigXml = byName.get('config.xml')?.toString('utf8') ?? '';
  const configXml = rawConfigXml.replace(/<!--[\s\S]*?-->/g, '');
  if (rawConfigXml) {
    if (!/<\?xml\s+version="1\.0"/.test(rawConfigXml)) {
      errors.push('XML declaration must keep version="1.0"');
    }
    const versionMatch = /<widget\b[^>]*\sversion="([^"]+)"/.exec(configXml);
    if (!versionMatch || !/^\d+\.\d+\.\d+$/.test(versionMatch[1])) {
      errors.push(`invalid widget version: ${versionMatch?.[1] ?? 'missing'}`);
    }
    const appMatch = /<tizen:application\b[^>]*\sid="([^"]+)"[^>]*\spackage="([^"]+)"[^>]*\srequired_version="([^"]+)"/.exec(configXml);
    if (!appMatch) {
      errors.push('missing valid <tizen:application id=... package=... required_version=.../>');
    } else {
      const [, appId, pkgId] = appMatch;
      if (!/^[A-Za-z0-9]{10}$/.test(pkgId)) {
        errors.push(`package id must be 10 alphanumeric chars, got "${pkgId}"`);
      }
      if (!appId.startsWith(`${pkgId}.`)) {
        errors.push(`application id "${appId}" must start with "${pkgId}."`);
      }
    }
    if (!/<tizen:profile\s+name="tv-samsung"\s*\/>/.test(configXml)) {
      errors.push('missing <tizen:profile name="tv-samsung"/>');
    }
    if (/<tizen:allow-navigation\b/.test(configXml)) {
      errors.push('must not declare <tizen:allow-navigation> (breaks inline styles via strict CSP)');
    }
    if (/use\.game\.mode/.test(configXml)) {
      errors.push('must not force use.game.mode metadata (causes frame-1 freeze on Tizen 9/10)');
    }
    const isProbeWidget =
      Boolean(options.allowProbePrivileges) ||
      (appMatch && appMatch[1] === 'ntjrProbe0.NightjarProbe');
    for (const match of configXml.matchAll(/<tizen:privilege\s+name="([^"]+)"/g)) {
      const priv = match[1];
      if (!PUBLIC_PRIVILEGES.has(priv) && !(isProbeWidget && PROBE_EXTRA_PRIVILEGES.has(priv))) {
        errors.push(`non-allowlisted privilege: ${priv}`);
      }
    }
  }

  const icon = byName.get('icon.png');
  if (icon) {
    const pngSig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
    if (icon.length < 24 || !icon.subarray(0, 8).equals(pngSig)) {
      errors.push('icon.png is not a valid PNG');
    } else {
      const w = icon.readUInt32BE(16);
      const h = icon.readUInt32BE(20);
      if (w !== 512 || h !== 423) {
        errors.push(`icon.png must be 512x423, got ${w}x${h}`);
      }
    }
  }

  const html = byName.get('index.html')?.toString('utf8') ?? '';
  if (html) {
    if (!html.includes('$WEBAPIS/webapis/webapis.js')) {
      errors.push('index.html missing $WEBAPIS/webapis/webapis.js script tag');
    }
    if (/["'(]\/play\//.test(html)) {
      errors.push('index.html still contains root-relative /play/ reference');
    }
  }

  return { ok: errors.length === 0, errors, entryNames: entries.map((e) => e.name) };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
  const target = process.argv[2] ? resolve(process.argv[2]) : join(root, 'build', `nightjar-tizen-${pkg.version}.wgt`);
  const result = verifyWgtBuffer(readFileSync(target));
  if (!result.ok) {
    console.error('verify failed:\n' + result.errors.map((e) => `  - ${e}`).join('\n'));
    process.exit(1);
  }
  console.log(`ok: ${target} (${result.entryNames.length} entries)`);
}
