// The hints of `[data-tip]` (app.css): under the button, in its middle — and at the edge of a column moved along it, so a hint is seen
// whole: inside the box that holds the button and cuts what overflows it (a panel, a list, the main area), on the screen, on the page of
// a book the button is on; above the button where that box has no room under it ("Create a b…" at the "＋" of the list of bots, cut by
// the panel's edge). The hints of the rail stand to the right of their buttons already (app.css). Measured when the pointer comes over
// the button: where it is then is where the hint shows.
import { fold } from './fold.svelte';

/** the hint's own box (app.css): 11.5 px text, 8 px of padding at each side, a line of some 26 px; and how far from the edges it keeps */
const PAD = 16, HIGH = 26, GAP = 6, EDGE = 4;
let ctx: CanvasRenderingContext2D | null = null;
function textWidth(text: string, el: HTMLElement): number {
  ctx ??= document.createElement('canvas').getContext('2d');
  if (!ctx) return text.length * 7;
  ctx.font = `11.5px ${getComputedStyle(el).fontFamily}`;
  return ctx.measureText(text).width;
}

/** Places the hint of `el`: `--tip-dx` — how far from the middle of the button, `data-tip-up` — above it */
export function placeTip(el: HTMLElement) {
  const text = el.getAttribute('data-tip');
  if (!text || el.closest('.rail')) return;
  const r = el.getBoundingClientRect(), w = Math.ceil(textWidth(text, el)) + PAD;
  let L = 0, R = window.innerWidth, T = 0, B = window.innerHeight;
  for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
    const cs = getComputedStyle(p);
    if (cs.overflowX === 'visible' && cs.overflowY === 'visible') continue;
    const pr = p.getBoundingClientRect(); L = Math.max(L, pr.left); R = Math.min(R, pr.right); T = Math.max(T, pr.top); B = Math.min(B, pr.bottom); break;
  }
  if (fold.span === 'book') { if (r.left + r.width / 2 < fold.at + fold.size / 2) R = Math.min(R, fold.at); else L = Math.max(L, fold.at + fold.size); }
  if (fold.span === 'tabletop') { if (r.top + r.height / 2 < fold.at + fold.size / 2) B = Math.min(B, fold.at); else T = Math.max(T, fold.at + fold.size); }
  const mid = r.left + r.width / 2, x = Math.max(L + EDGE, Math.min(mid - w / 2, R - EDGE - w));
  el.style.setProperty('--tip-dx', `${Math.round(x - (mid - w / 2))}px`);
  el.toggleAttribute('data-tip-up', r.bottom + GAP + HIGH > B && r.top - GAP - HIGH >= T);
}

/** Follows the pointer over the app (App.svelte); returns the cleanup */
export function watchTips(): () => void {
  const over = (e: Event) => { const el = (e.target as Element | null)?.closest?.('[data-tip]'); if (el instanceof HTMLElement) placeTip(el); };
  document.addEventListener('pointerover', over, { passive: true });
  return () => document.removeEventListener('pointerover', over);
}
