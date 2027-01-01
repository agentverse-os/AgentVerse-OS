// Desktop appearance: as in a desktop OS — theme, accent, background, scale, density, rounding, font, contrast,
// animations. The source of truth is the core (/api/settings/desktop), a copy in localStorage for instant application
// before the network answers.
import { api } from './api';
import { i18n, type LangSetting } from './i18n.svelte';
import { SCHEMES, LINK_KEY, cleanLink, mergeLink, sameLink, type SchemeId, type SchemeAccent, type LinkRecord } from './schemes';

export type ThemeMode = 'dark' | 'light' | 'system';
export interface Appearance {
  mode: ThemeMode;
  accent: string;              // hex
  background: string;          // background preset id or 'none' | 'custom'
  backgroundUrl: string;       // for 'custom'
  backgroundBlur: number;      // 0..20 px
  textScale: number;           // 0.85..1.3
  density: 'compact' | 'normal' | 'comfortable';
  radius: 'sharp' | 'normal' | 'round';
  font: 'system' | 'humanist' | 'grotesk' | 'mono';
  contrast: 'normal' | 'high';
  reduceMotion: boolean;
  transparency: boolean;       // translucent panels over the background
  iconSize: 'small' | 'medium' | 'large';
  showWorkspaceIps: boolean;
  /** Pinned system apps on the taskbar; by default the bar shows only open windows. */
  taskbarPinned?: boolean;
  /** Idle screensaver, minutes; 0 — off. */
  screensaver?: number;
  /** Surfaces: flat — flat panels, glass — glass (strong blur, highlights, light edges), oled — pure black. */
  surface?: 'flat' | 'glass' | 'oled';
  /** Desktop UI language (shared across all devices); auto — by the browser language. */
  language?: LangSetting;
  /** Shell look: default — the taskbar and windows as is; umbrel — like umbrelOS 2 (a dock at the bottom, an app grid with a
   *  greeting,
   * "sheet" windows, a material with dark tinting, the accent from the wallpaper); retro — a mid-90s desktop for fun: the
   * default shell in one grey with hard bevels, a title bar in the accent, square corners (a block of tokens and rules in
   * app.css, no component knows about it). Set by a ready-made theme, the other settings on top. crt — the phosphor
   * terminal of the scheme "Retro Terminal" (tokens and rules too); retro and crt belong to their schemes. */
  look?: 'default' | 'umbrel' | 'retro' | 'crt';
  /** A colour scheme shared with "Agents" ("Colour schemes"); none — the Desktop's own palettes, the ready-made themes. */
  scheme?: SchemeId;
  /** The accent under a scheme: the scheme's own or one of the four choices of "Agents". */
  schemeAccent?: SchemeAccent;
  /** The look and the wallpaper the owner had before a scheme with a shape of its own put its look on; leaving the scheme
   *  brings them back. */
  before?: { look: 'default' | 'umbrel'; background: string; backgroundBlur: number };
  /** The last choice shared with "Agents" that this Desktop made or took (the record LINK_KEY). It travels with the
   *  appearance to the core, so a choice made on one device reaches "Agents" on another. */
  shared?: LinkRecord;
  /** "Own theme for the Desktop": the link with "Agents" off, each mode keeps its own choice. */
  ownScheme?: boolean;
}

export const DEFAULTS: Appearance = {
  mode: 'dark', accent: '#5BBFCB', background: 'nebula', backgroundUrl: '', backgroundBlur: 0, textScale: 1, density: 'normal',
  radius: 'normal', font: 'grotesk', contrast: 'normal', reduceMotion: false, transparency: true, iconSize: 'medium', showWorkspaceIps: true, taskbarPinned: false, screensaver: 10, surface: 'flat', language: 'auto', look: 'default',
};

export const ACCENTS = ['#5BBFCB', '#4F8EF7', '#7C6CF6', '#D65DB1', '#EB5757', '#F2994A', '#F2C94C', '#6FCF97', '#2FB39B', '#9AA3A8'];
type Layers = { dark: string; light: string; top?: { dark: string; light: string } };
/** top — a second layer on top, the blur slider affects it five times weaker (the mark stays sharp); portrait — the same layers for a vertical screen
 *  (phone):
 * a landscape image in cover mode on the phone is cropped to the middle third, and the mark with the caption do not
 * get into the frame. */
/** label — a dictionary key (i18n/messages/theme.ts): show via t(b.label). brand — the wallpaper color for the accent (like
 *  brandColorHsl
 * of umbrelOS wallpapers): in the umbrel look choosing such a wallpaper sets the
 * accent too. */
export const BACKGROUNDS: ({ id: string; label: string; portrait?: Layers; brand?: string } & Layers)[] = [
  { id: 'none', label: 'theme.bg.none', dark: 'none', light: 'none' },
  { id: 'black', label: 'theme.bg.black', dark: '#000000', light: '#ffffff' },
  { id: 'monolith', label: 'theme.bg.monolith', dark: "url('/wallpaper-monolith-bg.webp') center / cover no-repeat #0B0D14", light: "url('/wallpaper-monolith-light-bg.webp') center / cover no-repeat #F4F7FF", top: { dark: "url('/wallpaper-monolith-mark.webp') center / cover no-repeat", light: "url('/wallpaper-monolith-mark.webp') center / cover no-repeat" },
    portrait: { dark: "url('/wallpaper-monolith-bg-portrait.webp') center / cover no-repeat #0B0D14", light: "url('/wallpaper-monolith-light-bg-portrait.webp') center / cover no-repeat #F4F7FF", top: { dark: "url('/wallpaper-monolith-mark-portrait.webp') center / cover no-repeat", light: "url('/wallpaper-monolith-mark-portrait.webp') center / cover no-repeat" } } },
  { id: 'monolith-lockup', label: 'theme.bg.monolithLockup', dark: "url('/wallpaper-monolith-lockup-bg.webp') center / cover no-repeat #0B0D14", light: "url('/wallpaper-monolith-lockup-light-bg.webp') center / cover no-repeat #F4F7FF", top: { dark: "url('/wallpaper-monolith-lockup.webp') center / cover no-repeat", light: "url('/wallpaper-monolith-lockup-light.webp') center / cover no-repeat" },
    portrait: { dark: "url('/wallpaper-monolith-lockup-bg-portrait.webp') center / cover no-repeat #0B0D14", light: "url('/wallpaper-monolith-lockup-light-bg-portrait.webp') center / cover no-repeat #F4F7FF", top: { dark: "url('/wallpaper-monolith-lockup-portrait.webp') center / cover no-repeat", light: "url('/wallpaper-monolith-lockup-light-portrait.webp') center / cover no-repeat" } } },
  { id: 'monolith-quiet', label: 'theme.bg.monolithQuiet', dark: "url('/wallpaper-monolith-quiet.webp') center / cover no-repeat #0B0D14", light: "url('/wallpaper-monolith-light-bg.webp') center / cover no-repeat #F4F7FF" },
  // Umbrel theme scenes (assets/scenes.py): the landscapes are the same for the dark and light modes,
  // like photo wallpaper
  { id: 'umbrel-sunset', label: 'theme.bg.umbrelSunset', brand: '#F2690D', dark: "url('/wallpaper-umbrel-sunset.webp') center / cover no-repeat #1B1030", light: "url('/wallpaper-umbrel-sunset.webp') center / cover no-repeat #1B1030" },
  { id: 'umbrel-dusk', label: 'theme.bg.umbrelDusk', brand: '#DD1371', dark: "url('/wallpaper-umbrel-dusk.webp') center / cover no-repeat #3B1560", light: "url('/wallpaper-umbrel-dusk.webp') center / cover no-repeat #3B1560" },
  { id: 'umbrel-dunes', label: 'theme.bg.umbrelDunes', brand: '#B86200', dark: "url('/wallpaper-umbrel-dunes.webp') center / cover no-repeat #2A2F63", light: "url('/wallpaper-umbrel-dunes.webp') center / cover no-repeat #2A2F63" },
  { id: 'umbrel-aurora', label: 'theme.bg.umbrelAurora', brand: '#702EFF', dark: "url('/wallpaper-umbrel-aurora.webp') center / cover no-repeat #040713", light: "url('/wallpaper-umbrel-aurora.webp') center / cover no-repeat #040713" },
  { id: 'nebula', label: 'theme.bg.nebula', dark: 'radial-gradient(1200px 800px at 15% 10%, #1b2a33 0%, transparent 60%), radial-gradient(900px 600px at 85% 90%, #23202f 0%, transparent 55%), #121416', light: 'radial-gradient(1200px 800px at 15% 10%, #dbeef2 0%, transparent 60%), radial-gradient(900px 600px at 85% 90%, #ece8f7 0%, transparent 55%), #f4f6f7' },
  { id: 'dusk', label: 'theme.bg.dusk', dark: 'linear-gradient(160deg, #141a22 0%, #1c1630 60%, #0f1315 100%)', light: 'linear-gradient(160deg, #eef3f8 0%, #f3edf9 60%, #ffffff 100%)' },
  { id: 'forest', label: 'theme.bg.forest', dark: 'linear-gradient(180deg, #0f1a16 0%, #121416 70%)', light: 'linear-gradient(180deg, #e9f4ee 0%, #f6f8f7 70%)' },
  { id: 'graphite', label: 'theme.bg.graphite', dark: 'linear-gradient(135deg, #1a1d21, #0e1012)', light: 'linear-gradient(135deg, #f7f7f8, #e9ebee)' },
  // the retro look: one flat colour, the same in both modes
  { id: 'retro-teal', label: 'theme.bg.retroTeal', dark: '#008080', light: '#008080' },
  { id: 'custom', label: 'theme.bg.custom', dark: 'none', light: 'none' },
];
const FONTS: Record<Appearance['font'], string> = {
  system: 'system-ui, -apple-system, "Segoe UI", Roboto, sans-serif',
  humanist: '"Segoe UI", "Trebuchet MS", Verdana, system-ui, sans-serif',
  grotesk: 'Inter, "Helvetica Neue", Arial, system-ui, sans-serif',  // self-hosted (public/fonts, app.css @font-face)
  mono: 'ui-monospace, "JetBrains Mono", Menlo, Consolas, monospace',
};
/** The face of the retro look: compact sans faces a machine may have, nothing is shipped. It stands in for the two neutral
 *  choices of the font setting (system, grotesk); the humanist and the monospaced ones stay what they are. The theme itself
 *  does not touch the setting, so leaving the look brings the owner's font back. */
const RETRO_FONT = 'Tahoma, "MS Sans Serif", Verdana, "DejaVu Sans", system-ui, sans-serif';
/** The face of the crt look: the monospaced face "Agents" draws its terminal scheme with (its default code font), standing
 *  in for the same two neutral choices. */
const CRT_FONT = '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';
const KEY = 'cloudos.appearance.v1';

export function load(): Appearance {
  try { return { ...DEFAULTS, ...JSON.parse(localStorage.getItem(KEY) ?? '{}') }; } catch { return { ...DEFAULTS }; }
}
export function saveLocal(a: Appearance) { try { localStorage.setItem(KEY, JSON.stringify(a)); } catch {} }
export async function saveRemote(a: Appearance) { try { await api.putDesktopSettings({ appearance: a }); } catch {} }
export async function loadRemote(): Promise<Appearance | null> {
  try { const s = await api.desktopSettings(); return s?.appearance ? { ...DEFAULTS, ...s.appearance } : null; } catch { return null; }
}

function hexToRgb(hex: string): [number, number, number] {
  const h = hex.replace('#', ''); const n = parseInt(h.length === 3 ? h.split('').map(c => c + c).join('') : h, 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
/** Text contrast on the accent: dark text on a light accent and vice versa. */
function onAccent(hex: string) { const [r, g, b] = hexToRgb(hex); return (0.299 * r + 0.587 * g + 0.114 * b) > 150 ? '#0b1416' : '#ffffff'; }

const PORTRAIT = '(orientation: portrait)';
function isPortrait() { return typeof matchMedia === 'function' && matchMedia(PORTRAIT).matches; }

export function effectiveMode(a: Appearance): 'dark' | 'light' {
  if (a.mode !== 'system') return a.mode;
  return matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
}

/** The mode the palette is drawn in: the umbrel look is always dark (the cards of the schemes preview what is drawn). */
export function drawnMode(a: Appearance): 'dark' | 'light' { return lookOf(a) === 'umbrel' ? 'dark' : effectiveMode(a); }

/** The look drawn: a scheme with a shape of its own puts its look on; crt never outlives its scheme, and the retro look
 *  left by the old ready-made theme gives way to any other scheme. */
export function lookOf(a: Appearance): NonNullable<Appearance['look']> {
  const shape = a.scheme ? SCHEMES.find(s => s.id === a.scheme)?.shape : undefined;
  if (shape) return shape;
  const look = a.look ?? 'default';
  return look === 'crt' || (a.scheme && look === 'retro') ? 'default' : look;
}

/** Apply the appearance to the document: attributes and CSS
 *  variables. */
export function apply(a: Appearance) {
  const root = document.documentElement;
  i18n.set(a.language ?? 'auto');
  const mode = effectiveMode(a);
  const look = lookOf(a);
  const scheme = a.scheme && SCHEMES.some(s => s.id === a.scheme) ? a.scheme : null;
  // the umbrel look is a dark material by nature (it always was, in either mode): under a scheme it takes the scheme's dark
  // palette whatever the mode
  const drawn = look === 'umbrel' && scheme ? 'dark' : mode;
  root.dataset.theme = drawn;
  root.dataset.density = a.density;
  root.dataset.radius = a.radius;
  root.dataset.contrast = a.contrast;
  root.dataset.motion = a.reduceMotion ? 'reduce' : 'normal';
  root.dataset.glass = a.transparency ? 'on' : 'off';
  root.dataset.icons = a.iconSize;
  root.dataset.surface = a.surface ?? 'flat';
  root.dataset.look = look;
  // a scheme brings its own accent (schemes.css, with the owner's choice among the four of "Agents"); without one the
  // Desktop's own accent is set here as before
  if (scheme) {
    root.dataset.scheme = scheme; root.dataset.accent = a.schemeAccent ?? 'scheme';
    for (const p of ['--accent', '--on-accent', '--accent-rgb']) root.style.removeProperty(p);
  } else {
    delete root.dataset.scheme; delete root.dataset.accent;
    root.style.setProperty('--accent', a.accent);
    root.style.setProperty('--on-accent', onAccent(a.accent));
    const [r, g, b] = hexToRgb(a.accent);
    root.style.setProperty('--accent-rgb', `${r} ${g} ${b}`);
  }
  root.style.setProperty('--scale', String(a.textScale));
  const neutral = a.font === 'system' || a.font === 'grotesk';
  root.style.setProperty('--font', look === 'retro' && neutral ? RETRO_FONT : look === 'crt' && neutral ? CRT_FONT : FONTS[a.font]);
  const preset = BACKGROUNDS.find(b => b.id === a.background) ?? BACKGROUNDS.find(b => b.id === DEFAULTS.background) ?? BACKGROUNDS[0];
  const bg: Layers = isPortrait() && preset.portrait ? preset.portrait : preset;
  const wall = a.background === 'custom' && a.backgroundUrl ? `url("${a.backgroundUrl.replace(/"/g, '')}") center / cover no-repeat fixed` : bg[mode];
  // "no wallpaper" under a scheme shows the scheme's own ground (the bare screen of Retro Terminal), not the page's
  root.style.setProperty('--wallpaper', scheme && wall === 'none' ? 'var(--bg)' : wall);
  root.style.setProperty('--wallpaper-blur', `${a.backgroundBlur}px`);
  root.style.setProperty('--wallpaper-top', a.background !== 'custom' && bg.top ? bg.top[mode] : 'none');
  // the retro look of the old ready-made theme has one palette for both modes: native controls and scrollbars stay light
  // on its grey; under a scheme they follow the mode
  root.style.colorScheme = look === 'retro' && !scheme ? 'light' : drawn;
  const ground = scheme ? getComputedStyle(root).getPropertyValue('--s-bg-0').trim() : '';
  document.querySelector('meta[name=theme-color]')?.setAttribute('content', ground || (look === 'retro' ? '#c0c0c0' : a.surface === 'oled' || look === 'umbrel' ? '#000000' : mode === 'dark' ? '#121416' : '#f4f6f7'));
}

/** A scheme put on ("Colour schemes"): its own accent; a scheme with a shape of its own puts its look and wallpaper on
 *  and remembers the owner's, which come back when another scheme is chosen. */
function withScheme(a: Appearance, id: SchemeId): Appearance {
  const shape = SCHEMES.find(s => s.id === id)?.shape;
  const shaped = (l?: string) => l === 'retro' || l === 'crt';
  const next: Appearance = { ...a, scheme: id, schemeAccent: 'scheme' };
  if (shape) {
    if (!shaped(a.look)) next.before = { look: a.look === 'umbrel' ? 'umbrel' : 'default', background: a.background, backgroundBlur: a.backgroundBlur };
    next.look = shape; next.background = shape === 'retro' ? 'retro-teal' : 'none'; next.backgroundBlur = 0;
  } else if (shaped(a.look)) {
    // the wallpaper of the shape itself (teal, the bare screen) goes with it when nothing older is remembered
    const own = a.background === 'retro-teal' || a.background === 'none';
    next.look = a.before?.look ?? 'default';
    next.background = a.before?.background ?? (own ? DEFAULTS.background : a.background);
    next.backgroundBlur = a.before?.backgroundBlur ?? a.backgroundBlur;
    delete next.before;
  }
  return next;
}
/** The time of a new choice: later than any the record or this Desktop knows, even with a clock that stands or went back —
 *  a choice made again is still a new choice. */
const later = (...known: (number | undefined)[]) => Math.max(Date.now(), ...known.map(t => (t ?? 0) + 1));
/** The owner picks a scheme here: it goes on and, while the two modes are linked, becomes the shared choice. */
export function pickScheme(a: Appearance, id: SchemeId): Appearance {
  const next = withScheme(a, id);
  return a.ownScheme ? next : { ...next, shared: { ...cleanLink(a.shared), scheme: id, schemeAt: later(a.shared?.schemeAt, readLink().schemeAt) } };
}
/** The owner picks a mode here (Settings, the theme button of the taskbar and of the phone): shared like a scheme. */
export function pickMode(a: Appearance, mode: ThemeMode): Appearance {
  return a.ownScheme ? { ...a, mode } : { ...a, mode, shared: { ...cleanLink(a.shared), mode, modeAt: later(a.shared?.modeAt, readLink().modeAt) } };
}
/** A ready-made theme: the Desktop's own palette and nothing shared — "Agents" stay as they are. A ready-made theme that is a
 *  scheme (Retro 95) is a pick of that scheme with the rest of its set, its mode shared like a pick of the mode. */
export function pickTheme(a: Appearance, t: (typeof THEMES)[number]): Appearance {
  const { scheme, mode, ...set } = t.set;
  if (!scheme) {
    const next: Appearance = { ...a, ...t.set };
    delete next.scheme; delete next.schemeAccent; delete next.before;
    return next;
  }
  const next = { ...pickScheme(a, scheme), ...set };
  return mode ? pickMode(next, mode) : next;
}
/** "Reset the appearance": the Desktop's defaults; the shared choice and the link stay, so nothing comes back from the
 *  record and "Agents" do not change. */
export function resetAppearance(a: Appearance): Appearance {
  return { ...DEFAULTS, ...(a.shared ? { shared: a.shared } : {}), ...(a.ownScheme ? { ownScheme: true } : {}) };
}

export function readLink(): LinkRecord {
  try { return cleanLink(JSON.parse(localStorage.getItem(LINK_KEY) ?? 'null')); } catch { return {}; }
}
/** The Desktop and the shared record brought together: field by field the later choice wins. A later record is applied here
 *  as a pick; a later choice of this Desktop (made on another device, come from the core) is written into the record, for
 *  "Agents" of this device. `relink` — the link has just been switched back on: the shared choice is applied even where
 *  its time did not change. Returns the new appearance, or null when it stays as it is. */
export function syncLink(a: Appearance, relink = false): Appearance | null {
  if (a.ownScheme) return null;
  const record = readLink();
  const mine = cleanLink(a.shared);
  const merged = mergeLink(mine, record);
  if (!sameLink(merged, record)) { try { localStorage.setItem(LINK_KEY, JSON.stringify(merged)); } catch {} }
  let next = a;
  if (merged.scheme && (merged.schemeAt !== mine.schemeAt || (relink && a.scheme !== merged.scheme))) next = withScheme(next, merged.scheme);
  if (merged.mode && (merged.modeAt !== mine.modeAt || (relink && a.mode !== merged.mode))) next = { ...next, mode: merged.mode };
  if (!sameLink(merged, mine)) next = { ...next, shared: merged };
  return next === a ? null : next;
}

/** Wallpaper color for the accent (the umbrel look): Umbrel scenes have a brand, the other
 *  backgrounds do not. */
export function backgroundBrand(id: string): string | undefined { return BACKGROUNDS.find(b => b.id === id)?.brand; }

/** Watch the system theme (the system mode) and screen rotation (portrait wallpaper
 *  layers). */
export function watchSystem(get: () => Appearance) {
  const mq = matchMedia('(prefers-color-scheme: light)');
  const h = () => { if (get().mode === 'system') apply(get()); };
  mq.addEventListener('change', h);
  const or = matchMedia(PORTRAIT);
  const ho = () => apply(get());
  or.addEventListener('change', ho);
  return () => { mq.removeEventListener('change', h); or.removeEventListener('change', ho); };
}

/** Ready-made themes: a set of settings over the current appearance. After choosing, everything below can be tweaked further. label and
 *  hint are dictionary keys. */
export const THEMES: { id: string; label: string; hint: string; set: Partial<Appearance> }[] = [
  { id: 'monolith', label: 'theme.t.monolith', hint: 'theme.t.monolith.hint', set: { look: 'default', mode: 'dark', accent: '#5B8CFF', background: 'monolith', backgroundBlur: 12, surface: 'glass', transparency: true, radius: 'round', contrast: 'normal' , font: 'grotesk' } },
  // like umbrelOS 2: a dark material over a landscape, the accent from the wallpaper, Inter, a dock and an app grid
  // instead of the taskbar
  { id: 'umbrel', label: 'theme.t.umbrel', hint: 'theme.t.umbrel.hint', set: { look: 'umbrel', mode: 'dark', accent: '#F2690D', background: 'umbrel-sunset', backgroundBlur: 0, surface: 'glass', transparency: true, radius: 'round', contrast: 'normal', font: 'grotesk' } },
  { id: 'glass-dark', label: 'theme.t.glassDark', hint: 'theme.t.glassDark.hint', set: { look: 'default', mode: 'dark', accent: '#7C6CF6', background: 'monolith-quiet', backgroundBlur: 8, surface: 'glass', transparency: true, radius: 'round', contrast: 'normal' , font: 'grotesk' } },
  { id: 'glass-light', label: 'theme.t.glassLight', hint: 'theme.t.glassLight.hint', set: { look: 'default', mode: 'light', accent: '#4F8EF7', background: 'monolith', backgroundBlur: 10, surface: 'glass', transparency: true, radius: 'round', contrast: 'normal' , font: 'grotesk' } },
  { id: 'classic', label: 'theme.t.classic', hint: 'theme.t.classic.hint', set: { look: 'default', mode: 'dark', accent: '#5BBFCB', background: 'nebula', backgroundBlur: 0, surface: 'flat', transparency: true, radius: 'normal', contrast: 'normal' } },
  { id: 'oled', label: 'theme.t.oled', hint: 'theme.t.oled.hint', set: { look: 'default', mode: 'dark', accent: '#A2B4FF', background: 'black', backgroundBlur: 0, surface: 'oled', transparency: false, radius: 'normal', contrast: 'normal' } },
  { id: 'contrast-dark', label: 'theme.t.contrastDark', hint: 'theme.t.contrastDark.hint', set: { look: 'default', mode: 'dark', accent: '#F2C94C', background: 'black', backgroundBlur: 0, surface: 'flat', transparency: false, radius: 'sharp', contrast: 'high', textScale: 1.1 } },
  { id: 'contrast-light', label: 'theme.t.contrastLight', hint: 'theme.t.contrastLight.hint', set: { look: 'default', mode: 'light', accent: '#1F3FB5', background: 'black', backgroundBlur: 0, surface: 'flat', transparency: false, radius: 'sharp', contrast: 'high', textScale: 1.1 } },
  // for fun: a mid-90s desktop — grey panels with hard bevels, a navy title bar, a teal desktop, the usual taskbar. It is
  // the scheme "Retro 95" shared with "Agents", in its light mode
  { id: 'retro', label: 'theme.t.retro', hint: 'theme.t.retro.hint', set: { look: 'retro', mode: 'light', accent: '#000080', background: 'retro-teal', backgroundBlur: 0, surface: 'flat', transparency: false, radius: 'sharp', contrast: 'normal', scheme: 'retro' } },
];
/** The card of a ready-made theme is lit while every field of its set holds. A theme of the Desktop's own palette is not lit
 *  under a scheme; Retro 95 is lit with its scheme and, as before, on the retro look left by the old theme. */
export function themeMatches(a: Appearance, t: (typeof THEMES)[number]) {
  const { scheme, ...set } = t.set;
  return (scheme ? !a.scheme || a.scheme === scheme : !a.scheme) && Object.entries(set).every(([k, v]) => (a as unknown as Record<string, unknown>)[k] === v);
}
