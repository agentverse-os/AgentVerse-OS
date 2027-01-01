// Appearance of the whole web app; stored in the browser. The colour scheme and the mode are one choice with the Desktop of
// the same address: the record LINK_KEY below.
import { SCHEMES, UI_FONTS, CODE_FONTS, TEXT_TONES, deriveTextColors, type ColorScheme, type UiFont, type CodeFont, type TextTone, type TextWeight } from './appearance';
import { lang, type LangSetting } from './lang.svelte';
import { MOTIONS, EVERY, lifeSettings, type Motion } from './avatarLife';

export type ThemePref = 'dark' | 'light' | 'system';
export type Accent = 'scheme' | 'blue' | 'violet' | 'green' | 'orange';
export type Density = 'normal' | 'compact';
type AppearanceValues = {
  theme: ThemePref; scheme: ColorScheme; accent: Accent; density: Density;
  uiFont: UiFont; codeFont: CodeFont;
  textTone: TextTone; textDark: string; textLight: string; textWeight: TextWeight;
  /** the bots' avatars (avatarLife.ts): whether they move by themselves — as the system says, always, never — and once in how
   *  many seconds (3–10) */
  avatarMotion: Motion; avatarEvery: number;
};
type PreferenceKey = keyof AppearanceValues;
const DEFAULTS: AppearanceValues = {
  theme: 'dark', scheme: 'classic', accent: 'scheme', density: 'normal', uiFont: 'inter', codeFont: 'jetbrains',
  textTone: 'soft', textDark: '#c6ceda', textLight: '#243044', textWeight: 'normal',
  avatarMotion: 'system', avatarEvery: EVERY.start,
};
const OPTIONS: { [K in Exclude<PreferenceKey, 'textDark' | 'textLight' | 'avatarEvery'>]: readonly AppearanceValues[K][] } = {
  theme: ['dark', 'light', 'system'], scheme: SCHEMES.map(s => s.id),
  accent: ['scheme', 'blue', 'violet', 'green', 'orange'], density: ['normal', 'compact'],
  uiFont: UI_FONTS.map(f => f.id), codeFont: CODE_FONTS.map(f => f.id),
  textTone: TEXT_TONES.map(tone => tone.id), textWeight: ['normal', 'medium'],
  avatarMotion: MOTIONS,
};
const keys = Object.keys(DEFAULTS) as PreferenceKey[];
const ls = (key: string) => { try { return localStorage.getItem(key); } catch { return null; } };
function valid<K extends PreferenceKey>(key: K, value: unknown): AppearanceValues[K] {
  if (key === 'textDark' || key === 'textLight') {
    return (typeof value === 'string' && /^#[\da-f]{6}$/i.test(value.trim()) ? value.trim().toLowerCase() : DEFAULTS[key]) as AppearanceValues[K];
  }
  if (key === 'avatarEvery') {
    // whole seconds: a number out of the range is the nearest end of it (2 → 3, 50 → 10), what is no number at all the first value
    const v = typeof value === 'number' ? value : typeof value === 'string' && value.trim() ? Number(value) : NaN;
    return (Number.isNaN(v) ? DEFAULTS.avatarEvery : Math.min(EVERY.max, Math.max(EVERY.min, Math.round(v)))) as AppearanceValues[K];
  }
  return OPTIONS[key as keyof typeof OPTIONS].some(option => option === value) ? value as AppearanceValues[K] : DEFAULTS[key];
}
function load(): AppearanceValues {
  return Object.fromEntries(keys.map(key => [key, valid(key, ls('agents.' + key))])) as AppearanceValues;
}
function save(values: Partial<AppearanceValues>) {
  try { for (const [key, value] of Object.entries(values)) localStorage.setItem('agents.' + key, String(value)); } catch {}
}
const initial = load();

// The record both modes of the app share — the Desktop at "/" and "Agents" at "/agents/" live on one address, so one
// localStorage (desktop/src/lib/schemes.ts keeps the same lines): the last scheme and the last mode chosen in either of
// them, each with the time it was chosen. Here it is written whenever the owner changes the scheme or the mode, and read at
// the start and on a `storage` event: its scheme and mode win over the own keys and are applied by `set`, with the rules
// of a scheme, but not written back (two tabs would toss it to each other for ever). On the separate address of "Agents"
// there is no Desktop: the record lives in that address's own storage and says what the own keys say.
const LINK_KEY = 'cloudos.scheme.v1';
type Link = { scheme?: ColorScheme; schemeAt?: number; mode?: ThemePref; modeAt?: number };
function readLink(raw: string | null = ls(LINK_KEY)): Link {
  let r: Record<string, unknown> = {};
  try { const v = JSON.parse(raw ?? 'null'); if (v && typeof v === 'object') r = v; } catch {}
  const at = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : 0);
  const out: Link = {};
  if (OPTIONS.scheme.some(s => s === r.scheme) && at(r.schemeAt)) { out.scheme = r.scheme as ColorScheme; out.schemeAt = at(r.schemeAt); }
  if (OPTIONS.theme.some(t => t === r.mode) && at(r.modeAt)) { out.mode = r.mode as ThemePref; out.modeAt = at(r.modeAt); }
  return out;
}
function shareLink(part: { scheme?: ColorScheme; mode?: ThemePref }) {
  const r = readLink(), now = Date.now();
  // a later time than the one there even with a clock that stands or went back: a choice made again is still a new choice
  if (part.scheme) { r.scheme = part.scheme; r.schemeAt = Math.max(now, (r.schemeAt ?? 0) + 1); }
  if (part.mode) { r.mode = part.mode; r.modeAt = Math.max(now, (r.modeAt ?? 0) + 1); }
  try { localStorage.setItem(LINK_KEY, JSON.stringify(r)); } catch {}
}
const sysDark = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null;
const sysCalm = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;

// Include tinted message/selection surfaces as well as the five base surfaces.
function textBackgrounds(css: CSSStyleDeclaration, mode: 'dark' | 'light'): string[] {
  const fallback = mode === 'dark' ? '#1a1f2b' : '#ffffff';
  const base = [0, 1, 2, 3, 4].map(index => {
    const value = css.getPropertyValue('--bg-' + index).trim();
    return /^#[\da-f]{6}$/i.test(value) ? value : fallback;
  });
  const overlay = css.getPropertyValue('--accent-soft').trim().match(/^rgba?\(([^)]+)\)$/);
  if (!overlay) return base;
  const values = overlay[1].replace(/[,/]/g, ' ').trim().split(/\s+/).map(Number);
  if (values.length !== 4 || values.some(value => !Number.isFinite(value))) return base;
  const alpha = Math.max(0, Math.min(1, values[3]));
  return [...base, ...base.map(background => '#' + [1, 3, 5].map((position, index) => {
    const channel = Number.parseInt(background.slice(position, position + 2), 16);
    return Math.round(channel * (1 - alpha) + Math.max(0, Math.min(255, values[index])) * alpha).toString(16).padStart(2, '0');
  }).join(''))];
}

class Prefs {
  theme = $state<ThemePref>(initial.theme);
  scheme = $state<ColorScheme>(initial.scheme);
  accent = $state<Accent>(initial.accent);
  density = $state<Density>(initial.density);
  uiFont = $state<UiFont>(initial.uiFont);
  codeFont = $state<CodeFont>(initial.codeFont);
  textTone = $state<TextTone>(initial.textTone);
  textDark = $state(initial.textDark);
  textLight = $state(initial.textLight);
  textWeight = $state<TextWeight>(initial.textWeight);
  avatarMotion = $state<Motion>(initial.avatarMotion);
  avatarEvery = $state(initial.avatarEvery);
  /** The system asks for less motion, as it does now (the card of the moves says why the avatars stand) */
  systemCalm = $state(sysCalm?.matches ?? false);
  /** A trick the owner asks for — a pick in a bot's form, "Show the move" — is shown: not while the system asks for less motion and the
   *  owner did not say "always" (avatarLife.ts `reduced`, `showTrick`); the form shows no button of a trick then */
  get tricksShown(): boolean { return this.avatarMotion === 'always' || !this.systemCalm; }
  private textColors = $state({ primary: DEFAULTS.textDark, secondary: DEFAULTS.textDark, muted: DEFAULTS.textDark, contrast: 4.5, adjusted: false });
  private systemDark = $state(sysDark?.matches ?? false);
  get lang(): LangSetting { return lang.setting; }
  setLang(value: LangSetting) { lang.set(value); }
  get effective(): 'dark' | 'light' { return this.theme === 'system' ? (this.systemDark ? 'dark' : 'light') : this.theme; }
  get appliedTextColor() { return this.textColors.primary; }
  get textContrast() { return this.textColors.contrast; }
  get textAdjusted() { return this.textColors.adjusted; }
  apply() {
    const root = document.documentElement;
    root.dataset.theme = this.effective; root.style.colorScheme = this.effective;
    root.dataset.scheme = this.scheme; root.dataset.accent = this.accent; root.dataset.density = this.density;
    root.dataset.uiFont = this.uiFont; root.dataset.codeFont = this.codeFont;
    root.dataset.textTone = this.textTone; root.dataset.textWeight = this.textWeight;
    // the moves of the avatars: `data-motion="always"` lifts the rule of the styles for a system that asks for less motion
    // (BotAvatar.svelte), and avatarLife.ts plans the moves by the mode and the pace
    root.dataset.motion = this.avatarMotion; lifeSettings(this.avatarMotion, this.avatarEvery);
    for (const token of ['--fg-1', '--fg-2', '--fg-3']) root.style.removeProperty(token);
    const css = getComputedStyle(root);
    const tone = TEXT_TONES.find(tone => tone.id === this.textTone) ?? TEXT_TONES[0];
    const requested = this.textTone === 'custom' ? (this.effective === 'dark' ? this.textDark : this.textLight)
      : this.textTone === 'scheme' ? css.getPropertyValue('--fg-1').trim() : tone[this.effective];
    this.textColors = deriveTextColors(requested, textBackgrounds(css, this.effective), this.effective);
    root.style.setProperty('--fg-1', this.textColors.primary);
    root.style.setProperty('--fg-2', this.textColors.secondary);
    root.style.setProperty('--fg-3', this.textColors.muted);
    root.style.setProperty('--text-weight', this.textWeight === 'medium' ? '500' : '400');
    root.style.setProperty('--strong-weight', this.textWeight === 'medium' ? '700' : '600');
    const background = css.getPropertyValue('--bg-0').trim();
    if (background) document.querySelector('meta[name="theme-color"]')?.setAttribute('content', background);
  }
  /** `share` — false when the value comes from the shared record itself. */
  set<K extends PreferenceKey>(key: K, value: AppearanceValues[K], share = true) {
    const next: Partial<AppearanceValues> = { [key]: valid(key, value) };
    // Choosing a color preset applies its accent; the mode and fonts stay as chosen.
    if (key === 'scheme') {
      next.accent = 'scheme';
      // A scheme drawn around its own text colour (the phosphor of Retro Terminal) selects the tone "from scheme" as well;
      // leaving it while that tone is still selected returns the default tone, so the other schemes look as they did.
      const to = SCHEMES.find(s => s.id === next.scheme), from = SCHEMES.find(s => s.id === this.scheme);
      if (to?.ownText) next.textTone = 'scheme';
      else if (from?.ownText && this.textTone === 'scheme') next.textTone = DEFAULTS.textTone;
    }
    Object.assign(this, next); save(next); this.apply();
    if (share && key === 'scheme') shareLink({ scheme: next.scheme });
    if (share && key === 'theme') shareLink({ mode: next.theme });
  }
  // a reset is a choice too (Classic, dark): the record wins over the own keys, so it has to say so, or the next start would
  // bring the old scheme back
  resetAppearance() { Object.assign(this, DEFAULTS); save(DEFAULTS); this.apply(); shareLink({ scheme: DEFAULTS.scheme, mode: DEFAULTS.theme }); }
  reload() { Object.assign(this, load()); this.adoptLink(readLink()); this.apply(); }
  /** Take the shared choice through the same rules as a pick here. `picked` — the scheme has just been chosen (again) in the
   *  other mode: even the scheme already shown is applied as a pick, so its accent comes back as it would here. */
  adoptLink(link: Link, picked = false) {
    if (link.scheme && (link.scheme !== this.scheme || picked)) this.set('scheme', link.scheme, false);
    if (link.mode && link.mode !== this.theme) this.set('theme', link.mode, false);
  }
  systemChanged(dark: boolean) { this.systemDark = dark; if (this.theme === 'system') this.apply(); }
  toggleTheme() { this.set('theme', this.effective === 'dark' ? 'light' : 'dark'); }
}
export const prefs = new Prefs();
// the moves of the avatars know the owner's settings before the first avatar appears
lifeSettings(prefs.avatarMotion, prefs.avatarEvery);
// a choice made in the other mode while this one was closed
if (typeof window !== 'undefined') prefs.adoptLink(readLink());
sysDark?.addEventListener('change', event => prefs.systemChanged(event.matches));
sysCalm?.addEventListener('change', event => { prefs.systemCalm = event.matches; });
if (typeof window !== 'undefined') window.addEventListener('storage', event => {
  if (event.key === LINK_KEY) {
    const was = readLink(event.oldValue), now = readLink(event.newValue);
    prefs.adoptLink(now, !!now.schemeAt && now.schemeAt !== was.schemeAt);
  } else if (event.key === null || keys.some(key => event.key === 'agents.' + key)) prefs.reload();
});
