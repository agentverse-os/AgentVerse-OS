// Popup menu: one per app, opens at an anchor, closes on an outside click, Esc or picking an item. `header` — a group
// heading, `sub` — a subheading inside a group (the provider in the model menu); `search` — a search field at the top: items
// are filtered by label and hint, headings stay if there are matches under them.
import { safeInsets } from './safeArea';
import { fold, afterFold } from './fold.svelte';
/** `keep` — the menu stays open after the item: its `on` puts the menu's items anew (the panels beside a bot's conversation, ticked one
 *  after another); `warn` — its hint is a warning (rights nobody checks) */
export type MenuItem = { label?: string; icon?: string; on?: () => void; checked?: boolean; danger?: boolean; header?: boolean; sub?: boolean; sep?: boolean; hint?: string; warn?: boolean; avatar?: string; /** the avatar of a bot */ face?: string; disabled?: boolean; keep?: boolean };
export type MenuOpts = { search?: boolean; placeholder?: string };
class Menu {
  items = $state<MenuItem[]>([]);
  x = $state(0); y = $state(0);
  /** how wide and how high a menu may be on the page or the half of its button (a fold); 0 — as the styles say */
  maxW = $state(0); maxH = $state(0);
  open = $state(false);
  search = $state(false);
  placeholder = $state('');
  query = $state('');
  label = $state('');
  anchor: HTMLElement | null = null;
  private showSeq = 0;
  private again = false;
  show(anchor: HTMLElement, items: MenuItem[], opts: MenuOpts = {}) {
    const seq = ++this.showSeq;
    const r = anchor.getBoundingClientRect();
    this.anchor = anchor;
    this.label = anchor.getAttribute('aria-label') || anchor.getAttribute('title') || anchor.textContent?.trim() || items.find(it => it.header)?.label || '';
    this.items = items; this.x = r.left; this.y = r.bottom + 6; this.maxW = 0; this.maxH = 0; this.open = true;
    this.search = !!opts.search; this.placeholder = opts.placeholder ?? ''; this.query = '';
    // after rendering — adjust the position so the menu does not go off
    // screen, nor under a notch or the home bar
    requestAnimationFrame(() => {
      if (!this.open || seq !== this.showSeq) return;
      const el = this.place(r); if (!el) return;
      const first = el.querySelector<HTMLElement>(this.search ? 'input.ms' : '.mi:not(:disabled)');
      (first ?? el).focus({ preventScroll: true });
    });
  }
  /** The screen changed under an open menu (App.svelte, fold.svelte.ts `afterFold`): the keyboard came up — a menu with a search puts the
   *  focus there, and under a finger the keyboard covers the lower half of a tabletop, the menu's half — or went down, the screen folded or
   *  unfolded: the menu is put at its button again once the app has laid itself out anew. */
  relayout() {
    if (!this.open || this.again) return; this.again = true;
    requestAnimationFrame(() => requestAnimationFrame(() => { this.again = false; this.place(); }));
  }
  /** Puts the open menu at its anchor, inside what is seen. `was` — where the anchor was when the menu opened (it is placed there if the
   *  anchor is gone meanwhile, as before); put again after a change of the screen, a menu whose button is gone from it is shut. */
  place(was?: DOMRect): HTMLElement | null {
    const el = document.querySelector('.menu') as HTMLElement | null; const anchor = this.anchor;
    if (!this.open || !el) return null;
    const shown = !!anchor?.isConnected && anchor.getClientRects().length > 0;
    if (!shown && !was) { this.close(); return null; }
    const r = shown ? anchor!.getBoundingClientRect() : was!;
    {
      // measured where nothing squeezes it: at its anchor a menu near the right edge is as narrow as the room left of the
      // edge (its min-width), under a finger its items wrap to that, and once moved in it grew past the edge again — into
      // the right inset of a phone on its side, off a tablet's screen
      el.style.left = '0px'; el.style.maxWidth = ''; el.style.maxHeight = '';
      const s = safeInsets();
      // the bottom of what is seen, not of the window: the keyboard of iOS covers the window's bottom without making it lower (the
      // visual viewport is lower; App.svelte) — a menu opened down to the window's bottom went under it, and the model menu's search
      // field with it
      const vv = window.visualViewport; const seen = vv ? Math.min(innerHeight, vv.offsetTop + vv.height) : innerHeight;
      let lo = 8 + s.left, hi = innerWidth - s.right - 8, top = 8 + s.top, bottom = seen - s.bottom;
      // a fold: a menu opens on the page of its button (book) and on the half of its button (tabletop), never across the fold — as narrow
      // or as low as that page or half is. With the keyboard up (`data-kbd`) the halves of a tabletop give way (app.css): what is seen is
      // the menu's room, as on a low screen
      const halves = fold.span === 'tabletop' && !document.documentElement.hasAttribute('data-kbd');
      if (fold.span === 'book') { if (r.left + r.width / 2 < fold.at + fold.size / 2) hi = fold.at - 8; else lo = fold.at + fold.size + 8; el.style.maxWidth = `${Math.max(160, hi - lo)}px`; }
      if (halves) { if (r.top + r.height / 2 < fold.at + fold.size / 2) bottom = Math.min(bottom, fold.at - 6); else top = Math.max(top, fold.at + fold.size + 8); }
      if (fold.span === 'tabletop') el.style.maxHeight = `${Math.max(120, bottom - top - 6)}px`;
      const w = el.offsetWidth, h = el.offsetHeight;
      this.x = Math.max(lo, Math.min(r.left, hi - w));
      this.y = r.bottom + 6 + h > bottom ? Math.max(top, r.top - h - 6) : r.bottom + 6;
      this.maxW = fold.span === 'book' ? Math.max(160, hi - lo) : 0; this.maxH = fold.span === 'tabletop' ? Math.max(120, bottom - top - 6) : 0;
      el.style.left = `${this.x}px`;
    }
    return el;
  }
  close(restoreFocus = false) {
    this.open = false; ++this.showSeq;
    if (restoreFocus && this.anchor?.isConnected) this.anchor.focus({ preventScroll: true });
  }
  /** Items with the search applied: a match by label or hint; headings and subheadings — only above matches. */
  get visible(): MenuItem[] {
    // the query words are searched separately, "-" and "_" equal a dot: "opus 4.6" finds both "claude-opus-4-6" and "Claude
    // 4.6 Opus"
    const norm = (x: string) => x.toLowerCase().replace(/[-_]/g, '.');
    const words = norm(this.query.trim()).split(/\s+/).filter(Boolean);
    if (!this.search || !words.length) return this.items;
    const out: MenuItem[] = []; let head: MenuItem | null = null; let sub: MenuItem | null = null;
    for (const it of this.items) {
      if (it.header) { head = it; sub = null; continue; }
      if (it.sub) { sub = it; continue; }
      if (it.sep) continue;
      const hay = norm(`${it.label ?? ''} ${it.hint ?? ''}`);
      if (!words.every(w => hay.includes(w))) continue;
      if (head) { out.push(head); head = null; }
      if (sub) { out.push(sub); sub = null; }
      out.push(it);
    }
    return out;
  }
}
export const menu = new Menu();
// the screen folded or unfolded under an open menu: it goes to the page or the half of its button
afterFold(() => menu.relayout());
