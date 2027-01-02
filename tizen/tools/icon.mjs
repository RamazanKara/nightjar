// Pure-Node PNG generator for the Samsung Tizen TV launcher icon (512x423 RGBA).
// Draws Nightjar's faceted ruby mark (matching rust/web/src/components/BrandMark.svelte)
// centered on the dark TV icon background (#0B0A0E from protocol/webos/package/appinfo.json).

import { writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { deflateSync } from 'node:zlib';
import { crc32 } from './wgt.mjs';

const WIDTH = 512;
const HEIGHT = 423;

const BG = [0x0b, 0x0a, 0x0e];
const BRAND = [0xe1, 0x1d, 0x48]; // ruby red
const INK = [0xff, 0xf1, 0xf2];
const SHADOW = [0x00, 0x00, 0x00];

// Facets in 32x32 viewBox coordinates matching BrandMark.svelte.
const FACETS = [
  { color: BRAND, alpha: 1.0, pts: [[16, 0], [32, 16], [16, 32], [0, 16]] },
  { color: INK, alpha: 0.15, pts: [[0, 16], [16, 0], [16, 16]] },
  { color: INK, alpha: 0.24, pts: [[16, 0], [12, 16], [5, 16]] },
  { color: INK, alpha: 0.09, pts: [[16, 0], [32, 16], [20, 16]] },
  { color: SHADOW, alpha: 0.15, pts: [[0, 16], [16, 16], [16, 32]] },
  { color: SHADOW, alpha: 0.30, pts: [[16, 16], [32, 16], [16, 32]] },
  { color: SHADOW, alpha: 0.24, pts: [[16, 32], [20, 16], [26, 16]] },
  { color: INK, alpha: 0.18, pts: [[16, 0], [17, 16], [16, 32]] },
];

function pointInPolygon(x, y, pts) {
  let inside = false;
  for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
    const [xi, yi] = pts[i];
    const [xj, yj] = pts[j];
    const intersects = (yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi;
    if (intersects) inside = !inside;
  }
  return inside;
}

function blend(dst, src, alpha) {
  const inv = 1 - alpha;
  return [
    dst[0] * inv + src[0] * alpha,
    dst[1] * inv + src[1] * alpha,
    dst[2] * inv + src[2] * alpha,
  ];
}

function sampleMark(vx, vy) {
  let col = BG;
  for (const facet of FACETS) {
    if (pointInPolygon(vx, vy, facet.pts)) {
      col = blend(col, facet.color, facet.alpha);
    }
  }
  return col;
}

function pngChunk(type, data) {
  const typeBytes = Buffer.from(type, 'ascii');
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBytes, data])), 0);
  return Buffer.concat([len, typeBytes, data, crc]);
}

export function renderIconPng() {
  const markSize = 236;
  const ox = (WIDTH - markSize) / 2;
  const oy = (HEIGHT - markSize) / 2;
  const scale = 32 / markSize;
  const samples = [0.25, 0.75];

  const rowStride = 1 + WIDTH * 4;
  const raw = Buffer.alloc(HEIGHT * rowStride);

  for (let y = 0; y < HEIGHT; y++) {
    const rowStart = y * rowStride;
    raw[rowStart] = 0; // filter type: None
    for (let x = 0; x < WIDTH; x++) {
      let r = 0;
      let g = 0;
      let b = 0;
      for (const sy of samples) {
        for (const sx of samples) {
          const vx = (x + sx - ox) * scale;
          const vy = (y + sy - oy) * scale;
          const c = vx >= -0.5 && vx <= 32.5 && vy >= -0.5 && vy <= 32.5 ? sampleMark(vx, vy) : BG;
          r += c[0];
          g += c[1];
          b += c[2];
        }
      }
      const px = rowStart + 1 + x * 4;
      raw[px] = Math.round(r / 4);
      raw[px + 1] = Math.round(g / 4);
      raw[px + 2] = Math.round(b / 4);
      raw[px + 3] = 255;
    }
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(WIDTH, 0);
  ihdr.writeUInt32BE(HEIGHT, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  return Buffer.concat([
    signature,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw, { level: 9 })),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  const out = join(root, 'tizen', 'icon.png');
  const png = renderIconPng();
  writeFileSync(out, png);
  console.log(`icon: ${out} (${WIDTH}x${HEIGHT}, ${png.length} bytes)`);
}
