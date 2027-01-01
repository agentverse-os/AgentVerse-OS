#!/usr/bin/env node
// The colour schemes of the Desktop are those of "Agents" ("Colour schemes"): this check fails when they part. `npm run
// check` runs it in desktop/ and in agents/ui/.
//   1. Every palette colour: for each scheme, mode and accent the CSS of both apps is resolved the way the browser would (the
//      rules of the form `:root[data-…]…`, by specificity and order) and every token "Agents" draws with must have the same
//      value as its `--s-` copy on the Desktop (desktop/src/schemes.css).
//   2. The catalogue: ids, order, names and preview colours of SCHEMES and the four accents (agents/ui/src/lib/appearance.ts
//      against desktop/src/lib/schemes.ts).
//   3. The words: the names and hints of the schemes and the accents in all four languages of both dictionaries.
//   4. The key of the record both apps share.
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const at = (...p) => join(ROOT, ...p);
const read = (...p) => readFileSync(at(...p), 'utf8');
const problems = [];
const fail = (msg) => problems.push(msg);

// ---------- 1. the palettes ----------
/** The rules of a style sheet whose selectors are `:root` with attribute selectors only, in order. */
function rules(css, sheet) {
  const out = [];
  const src = css.replace(/\/\*[\s\S]*?\*\//g, '');
  const re = /([^{}]+)\{([^{}]*)\}/g;
  let m;
  while ((m = re.exec(src))) {
    const decls = [];
    for (const d of m[2].split(/;(?![^(]*\))/)) {
      const i = d.indexOf(':');
      if (i < 0) continue;
      const k = d.slice(0, i).trim();
      if (k.startsWith('--')) decls.push([k, d.slice(i + 1).trim()]);
    }
    if (!decls.length) continue;
    for (const sel of m[1].split(',').map(s => s.trim())) {
      const x = sel.match(/^:root((?:\[data-[\w-]+(?:="[^"]*")?\])*)$/);
      if (!x) continue;
      const conds = [...x[1].matchAll(/\[data-([\w-]+)(?:="([^"]*)")?\]/g)].map(([, k, v]) => [k, v ?? null]);
      out.push({ conds, weight: 1 + conds.length, order: out.length, decls, sheet });
    }
  }
  return out;
}
/** The custom properties of the root element in a state ({ theme, scheme, accent }): the cascade of the matching rules. */
function resolve(all, state) {
  const hit = all.filter(r => r.conds.every(([k, v]) => (v === null ? state[k] !== undefined : state[k] === v)));
  hit.sort((a, b) => a.weight - b.weight || a.order - b.order);
  const props = {};
  for (const r of hit) for (const [k, v] of r.decls) props[k] = v;
  return props;
}
const norm = (v, props) => String(v ?? '')
  .replace(/var\((--[\w-]+)\)/g, (_, k) => props[k] ?? `var(${k})`)
  .toLowerCase().replace(/\s+/g, ' ').replace(/(\d*\.\d+|\d+)/g, n => String(parseFloat(n))).trim();

const AGENTS = [...rules(read('agents/ui/src/app.css')), ...rules(read('agents/ui/src/lib/appearance.css'))].map((r, order) => ({ ...r, order }));
const DESKTOP = [...rules(read('desktop/src/app.css')), ...rules(read('desktop/src/schemes.css'))].map((r, order) => ({ ...r, order }));

const BASE = ['bg-0', 'bg-1', 'bg-2', 'bg-3', 'bg-4', 'fg-1', 'fg-2', 'fg-3', 'line-1', 'line-2', 'line-3', 'accent', 'accent-rgb', 'accent-fg', 'ok', 'warn', 'bad'];
const EXTRA = {
  retro: ['rt-face', 'rt-hi', 'rt-lite', 'rt-shadow', 'rt-dark', 'rt-well', 'rt-gray', 'rt-gray-edge', 'rt-dither-a', 'rt-title-a', 'rt-title-b', 'rt-title-fg',
    'rt-idle-a', 'rt-idle-b', 'rt-idle-fg', 'rt-on-warn', 'rt-glyph-up', 'rt-glyph-down', 'rt-glyph-left', 'rt-glyph-right'],
  crt: ['crt-rgb'],
};
const agentsCatalogue = await import(pathToFileURL(at('agents/ui/src/lib/appearance.ts')).href);
const desktopCatalogue = await import(pathToFileURL(at('desktop/src/lib/schemes.ts')).href);
const SCHEME_IDS = agentsCatalogue.SCHEMES.map(s => s.id);
const ACCENT_IDS = ['scheme', ...agentsCatalogue.ACCENTS.map(a => a.id)];
let compared = 0;
for (const scheme of SCHEME_IDS) for (const theme of ['dark', 'light']) for (const accent of ACCENT_IDS) {
  const a = resolve(AGENTS, { theme, scheme, accent, density: 'normal' });
  const d = resolve(DESKTOP, { theme, scheme, accent });
  // the Desktop's copies are named --s-<token>; a reference to another copy resolves inside the Desktop's own set
  const dn = Object.fromEntries(Object.entries(d).filter(([k]) => k.startsWith('--s-')).map(([k, v]) => ['--' + k.slice(4), v.replace(/var\(--s-/g, 'var(--')]));
  for (const token of [...BASE, ...(EXTRA[scheme] ?? [])]) {
    const k = `--${token}`;
    compared++;
    if (a[k] === undefined) { fail(`${scheme} ${theme} accent=${accent}: "Agents" has no ${k}`); continue; }
    if (dn[k] === undefined) { fail(`${scheme} ${theme} accent=${accent}: the Desktop has no --s-${token} (schemes.css)`); continue; }
    const av = norm(a[k], a), dv = norm(dn[k], dn);
    if (av !== dv) fail(`${scheme} ${theme} accent=${accent}: --s-${token} is ${dv} on the Desktop, ${av} in "Agents"`);
  }
}

// ---------- 2. the catalogue ----------
const A = agentsCatalogue.SCHEMES, D = desktopCatalogue.SCHEMES;
if (A.map(s => s.id).join() !== D.map(s => s.id).join()) fail(`the order of the schemes: Desktop ${D.map(s => s.id).join()} — "Agents" ${A.map(s => s.id).join()}`);
for (const s of A) {
  const t = D.find(x => x.id === s.id);
  if (!t) continue;
  if (t.label !== s.label) fail(`${s.id}: the name ${t.label} on the Desktop, ${s.label} in "Agents"`);
  if (!!t.labelKey !== !!s.labelKey) fail(`${s.id}: the name is translated in one app only`);
  for (const mode of ['dark', 'light']) for (const k of ['bg', 'panel', 'fg', 'accent'])
    if (String(t[mode][k]).toLowerCase() !== String(s[mode][k]).toLowerCase()) fail(`${s.id}: the preview ${mode}.${k} is ${t[mode][k]} on the Desktop, ${s[mode][k]} in "Agents"`);
}
const AA = agentsCatalogue.ACCENTS, DA = desktopCatalogue.SCHEME_ACCENTS;
if (AA.map(x => `${x.id}:${x.dark}:${x.light}`).join() !== DA.map(x => `${x.id}:${x.dark}:${x.light}`).join()) fail('the four accents (ids or swatches) differ');

// ---------- 3. the words ----------
async function messages(...p) {
  // a dictionary is a plain object handed to defineMessages: loaded without it
  const src = read(...p).replace(/^import[^\n]*\n/gm, '').replace(/export default defineMessages\(/, 'export default (');
  return (await import('data:text/javascript,' + encodeURIComponent(src))).default;
}
const am = await messages('agents/ui/src/lib/i18n/messages/appearance.ts');
const dm = await messages('desktop/src/lib/i18n/messages/theme.ts');
const WORDS = { 'theme.scheme': 'look.scheme', 'theme.schemeHint': 'look.schemeHint', 'theme.chooseScheme': 'look.chooseScheme', 'theme.accent.scheme': 'look.schemeAccent' };
for (const s of D) {
  WORDS[s.hint] = `look.scheme.${s.id}.hint`;
  if (s.labelKey) WORDS[s.labelKey] = `look.scheme.${s.id}`;
}
for (const x of DA) WORDS[x.key] = AA.find(y => y.id === x.id)?.key;
for (const lang of ['en', 'ru', 'uk', 'es']) for (const [dk, ak] of Object.entries(WORDS)) {
  if (dm[lang]?.[dk] === undefined) fail(`${lang}: the Desktop has no ${dk}`);
  else if (dm[lang][dk] !== am[lang]?.[ak]) fail(`${lang}: ${dk} is «${dm[lang][dk]}» on the Desktop, ${ak} is «${am[lang]?.[ak]}» in "Agents"`);
}

// ---------- 4. the record ----------
const KEY = desktopCatalogue.LINK_KEY;
if (!read('agents/ui/src/lib/prefs.svelte.ts').includes(`'${KEY}'`) || !read('agents/ui/index.html').includes(`'${KEY}'`)) fail(`"Agents" does not use the record ${KEY}`);

if (problems.length) {
  console.error(`schemes-check: ${problems.length} difference(s) between the Desktop and "Agents":`);
  for (const p of problems.slice(0, 60)) console.error('  ' + p);
  process.exit(1);
}
console.log(`schemes-check: ${SCHEME_IDS.length} schemes × 2 modes × ${ACCENT_IDS.length} accents, ${compared} colours, the catalogue and ${Object.keys(WORDS).length * 4} strings — the same in both apps`);
