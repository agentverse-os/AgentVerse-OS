// A fold: a screen a fold or a hinge divides. "book" — two pages side by side (a Fold half-open, a Surface Duo on its two screens);
// "tabletop" — one half above the other (a Fold or a Flip half-open on its side, a Duo turned). Read by the media features
// `(horizontal-viewport-segments: 2)`, `(vertical-viewport-segments: 2)` and the lengths `env(viewport-segment-…)`. A page narrower than
// 300 px (book), a half lower than 240 px above the fold or 200 px under it (tabletop) is not a page: such a screen is laid out as one
// without a fold, and so is a screen flat open (the posture alone, `device-posture`, says nothing here). The one source the app asks: the
// root carries `data-span="book" | "tabletop"` for the CSS and the place of the fold in `--fold-x`, `--fold-w` (book: where the left page
// ends, how wide the hinge is) or `--fold-y`, `--fold-h` (tabletop); a script reads `fold`. index.html does the same before the first
// frame — keep the two in step.
export type Span = 'book' | 'tabletop' | null;
/** the least page: the width of a page of a book, the height of the upper and of the lower half of a tabletop */
export const BOOK_PAGE = 300, TABLE_UPPER = 240, TABLE_LOWER = 200;
/** what the screen is now: `at` — where the first page ends (x of a book, y of a tabletop), `size` — the band of the fold or the hinge */
export const fold = $state<{ span: Span; at: number; size: number }>({ span: null, at: 0, size: 0 });

const VARS = ['--fold-x', '--fold-w', '--fold-y', '--fold-h'];
const mm = (q: string) => { try { return matchMedia(q).matches; } catch { return false; } };
/** one invisible ruler turns an `env()` length into a number: the segments of a screen are known to CSS only */
function ruler(expr: string): number {
  const d = document.createElement('div');
  d.style.cssText = `position:fixed;visibility:hidden;pointer-events:none;left:0;top:0;height:0;width:${expr}`;
  document.documentElement.appendChild(d); const w = d.getBoundingClientRect().width; d.remove(); return w;
}

/** the root says what `fold` says: index.html said it first, before this module ran — the first reading writes it whatever it finds */
let said = false;
/** Reads the screen and says it on the root. `fullH` — the height of the window without an on-screen keyboard (viewport.svelte.ts): a
 *  keyboard over the lower half does not make the tabletop a screen without a fold. The root is written only when the fold changes: it is
 *  read on every change of the window (App.svelte), and every rule of a fold hangs on the root — a write there, even of the same, is a
 *  recalculation of the styles of the whole document. */
export function readFold(fullH?: number): Span {
  if (typeof document === 'undefined' || typeof matchMedia !== 'function') return null;
  const root = document.documentElement;
  const W = root.clientWidth || window.innerWidth, H = fullH || window.innerHeight;
  let span: Span = null, at = 0, size = 0;
  if (mm('(horizontal-viewport-segments: 2)')) {
    const right = ruler('env(viewport-segment-right 0 0, 0px)'), left = ruler('env(viewport-segment-left 1 0, 0px)');
    if (right > 0 && left >= right) { span = 'book'; at = right; size = left - right; }
  } else if (mm('(vertical-viewport-segments: 2)')) {
    const bottom = ruler('env(viewport-segment-bottom 0 0, 0px)'), top = ruler('env(viewport-segment-top 0 1, 0px)');
    if (bottom > 0 && top >= bottom) { span = 'tabletop'; at = bottom; size = top - bottom; }
  }
  if (span === 'book' && (at < BOOK_PAGE || W - at - size < BOOK_PAGE)) span = null;
  if (span === 'tabletop' && (at < TABLE_UPPER || H - at - size < TABLE_LOWER)) span = null;
  if (!span) { at = 0; size = 0; }
  const changed = fold.span !== span || fold.at !== at || fold.size !== size;
  if (!changed && said) return span;
  said = true;
  if (changed) for (const k of keepers) k.before();
  const px = (v: number) => `${Math.round(v)}px`;
  for (const v of VARS) root.style.removeProperty(v);
  if (span === 'book') { root.style.setProperty('--fold-x', px(at)); root.style.setProperty('--fold-w', px(size)); }
  if (span === 'tabletop') { root.style.setProperty('--fold-y', px(at)); root.style.setProperty('--fold-h', px(size)); }
  if (span) root.dataset.span = span; else delete root.dataset.span;
  if (changed) { fold.span = span; fold.at = at; fold.size = size; requestAnimationFrame(() => requestAnimationFrame(() => { for (const k of keepers) k.after(); })); }
  return span;
}

/** What a feed keeps when the screen folds or unfolds: the message at its top stays at its top — the feed does not anchor its scroll by
 *  itself (`overflow-anchor: none`, Chat.svelte), and a page of a book or a half of a tabletop is narrower or lower. */
type Keeper = { before: () => void; after: () => void };
const keepers = new Set<Keeper>();
/** `feed` — the element that scrolls; `attr` — the attribute that names a message in it; `follows` — the feed follows its end (it goes on
 *  doing so by itself). Returns the cleanup. */
export function keepPlace(feed: () => HTMLElement | null | undefined, attr: string, follows: () => boolean): () => void {
  let anchor: { id: string; off: number } | null = null;
  const k: Keeper = {
    before: () => {
      anchor = null; const el = feed(); if (!el || follows()) return;
      const top = el.getBoundingClientRect().top;
      const m = [...el.querySelectorAll<HTMLElement>(`[${attr}]`)].find((x) => x.getBoundingClientRect().bottom > top + 1);
      if (m) anchor = { id: m.getAttribute(attr) ?? '', off: m.getBoundingClientRect().top - top };
    },
    after: () => {
      const el = feed(); const a = anchor; anchor = null; if (!el || !a) return;
      const m = el.querySelector<HTMLElement>(`[${attr}="${CSS.escape(a.id)}"]`);
      if (m) el.scrollTop += m.getBoundingClientRect().top - el.getBoundingClientRect().top - a.off;
    },
  };
  keepers.add(k);
  return () => { keepers.delete(k); };
}

/** What else stays when the screen folds or unfolds: the focus and the selection of a field in a block that is drawn anew elsewhere — the
 *  agent's request goes from the feed over the composer on a tabletop and back (Chat.svelte `lowerAsks`), a new node each time, and its
 *  "your own answer" lost the focus. `root` — where to look; `attr` — the attribute that names the block (`data-request`): the field is
 *  found again in the block of the same name, by its place among the block's fields. */
export function keepFocus(root: () => HTMLElement | null | undefined, attr: string): () => void {
  let held: { id: string; n: number; from: number | null; to: number | null; dir: 'forward' | 'backward' | 'none' } | null = null;
  const k: Keeper = {
    before: () => {
      held = null; const el = root(); const a = document.activeElement;
      if (!el || !(a instanceof HTMLInputElement || a instanceof HTMLTextAreaElement) || !el.contains(a)) return;
      const block = a.closest<HTMLElement>(`[${attr}]`); if (!block || !el.contains(block)) return;
      let from: number | null = null, to: number | null = null, dir: 'forward' | 'backward' | 'none' = 'none';
      try { from = a.selectionStart; to = a.selectionEnd; dir = a.selectionDirection ?? 'none'; } catch {}
      held = { id: block.getAttribute(attr) ?? '', n: [...block.querySelectorAll('input, textarea')].indexOf(a), from, to, dir };
    },
    after: () => {
      const h = held; held = null; const el = root(); if (!h || !el || h.n < 0) return;
      // (the field kept its node, or the owner went on to another: nothing to give back)
      const a = document.activeElement; if (a && a !== document.body) return;
      const block = el.querySelector<HTMLElement>(`[${attr}="${CSS.escape(h.id)}"]`);
      const f = block?.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input, textarea')[h.n]; if (!f || f.disabled) return;
      f.focus({ preventScroll: true }); inSight(f);
      try { if (h.from != null && h.to != null) f.setSelectionRange(h.from, h.to, h.dir); } catch {}
    },
  };
  keepers.add(k);
  return () => { keepers.delete(k); };
}

/** Something else to do once the screen has folded or unfolded and the app has laid itself out again (a menu is put on the half of its
 *  button anew — menu.svelte.ts). Returns the cleanup. */
export function afterFold(fn: () => void): () => void {
  const k: Keeper = { before: () => {}, after: fn };
  keepers.add(k);
  return () => { keepers.delete(k); };
}

/** A field brought into sight in the box that scrolls it — the nearest one that scrolls by itself (`overflow: auto | scroll`), and that one
 *  alone: a box that cuts without scrolling (`hidden` — the frame of the app) is never moved. A tabletop with the keyboard up: the agent's
 *  request over the field scrolls in its place, and the "your own answer" the owner types in stays seen in it. */
export function inSight(el: HTMLElement) {
  for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
    const oy = getComputedStyle(p).overflowY; if (oy !== 'auto' && oy !== 'scroll') continue;
    const r = el.getBoundingClientRect(), b = p.getBoundingClientRect();
    if (r.bottom > b.bottom + 0.5) p.scrollTop += Math.ceil(r.bottom - b.bottom) + 4; else if (r.top < b.top - 0.5) p.scrollTop -= Math.ceil(b.top - r.top) + 4;
    return;
  }
}

/** Follows the screen: folded or unfolded, the number of the segments changes (their media features), turned or resized — the window.
 *  `fullH` gives the height without the keyboard at the time. Returns the cleanup. */
export function watchFold(fullH: () => number | undefined): () => void {
  const again = () => readFold(fullH());
  const qs = ['(horizontal-viewport-segments: 2)', '(vertical-viewport-segments: 2)'].map((q) => { try { return matchMedia(q); } catch { return null; } });
  for (const q of qs) q?.addEventListener?.('change', again);
  again();
  return () => { for (const q of qs) q?.removeEventListener?.('change', again); };
}

/** `use:foldTop` — the distance of the element's top from the top of the window, in `--el-top` on the element, kept as the element
 *  changes and the window does. A conversation on a tabletop (app.css, `.chat[data-lower]`) ends its feed at the fold by it: what stands
 *  above the conversation (the top bar, its header, its tabs) is as high as it is. A fixed box would not do: the conversation's pane and
 *  its thread are containers (SessionPane `pane`, app.css `thread`), and a container holds a fixed box of its own. */
export function foldTop(el: HTMLElement) {
  let was = NaN;
  const measure = () => { const v = Math.round(el.getBoundingClientRect().top); if (v !== was) { was = v; el.style.setProperty('--el-top', `${v}px`); } };
  const ro = new ResizeObserver(measure); ro.observe(el); window.addEventListener('resize', measure); measure();
  return { destroy() { ro.disconnect(); window.removeEventListener('resize', measure); } };
}

/** the page of a book a point lies on: the left one up to the fold, the right one from its end (a menu opens on the page of its button) */
export const pageOf = (x: number): 'left' | 'right' | null => (fold.span === 'book' ? (x < fold.at + fold.size / 2 ? 'left' : 'right') : null);

if (typeof document !== 'undefined') readFold();
