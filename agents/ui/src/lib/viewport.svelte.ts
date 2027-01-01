// A low screen: a window lower than 520 px — a phone on its side, a low window of a desktop — whatever the pointer; and, under a
// finger, a screen on its side lower than 680 px (`lowScreen` below: an unfolded Fold lying). A conversation is laid out in width
// there: the feed on the left the whole height, the composer on the right (Chat.svelte, SimpleChat.svelte). The height is the
// window's without the on-screen keyboard: a keyboard does not switch the layout, and a phone upright with its keyboard open is not
// a low screen. iOS does not shrink the window for the keyboard (only the visual viewport — App.svelte, `html.kbd`); where the
// window shrinks for it (Chrome, `interactive-widget=resizes-content`) the height the window had at this width while no field had
// the focus counts. The root carries `data-short` for the CSS.
export const SHORT_H = 520;
/** Under a finger a screen on its side is low from a greater height. A foldable phone unfolded and lying is 841×600 in a browser, 673 px high with no bar at all:
 *  laid out in height, its conversation left the feed 148 px of the 600 — a quarter —, 82 with the agent's request, 20 with the keyboard up. Only a device on its
 *  side (`lying` below) whose window is wider than high (a phone upright is 560–680 px high between the browser's bars and is not low), narrower than 1100 px (the
 *  widths where a conversation has the whole main area: a tablet of 10″ on its side keeps its layout and the panels of its bots), and not one a fold divides
 *  (fold.svelte.ts lays that one out by its halves). With a mouse a window is low from 520 px, as before — and so is one whose height may hold the keyboard. */
export const SHORT_H_TOUCH = 680, SHORT_W_TOUCH = 1100;
/** …and not narrower than 700 px: laid out in width, a narrower window leaves the feed less than 310 px beside the field's 300. */
export const SHORT_W_MIN_TOUCH = 700;
/** The device lies on its side: its screen is wider than high — the screen's own numbers, which turn with the device. The shape of the
 *  window does not say it: between the bars of the browser and of the system the window of an unfolded Fold upright, whose screen is
 *  673×841, is nearly square — 673×645 under Samsung Internet's bottom bar and the taskbar —, and "wider than high" took it for a
 *  screen on its side: its conversation was laid out in width with a feed of 283 px and the field in the lower right corner. (Safari
 *  on iOS keeps the screen's numbers when the device is turned: there this says "upright" always, and the taller low screen is not
 *  told — none of its screens is in that zone: an iPad on its side is 1024 px wide and 768 high at the least.) */
const lying = () => { const s = typeof window !== 'undefined' ? window.screen : null; return !!s && s.width > s.height; };
const mm = (q: string) => { try { return typeof matchMedia === 'function' && matchMedia(q).matches; } catch { return false; } };
/** The media features the sign of a low screen hangs on besides the size of the window — App.svelte measures again when one of them
 *  changes, no `resize` comes with it: the pointer (a mouse connected to a tablet, taken away), and the two a screen folded or unfolded
 *  changes (fold.svelte.ts reads the fold from them). */
export const LOW_MEDIA = ['(pointer: coarse)', '(horizontal-viewport-segments: 2)', '(vertical-viewport-segments: 2)'];
/** a fold divides the screen as the app lays it out — fold.svelte.ts, the one source of a fold, says so on the root (`data-span`;
 *  index.html writes it before the first frame): a screen whose halves are too small to be pages is one screen, and may be low */
const divided = () => typeof document !== 'undefined' && !!document.documentElement.dataset.span;
/** Whether a window `w` px wide and `h` px high is a low screen. `sure` — `h` is the height without the on-screen keyboard for certain;
 *  false — a field had the focus when the window was first measured at this width (the device turned while the owner typed), so the
 *  keyboard may stand in that height: only a window lower than 520 px is low then — an unfolded Fold turned upright with its keyboard
 *  up, 673×530, is not a screen on its side. */
export function lowScreen(w: number, h: number, sure = true): boolean {
  if (h < SHORT_H) return true;
  return sure && h < SHORT_H_TOUCH && w > h && w >= SHORT_W_MIN_TOUCH && w < SHORT_W_TOUCH && lying() && mm('(pointer: coarse)') && !divided();
}
/** How much lower than the window an on-screen keyboard leaves what is seen (App.svelte's `kbd`), and the window itself where the
 *  keyboard shrinks it (Chrome): less is a bar of the browser or the keyboard's own strip of suggestions, not a keyboard. */
export const KBD_H = 120;
/** How long after a field lost the focus its keyboard may still be going down: Chrome gives the window its height back once the
 *  keyboard is gone. App.svelte measures again after that. */
export const FOCUS_GRACE = 500;
/** `short` — a low screen (`lowScreen`): the top bar 44 px under a finger, the header of a conversation one row, its composer low, the
 *  bars away while the owner types (`data-short` on the root). `side` — the conversation is laid out in width, the feed left and the
 *  field right: only a window lower than 520 px. The taller low screen — an unfolded Fold lying — keeps its conversation in height,
 *  the field under the feed the whole width: laid out in width its field stood in the lower right corner under an empty column. */
export const viewport = $state({ short: typeof window !== 'undefined' && lowScreen(window.innerWidth, window.innerHeight), side: typeof window !== 'undefined' && window.innerHeight < SHORT_H });

/** the height of the window at a width while no field had the focus — under a finger only, where a keyboard comes up */
const whole = new Map<number, number>();
/** the widths whose height in `whole` was first taken while a field had the focus and the window stood lower than the screen by a
 *  keyboard's room — the keyboard may stand in that height — until the window is measured there with no field in focus, or grows
 *  there by a keyboard's height (the keyboard went down) */
const guessed = new Set<number>();
/** How much lower than the screen a window stands when an on-screen keyboard may be in it: the bars of the system and of the browser
 *  take less (an unfolded Fold in Chrome: 73 px lying, 81 upright; 24 as an installed app), a keyboard more (some 290 there). Android
 *  keeps the focus in a field whose keyboard the owner hid: a device turned or unfolded then has its window as high as the screen
 *  lets it, and that height is the true one — taken for a guess, the screen stayed laid out in height until the field lost the focus
 * . */
const KBD_ROOM = 180;
/** when the focus last left an element (App.svelte, `focusout`): a field's keyboard counts a moment longer */
let left = -Infinity;
export function focusLeft() { left = performance.now(); }
/** the height of the window without an on-screen keyboard, as `measureShort` found it last (a keyboard over the lower half of a tabletop
 *  does not unfold it — fold.svelte.ts) */
let full = typeof window !== 'undefined' ? window.innerHeight : 0;
export const fullHeight = () => full;
/** a field that brings the on-screen keyboard up has the focus */
function typing(): boolean {
  const a = document.activeElement as HTMLElement | null;
  if (!a) return false;
  if (a.isContentEditable || a.tagName === 'TEXTAREA') return true;
  return a.tagName === 'INPUT' && !/^(button|checkbox|color|file|hidden|image|radio|range|reset|submit)$/i.test((a as HTMLInputElement).type);
}
/** Whether what an element holds is higher than the element, as that changes (`on` is told each change). The column of a low screen
 *  scrolls only then: a box that scrolls cuts what stands out of it — the pop-ups above the composer (the commands, the skills, the
 *  system prompt of the simple chat) among them. An element without a box (`display: contents`) is never full. With `part` (a selector
 *  of a child) full is that child alone higher than the element's box — what else the element holds may give way (a narrow card of the
 *  canvas: its conversation is full when the composer alone is higher than it, not when the feed's least height and the composer are). */
export function fullness(node: HTMLElement, p: ((full: boolean) => void) | { on: (full: boolean) => void; part: string }) {
  const on = typeof p === 'function' ? p : p.on, part = typeof p === 'function' ? '' : p.part;
  let was: boolean | null = null;
  const check = () => {
    const el = part ? node.querySelector<HTMLElement>(`:scope > ${part}`) : null;
    const full = part ? !!el && el.offsetHeight > node.clientHeight + 1 : node.scrollHeight > node.clientHeight + 1;
    if (full !== was) { was = full; on(full); }
  };
  const ro = new ResizeObserver(check);
  const watch = () => { ro.disconnect(); ro.observe(node); for (const c of Array.from(node.children)) ro.observe(c); };
  const mo = new MutationObserver(() => { watch(); check(); });
  mo.observe(node, { childList: true }); watch(); check();
  return { destroy() { ro.disconnect(); mo.disconnect(); } };
}
/** Measures the window: App.svelte calls it on every change of the window, of its visual viewport and of the focus. Returns whether an
 *  on-screen keyboard shrank the window itself (Chrome on Android, `interactive-widget=resizes-content`): App.svelte says that on the
 *  root together with the keyboard of iOS (`data-kbd`) — the rules of a low screen for typing act on either. */
export function measureShort(): boolean {
  // A page zoomed by the fingers (`visualViewport.scale` over 1.05): Safari gives `innerWidth`/`innerHeight` of what is seen of it
  // then, not of the window — the window is as it was, and so is the layout: the sign stays what it was
  if ((window.visualViewport?.scale ?? 1) > 1.05) return false;
  const W = window.innerWidth, H = window.innerHeight;
  let h = H, shrunk = false, sure = true;
  if (matchMedia('(pointer: coarse)').matches) {
    const was = whole.get(W); const busy = typing() || performance.now() - left < FOCUS_GRACE;
    // The window shrank at the same width by more than a keyboard is high while a field has the focus, or had it a moment ago (the
    // keyboard is still going down): the keyboard did it. Lower by less, or lower with no field in focus, it is the window's own
    // height — measured again when the focus comes or goes (App.svelte), so a window made lower while a field had the focus is a
    // low window once the field loses it.
    if (was !== undefined && H < was - KBD_H && busy) { h = was; shrunk = true; }
    else {
      //  the first height at a width taken while a field has the focus, the window a keyboard's room lower than the screen, is
      // a guess: the taller screen on its side under a finger is not told by it (`lowScreen`, `sure`)
      const room = (window.screen?.height || H) - H;
      if (!busy || (was !== undefined && H > was + KBD_H)) guessed.delete(W); else if (was === undefined && room > KBD_ROOM) guessed.add(W);
      whole.set(W, H);
    }
    sure = !guessed.has(W);
  }
  full = h;
  const short = lowScreen(W, h, sure), side = h < SHORT_H;
  if (viewport.short !== short) viewport.short = short;
  if (viewport.side !== side) viewport.side = side;
  document.documentElement.toggleAttribute('data-short', short);
  return shrunk;
}
