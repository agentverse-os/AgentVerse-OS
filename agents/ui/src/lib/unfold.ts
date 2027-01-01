// Words cut to two lines that open whole at a touch. On a phone and with a phone's keyboard open app.css cuts the composer's words of
// a send that failed, of what a press of the host's inbox came to and of the outbox to two lines: whole they stood in their `title`
// alone, and a touch screen has no way to open a title.

/** what folds the words opened now, if any are */
let opened: (() => void) | null = null;

/** `use:unfold={key}` on the element that holds the words. While the words are cut — the element holds more than it shows — the element
 *  itself is a button (`role`, `tabindex`, `aria-expanded`): a touch, a click, Enter or the space bar open the words whole (app.css: no
 *  cut by lines, four lines at most, the rest scrolls in its place — the row with "Send" keeps its place) and the next one folds them
 *  again. Words that fit are plain words: no role, nothing for the keyboard. New words, and a new `key` (the draft the words are
 *  about), fold them, and so do the next words opened: one at a time — the composer grows by two lines at most. A touch does not take
 *  the focus from the field of the message: the phone's keyboard stays where it is */
export function unfold(el: HTMLElement, key?: unknown) {
  let open = false; let cut = false; let touch = false;
  const shut = () => { open = false; if (opened === fold) opened = null; };
  const paint = () => {
    if (cut || open) { el.setAttribute('role', 'button'); el.setAttribute('tabindex', '0'); el.setAttribute('aria-expanded', String(open)); }
    else { el.removeAttribute('role'); el.removeAttribute('tabindex'); el.removeAttribute('aria-expanded'); }
  };
  /** whether the words are cut now. Words opened stay so only where the rules that cut them hold (app.css says so by `--unfolded`):
   *  elsewhere — a wide window, the keyboard gone — they are plain words again */
  const measure = () => {
    if (open && getComputedStyle(el).getPropertyValue('--unfolded').trim() !== '1') shut();
    // (words that are not a box of their own — a line of the text, where nothing cuts them — are never cut: `clientHeight` is 0 there)
    if (!open) cut = el.clientHeight > 0 && el.scrollHeight > el.clientHeight + 1;
    paint();
  };
  const fold = () => { shut(); paint(); measure(); };
  const toggle = () => { if (open) fold(); else if (cut) { opened?.(); opened = fold; open = true; paint(); el.scrollTop = 0; } };
  const down = (e: PointerEvent) => { touch = e.pointerType === 'touch'; };
  // (the focus moves at the mouse's press a touch ends with: held back, the field of the message keeps it — and its keyboard)
  const press = (e: MouseEvent) => { if (touch && (cut || open)) e.preventDefault(); };
  // (a press that ends a selection of the words is not a press of the button)
  const click = () => { const s = getSelection(); if (s && !s.isCollapsed && el.contains(s.anchorNode)) return; toggle(); };
  const keys = (e: KeyboardEvent) => { if ((e.key === 'Enter' || e.key === ' ') && e.target === el && (cut || open)) { e.preventDefault(); toggle(); } };
  el.addEventListener('pointerdown', down); el.addEventListener('mousedown', press); el.addEventListener('click', click); el.addEventListener('keydown', keys);
  // the words changed — folded; the element, its place or the window changed, the keyboard came or went (`html.kbd`) — measured anew
  const words = new MutationObserver(fold); words.observe(el, { childList: true, characterData: true, subtree: true });
  const size = new ResizeObserver(measure); size.observe(el); if (el.parentElement) size.observe(el.parentElement);
  const root = new MutationObserver(measure); root.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
  window.addEventListener('resize', measure);
  measure();
  return {
    update(k: unknown) { if (k !== key) { key = k; fold(); } },
    destroy() { shut(); words.disconnect(); size.disconnect(); root.disconnect(); window.removeEventListener('resize', measure); el.removeEventListener('pointerdown', down); el.removeEventListener('mousedown', press); el.removeEventListener('click', click); el.removeEventListener('keydown', keys); },
  };
}
