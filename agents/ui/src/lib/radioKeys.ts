// A group of plates of one choice (`role="radiogroup"`, its plates `role="radio"`): one stop of the Tab key — the chosen plate, or the one
// the arrows brought the focus to —, the arrows, Home and End move the focus through the plates, Space or Enter chooses. The app's way of
// such a group (ModePanel.svelte `groupKeys`); the plates of the roles and of the sets of the bot form go this way.

/** The arrows of a group: the focus to the next, the previous, the first or the last plate, round the ends */
export function radioKeys(e: KeyboardEvent) {
  if (!['ArrowDown', 'ArrowRight', 'ArrowUp', 'ArrowLeft', 'Home', 'End'].includes(e.key)) return;
  const items = Array.from((e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('[role="radio"]:not(:disabled)'));
  const at = items.indexOf(document.activeElement as HTMLElement); if (at < 0) return;
  e.preventDefault(); e.stopPropagation();
  const step = e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : -1;
  items[e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : (at + step + items.length) % items.length].focus();
}
/** The focus left the group (not to one of its plates): the stop of the Tab key goes back to the chosen plate */
export const leftGroup = (e: FocusEvent) => !(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null);
