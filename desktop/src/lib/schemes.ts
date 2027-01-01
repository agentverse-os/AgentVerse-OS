// The colour schemes shared with "Agents" ("Colour schemes"): the same ids, order, names and preview colours as
// agents/ui/src/lib/appearance.ts, the names and hints said in the same words (the dictionary theme.ts).
// scripts/schemes-check.mjs fails when the two catalogues part. No imports: the check loads this file as it is.

export type SchemeId = 'classic' | 'graphite' | 'nord' | 'dracula' | 'monokai' | 'solarized' | 'contrast' | 'matrix' | 'cyber' | 'retro' | 'crt';
/** The accent under a scheme: the scheme's own one or one of the four choices of "Agents". */
export type SchemeAccent = 'scheme' | 'blue' | 'violet' | 'green' | 'orange';

type PreviewColors = { bg: string; panel: string; fg: string; accent: string };
export type Scheme = {
  id: SchemeId;
  label: string;
  /** A name that is a word rather than a brand is translated: the dictionary key, `label` stays the fallback. */
  labelKey?: string;
  hint: string;
  /** The scheme brings its own shape: the look it puts on (app.css, `:root[data-look="…"]`). */
  shape?: 'retro' | 'crt';
  dark: PreviewColors;
  light: PreviewColors;
};

export const SCHEMES: readonly Scheme[] = [
  { id: 'classic', label: 'Classic', hint: 'theme.s.classic.hint',
    dark: { bg: '#0a0c10', panel: '#141821', fg: '#e8ebf1', accent: '#6d9cff' },
    light: { bg: '#eef1f6', panel: '#ffffff', fg: '#151a24', accent: '#3d6fe0' } },
  { id: 'graphite', label: 'Graphite', hint: 'theme.s.graphite.hint',
    dark: { bg: '#111315', panel: '#1d2024', fg: '#edf0f4', accent: '#96b4f4' },
    light: { bg: '#f0f1f3', panel: '#ffffff', fg: '#202329', accent: '#315caf' } },
  { id: 'nord', label: 'Nord', hint: 'theme.s.nord.hint',
    dark: { bg: '#242933', panel: '#2e3440', fg: '#eceff4', accent: '#88c0d0' },
    light: { bg: '#e8eef2', panel: '#ffffff', fg: '#273344', accent: '#2b6176' } },
  { id: 'dracula', label: 'Dracula', hint: 'theme.s.dracula.hint',
    dark: { bg: '#1d1e28', panel: '#282a36', fg: '#f8f8f2', accent: '#bd93f9' },
    light: { bg: '#f1edf8', panel: '#ffffff', fg: '#30263e', accent: '#7740a9' } },
  { id: 'monokai', label: 'Monokai', hint: 'theme.s.monokai.hint',
    dark: { bg: '#1d1e19', panel: '#272a23', fg: '#f8f8ee', accent: '#a6e22e' },
    light: { bg: '#f1f0e8', panel: '#fffffb', fg: '#2c3024', accent: '#406014' } },
  { id: 'solarized', label: 'Solarized', hint: 'theme.s.solarized.hint',
    dark: { bg: '#002b36', panel: '#083b46', fg: '#f3eedf', accent: '#8fc2d6' },
    light: { bg: '#eee8d5', panel: '#fff9e9', fg: '#263e45', accent: '#145e73' } },
  { id: 'contrast', label: 'Contrast', hint: 'theme.s.contrast.hint',
    dark: { bg: '#000000', panel: '#111111', fg: '#ffffff', accent: '#9bc8ff' },
    light: { bg: '#ffffff', panel: '#ffffff', fg: '#000000', accent: '#004c99' } },
  { id: 'matrix', label: 'Matrix', hint: 'theme.s.matrix.hint',
    dark: { bg: '#030b07', panel: '#0b1911', fg: '#b9d8c1', accent: '#55f28a' },
    light: { bg: '#e5f2e9', panel: '#f8fff9', fg: '#203f2a', accent: '#116c39' } },
  { id: 'cyber', label: 'Cyber', hint: 'theme.s.cyber.hint',
    dark: { bg: '#0b0a18', panel: '#18162b', fg: '#d8cbe5', accent: '#f3db46' },
    light: { bg: '#eeecf9', panel: '#fdfbff', fg: '#302444', accent: '#774c00' } },
  { id: 'retro', label: 'Retro 95', labelKey: 'theme.s.retro', hint: 'theme.s.retro.hint', shape: 'retro',
    dark: { bg: '#3c3c3c', panel: '#1e1e1e', fg: '#e8e8e8', accent: '#8ab4ff' },
    light: { bg: '#c0c0c0', panel: '#ffffff', fg: '#000000', accent: '#000080' } },
  { id: 'crt', label: 'Retro Terminal', labelKey: 'theme.s.crt', hint: 'theme.s.crt.hint', shape: 'crt',
    dark: { bg: '#020502', panel: '#0d200f', fg: '#4ee35a', accent: '#62f76c' },
    light: { bg: '#f5f1e4', panel: '#e3ebd5', fg: '#1b231c', accent: '#253229' } },
];

/** The four accents of "Agents" with their colours in both modes (the swatches; the CSS of schemes.css is what draws). */
export const SCHEME_ACCENTS = [
  { id: 'blue', key: 'theme.accent.blue', dark: '#8fbbff', light: '#2950a6' },
  { id: 'violet', key: 'theme.accent.violet', dark: '#bbaeff', light: '#523db6' },
  { id: 'green', key: 'theme.accent.green', dark: '#53dda0', light: '#10623a' },
  { id: 'orange', key: 'theme.accent.orange', dark: '#ffbc73', light: '#854011' },
] as const;

/** The record both modes of the app share: the last scheme and the last mode chosen in either of them, each with
 *  the time it was chosen. "Agents" keeps its own copy of these lines (agents/ui/src/lib/prefs.svelte.ts). */
export const LINK_KEY = 'cloudos.scheme.v1';
export type ModeChoice = 'dark' | 'light' | 'system';
export type LinkRecord = { scheme?: SchemeId; schemeAt?: number; mode?: ModeChoice; modeAt?: number };

const MODES: readonly ModeChoice[] = ['dark', 'light', 'system'];
const isScheme = (v: unknown): v is SchemeId => SCHEMES.some(s => s.id === v);
const stamp = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : 0);

/** A record as stored, with anything unknown dropped. */
export function cleanLink(raw: unknown): LinkRecord {
  const r = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  const out: LinkRecord = {};
  if (isScheme(r.scheme) && stamp(r.schemeAt)) { out.scheme = r.scheme; out.schemeAt = stamp(r.schemeAt); }
  if (MODES.includes(r.mode as ModeChoice) && stamp(r.modeAt)) { out.mode = r.mode as ModeChoice; out.modeAt = stamp(r.modeAt); }
  return out;
}

/** Two records merged field by field: the later choice wins (last writer wins, per field). */
export function mergeLink(a: LinkRecord, b: LinkRecord): LinkRecord {
  const out: LinkRecord = {};
  const s = (b.schemeAt ?? 0) > (a.schemeAt ?? 0) ? b : a;
  if (s.scheme) { out.scheme = s.scheme; out.schemeAt = s.schemeAt; }
  const m = (b.modeAt ?? 0) > (a.modeAt ?? 0) ? b : a;
  if (m.mode) { out.mode = m.mode; out.modeAt = m.modeAt; }
  return out;
}

export const sameLink = (a: LinkRecord, b: LinkRecord) =>
  a.scheme === b.scheme && (a.schemeAt ?? 0) === (b.schemeAt ?? 0) && a.mode === b.mode && (a.modeAt ?? 0) === (b.modeAt ?? 0);
