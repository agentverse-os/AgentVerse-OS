// A row that gives up its parts one by one, in the order it names, while the rest of it does not fit (the top bar of "Chat"): `use:fit={['hint', 'move', …]}`
// writes on the row the names of what it has given up (`data-fit`), and the row's own style hides each — `.row[data-fit~="move"] .move { display: none }`.
// Asked of the page, not counted from a width: the scheme, the owner's font, the language and what is in the row draw its words wider or narrower (as the words
// of a phone's lower bar, App.svelte `barLines`). A part is hidden, not cut, so what is given up must be at hand in another place — a menu of the row.
export function fit(row: HTMLElement, steps: readonly string[]) {
  let names = steps;
  /** the end of the last part that is drawn stands past the row's padding */
  const over = () => { const end = row.getBoundingClientRect().right - parseFloat(getComputedStyle(row).paddingRight); return [...row.children].some((e) => e.getClientRects().length > 0 && e.getBoundingClientRect().right > end + .5); };
  const look = () => {
    if (!row.getClientRects().length) return;
    let n = 0; row.dataset.fit = '';
    while (n < names.length && over()) row.dataset.fit = names.slice(0, ++n).join(' ');
  };
  // the row's width; what is in it: another conversation, another language, a button that has changed its words
  const ro = new ResizeObserver(look); const mo = new MutationObserver(() => { watch(); look(); });
  const watch = () => { ro.disconnect(); ro.observe(row); for (const e of row.children) ro.observe(e); };
  watch(); mo.observe(row, { childList: true, characterData: true, subtree: true }); look();
  return { update(next: readonly string[]) { names = next; look(); }, destroy() { ro.disconnect(); mo.disconnect(); } };
}
