// Which conversations of the canvas are drawn. A card near the window has its conversation; one far below has its head alone — the name, the state, the cost
// come with the tree — until the owner scrolls to it, and keeps the conversation from then on: its feed, the text in its field, its terminal are not made anew.
// The owner's canvas of 34 chats was drawn whole, with 34 feeds asked for and 34 sockets, and the page did not answer for seconds when it opened.

/** how far from the window a card is drawn already: a row or two of cards of the usual height, so that a scroll finds them drawn */
const AHEAD = '75%';
/** `scrolled` — the card was far away before: it is the scroll that brought it, or a change of the canvas, and not the opening of the page */
type Draw = (scrolled: boolean) => void;
type Watched = { io: IntersectionObserver; of: Map<Element, { draw: Draw; far: boolean }> };
const watched = new Map<Element, Watched>();

/** Calls `draw` once, when `el` comes near what is seen of the canvas; those seen are told before those that are only near. Returns what forgets it. */
export function whenNear(el: Element, draw: Draw): () => void {
  if (typeof IntersectionObserver !== 'function') { draw(false); return () => {}; }
  // (measured from the box that scrolls: a margin around the window alone says nothing of what that box cuts off)
  const scroller = el.closest('.work-content'), at = scroller ?? document.documentElement;
  let w = watched.get(at);
  if (!w) {
    const of: Watched['of'] = new Map();
    const io = new IntersectionObserver((seen) => {
      const box = scroller?.getBoundingClientRect() ?? { top: 0, bottom: window.innerHeight };
      const away = (e: IntersectionObserverEntry) => Math.max(0, e.boundingClientRect.top - box.bottom, box.top - e.boundingClientRect.bottom);
      for (const e of seen) { const it = of.get(e.target); if (it && !e.isIntersecting) it.far = true; }
      for (const e of seen.filter((x) => x.isIntersecting).sort((a, b) => away(a) - away(b))) { const it = of.get(e.target); forget(at, e.target); it?.draw(it.far); }
    }, { root: scroller, rootMargin: `${AHEAD} 0px` });
    watched.set(at, (w = { io, of }));
  }
  w.of.set(el, { draw, far: false }); w.io.observe(el);
  return () => forget(at, el);
}
function forget(at: Element, el: Element) {
  const w = watched.get(at); if (!w?.of.delete(el)) return;
  w.io.unobserve(el); if (!w.of.size) { w.io.disconnect(); watched.delete(at); }
}

/** the context of a card: whether the scroll has brought its conversation and nobody's hand has been on the card — a terminal that opens there does not take
 *  the focus from where the owner is typing */
export const BY_SCROLL = Symbol('a card the scroll has brought');
