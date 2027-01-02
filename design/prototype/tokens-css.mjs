// Generates Nightjar's CSS custom-property tokens from ../tokens.json.
// Imported by client/tizen/tools/build.mjs (single source of truth; no copy)
// and runnable directly to write client/design/prototype/tokens.css.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
export const TOKENS_JSON_PATH = resolve(here, '../tokens.json');
export const GLASS_CSS_PATH = resolve(here, 'glass.css');

const hex = (s) => [1, 3, 5, 7].map((i) => (s.length > i ? parseInt(s.slice(i, i + 2), 16) : 255));
const rgba = (s) => {
  const h = hex(s);
  return `rgba(${h[0]},${h[1]},${h[2]},${(h[3] / 255).toFixed(3)})`;
};
const isPx = (k, v) =>
  typeof v === 'number' &&
  (/^(radius|space|size|layout)\./.test(k) ||
    /^type\.\w+\.(size|line|track)$/.test(k) ||
    /^focus\.(ring|gap|halo)/.test(k) ||
    /shadow[YB]|glowBlur/.test(k));
const value = (k, v) => `${typeof v === 'string' && v.startsWith('#') ? rgba(v) : v}${isPx(k, v) ? 'px' : ''}`;
const prop = (k) => '--' + k.replace(/\./g, '-');

export function generateTokensCss(tokensPath = TOKENS_JSON_PATH) {
  const t = JSON.parse(readFileSync(tokensPath, 'utf8'));
  const block = (selector, prefix) => {
    let out = `${selector}{\n`;
    for (const [k, v] of Object.entries(t)) {
      if (!k.startsWith(prefix) || k.startsWith(prefix + 'glass.') || k.startsWith('$')) continue;
      if (!prefix && /^(hc|day|oled)\./.test(k)) continue;
      const bare = k.slice(prefix.length);
      out += `  ${prop(bare)}:${value(bare, v)};\n`;
    }
    return out + '}\n';
  };
  let css =
    block(':root', '') +
    block('[data-theme="day"]', 'day.') +
    block('[data-theme="oled"]', 'oled.') +
    block('[data-hc="1"]', 'hc.');
  const recipe = (selector, g) =>
    `${selector}{--fill:${rgba(g('fill'))};--rim:${rgba(g('rimMid'))};--rim-w:${g('rimWidth')}px;}\n`;
  for (const name of ['chrome', 'panel', 'menu', 'chip']) {
    for (const tier of ['live', 'baked', 'solid']) {
      css += recipe(`[data-tier="${tier}"] .g.${name}`, (k) => t[`glass.${name}.${tier}.${k}`]);
      if (t[`day.glass.${name}.${tier}.fill`]) {
        css += recipe(
          `[data-theme="day"][data-tier="${tier}"] .g.${name}`,
          (k) => t[`day.glass.${name}.${tier}.${k}`],
        );
      }
    }
  }
  return css;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  writeFileSync(resolve(here, 'tokens.css'), generateTokensCss());
}
