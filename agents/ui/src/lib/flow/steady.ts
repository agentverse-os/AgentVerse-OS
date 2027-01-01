/** What stands over a box that scrolls comes and goes — a refusal, a run that waits — and makes the box lower and higher: what is read in it stays where it was on
 *  the glass. At the very top of it nothing is held: there the page gives way, as it does everywhere. `box` — null: nothing is held at all. */
export function steady(node: HTMLElement, box: () => HTMLElement | null) {
  let was = node.offsetHeight; const ro = new ResizeObserver(() => { const now = node.offsetHeight, b = box(); if (b && now !== was && b.scrollTop > 0) b.scrollTop += now - was; was = now; }); ro.observe(node);
  return { destroy: () => ro.disconnect() };
}
