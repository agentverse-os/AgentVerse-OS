// Desktop widgets: the layer between the wallpaper and the windows. A catalog of types, instances with a
// layout per device class, storage in the core (kv desktop.settings.widgets) and localStorage. On the phone —
// a column without dragging.
import { api } from './api';
import { deviceClass, wm } from './windows.svelte';
import { forgetting } from './ownerData';

export type WidgetType = 'monitor' | 'news' | 'clock' | 'projects' | 'health' | 'events' | 'notes' | 'apps' | 'weather';
export interface WidgetInst { id: string; type: WidgetType; x: number; y: number; w: number; h: number; config: Record<string, any> }

/** title and description are dictionary keys (i18n/messages/widgets.ts): show via t(...). */
export const WIDGETS: Record<WidgetType, { title: string; icon: string; w: number; h: number; description: string; defaults: Record<string, any> }> = {
  monitor: { title: 'widgets.monitor.title', icon: '📈', w: 420, h: 400, description: 'widgets.monitor.desc', defaults: { show: 'all' } },
  news: { title: 'widgets.news.title', icon: '📰', w: 420, h: 380, description: 'widgets.news.desc', defaults: { interval: 15, images: true, compact: false, preset: 'ai', count: 10, feeds: [] as string[], lang: 'both' } },
  clock: { title: 'widgets.clock.title', icon: '🕒', w: 260, h: 140, description: 'widgets.clock.desc', defaults: { tz: '', seconds: false } },
  projects: { title: 'widgets.projects.title', icon: '🧩', w: 340, h: 220, description: 'widgets.projects.desc', defaults: {} },
  health: { title: 'widgets.health.title', icon: '🩺', w: 300, h: 160, description: 'widgets.health.desc', defaults: {} },
  events: { title: 'widgets.events.title', icon: '🗒', w: 420, h: 240, description: 'widgets.events.desc', defaults: { count: 12 } },
  notes: { title: 'widgets.notes.title', icon: '📝', w: 300, h: 220, description: 'widgets.notes.desc', defaults: { text: '' } },
  apps: { title: 'widgets.apps.title', icon: '🚀', w: 320, h: 160, description: 'widgets.apps.desc', defaults: {} },
  weather: { title: 'widgets.weather.title', icon: '🌤', w: 300, h: 220, description: 'widgets.weather.desc', defaults: { city: '', lat: 0, lon: 0 } },
};

/** label is a dictionary key. */
export const NEWS_PRESETS: Record<string, { label: string; feeds: { url: string; lang: 'en' | 'ru' }[] }> = {
  ai: { label: 'widgets.news.preset.ai', feeds: [
    { url: 'https://hnrss.org/newest?q=AI+OR+LLM+OR+GPT+OR+Claude&points=50', lang: 'en' },
    { url: 'https://www.theverge.com/rss/ai-artificial-intelligence/index.xml', lang: 'en' },
    { url: 'https://feeds.arstechnica.com/arstechnica/technology-lab', lang: 'en' },
    { url: 'https://techcrunch.com/category/artificial-intelligence/feed/', lang: 'en' },
    { url: 'https://www.technologyreview.com/topic/artificial-intelligence/feed', lang: 'en' },
    { url: 'https://habr.com/ru/rss/hubs/artificial_intelligence/articles/?fl=ru', lang: 'ru' },
    { url: 'https://habr.com/ru/rss/hubs/machine_learning/articles/?fl=ru', lang: 'ru' },
  ] },
  hitech: { label: 'widgets.news.preset.hitech', feeds: [
    { url: 'https://hnrss.org/frontpage', lang: 'en' },
    { url: 'https://www.theverge.com/rss/index.xml', lang: 'en' },
    { url: 'https://feeds.arstechnica.com/arstechnica/index', lang: 'en' },
    { url: 'https://www.wired.com/feed/rss', lang: 'en' },
    { url: 'https://habr.com/ru/rss/news/?fl=ru', lang: 'ru' },
    { url: 'https://3dnews.ru/news/rss/', lang: 'ru' },
  ] },
  custom: { label: 'widgets.news.preset.custom', feeds: [] },
};

const KEY = () => `cloudos.widgets.${deviceClass()}`;

class WidgetStore {
  items = $state<WidgetInst[]>([]);
  /** Dragging or resizing is in progress: the umbrel-look grid does not recompute the margins for widgets until the gesture ends. */
  dragging = $state(false);
  picker = $state(false);
  private timer: ReturnType<typeof setTimeout> | undefined;
  private loaded = false;
  /** The layout as drawn (id → rectangle): the saved one fitted into the current screen. The saved layout is not rewritten, so
   *  one made on a wide monitor comes back there intact. A widget that would stick out is moved inside; a column taller than
   *  the screen is compressed — first the gaps, then the heights (the content of a widget scrolls). */
  fitted = $derived.by(() => {
    const out = new Map<string, { x: number; y: number; w: number; h: number }>();
    const area = wm.workArea(), M = 12, MIN_H = 96;
    const rs = this.items.map(w => { const W = Math.min(w.w, area.w - M * 2); return { id: w.id, x: Math.max(M, Math.min(w.x, area.w - W - M)), y: Math.max(0, w.y), w: W, h: Math.min(w.h, area.h - M) }; });
    const cols: (typeof rs)[] = [];
    for (const r of [...rs].sort((a, b) => a.y - b.y)) { const c = cols.find(c => c.some(o => r.x < o.x + o.w && o.x < r.x + r.w)); if (c) c.push(r); else cols.push([r]); }
    for (const c of cols) {
      const bottom = Math.max(...c.map(r => r.y + r.h));
      if (bottom > area.h - 6) {
        let y = Math.min(c[0].y, M);
        const gaps = c.map((r, i) => i ? Math.min(10, Math.max(0, r.y - (c[i - 1].y + c[i - 1].h))) : 0);
        const room = area.h - 6 - y - gaps.reduce((a, b) => a + b, 0), need = c.reduce((a, r) => a + r.h, 0);
        const f = Math.min(1, room / need);
        c.forEach((r, i) => { y += gaps[i]; r.y = Math.round(y); r.h = Math.max(MIN_H, Math.floor(r.h * f)); y += r.h; });
      }
      for (const r of c) out.set(r.id, r);
    }
    return out;
  });

  constructor() {
    // an empty list counts as a "setting" only if the user explicitly removed all widgets (the cleared
    // marker)
    const cleared = () => { try { return localStorage.getItem(`${KEY()}.cleared`) === '1'; } catch { return false; } };
    try { const local = JSON.parse(localStorage.getItem(KEY()) ?? 'null') as WidgetInst[] | null; this.items = local && (local.length || cleared()) ? this.migrate(local) : this.defaults(); } catch { this.items = this.defaults(); }
    api.desktopSettings().then(s => { const r = s?.widgets?.[deviceClass()] as WidgetInst[] | undefined; if (r && (r.length || cleared())) { const before = JSON.stringify(r); this.items = this.migrate(r); this.loaded = true; if (JSON.stringify(this.items) !== before) this.persist(); } this.loaded = true; }).catch(() => { this.loaded = true; });
  }
  /** The monitor of the previous default size (420×300 — with scrolling at six datasets) grows to 400, and the widgets in
   *  the same
   * column are pushed down so they do not overlap each other; everything else (position, custom sizes) is left alone. */
  private migrate(items: WidgetInst[]): WidgetInst[] {
    let changed = false;
    for (const w of items) if (w.type === 'monitor' && w.w === 420 && w.h === 300) { w.h = 400; changed = true; }
    if (!changed) return items;
    const col = [...items].sort((a, b) => a.y - b.y);
    for (let i = 1; i < col.length; i++) {
      const w = col[i];
      for (let j = 0; j < i; j++) { const u = col[j]; if (w.x < u.x + u.w && u.x < w.x + w.w && w.y < u.y + u.h + 12) w.y = u.y + u.h + 12; }
    }
    return items;
  }
  defaults(): WidgetInst[] {
    const phone = deviceClass() === 'phone';
    return [
      // the column on the right from top to bottom: clock, the whole monitor (six datasets without scrolling), news down to
      // the taskbar at 900 px
      { id: 'w-clock', type: 'clock', x: innerWidth - 440, y: 24, w: 260, h: 140, config: { ...WIDGETS.clock.defaults } },
      { id: 'w-monitor', type: 'monitor', x: innerWidth - 440, y: 184, w: 420, h: 400, config: { ...WIDGETS.monitor.defaults } },
      ...(phone ? [] : [{ id: 'w-news', type: 'news' as WidgetType, x: innerWidth - 440, y: 604, w: 420, h: 200, config: { ...WIDGETS.news.defaults } }]),
    ];
  }
  private persist() {
    if (forgetting()) return;   // (the session ended: the page is leaving, ownerData.ts)
    const snap = $state.snapshot(this.items);
    try { localStorage.setItem(KEY(), JSON.stringify(snap)); } catch {}
    clearTimeout(this.timer);
    this.timer = setTimeout(async () => {
      try { const s = (await api.desktopSettings()) ?? {}; s.widgets = { ...(s.widgets ?? {}), [deviceClass()]: snap }; await api.putDesktopSettings(s); } catch {}
    }, 800);
  }
  add(type: WidgetType, config?: Record<string, any>) {
    try { localStorage.setItem(`${KEY()}.cleared`, '0'); } catch {}
    const meta = WIDGETS[type]; const n = this.items.length;
    this.items.push({ id: `w-${type}-${Date.now().toString(36)}`, type, x: Math.max(12, innerWidth - meta.w - 40 - (n % 3) * 30), y: 20 + (n % 5) * 40, w: meta.w, h: meta.h, config: { ...meta.defaults, ...(config ?? {}) } });
    this.picker = false; this.persist();
  }
  remove(id: string) { this.items = this.items.filter(w => w.id !== id); try { localStorage.setItem(`${KEY()}.cleared`, this.items.length ? '0' : '1'); } catch {} this.persist(); }
  update(id: string, patch: Partial<WidgetInst>) { const w = this.items.find(w => w.id === id); if (w) Object.assign(w, patch); this.persist(); }
  setConfig(id: string, patch: Record<string, any>) { const w = this.items.find(w => w.id === id); if (w) w.config = { ...w.config, ...patch }; this.persist(); }
  move(id: string, dx: number, dy: number) { const w = this.items.find(w => w.id === id); if (w) { w.x = Math.max(0, Math.min(innerWidth - 60, w.x + dx)); w.y = Math.max(0, Math.min(innerHeight - 120, w.y + dy)); } }
  resize(id: string, dw: number, dh: number) { const w = this.items.find(w => w.id === id); if (w) { w.w = Math.max(200, w.w + dw); w.h = Math.max(100, w.h + dh); } }
  save() { this.persist(); }
}
export const widgets = new WidgetStore();
