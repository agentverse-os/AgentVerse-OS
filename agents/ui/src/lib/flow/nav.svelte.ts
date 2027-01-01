// Where the owner is among the workflows, and the browser's Back. One place, whatever layout draws it; every step into the depth is an entry of the browser's
// history that holds the whole place (`history.state.flow`, flowsLite.ts `entryOf`), so Back is always "one step out", on a phone too. Other keys of the state are
// other parts of the app and are kept. Leaving the page takes our key out of the present entry and remembers the place.
import { untrack } from 'svelte';
import { dropEntry, entryOf, type Place } from '../flowsLite';
import { menu } from '../menu.svelte';
import { modelPicker } from '../modelPicker.svelte';
import { ui } from '../state.svelte';
import { flows, type AddAt } from './open.svelte';

const LIST: Place = { flow: null };
/** One step out: `add`, `form`, `run` with its step, `runs`, `fresh`, then the workflow itself fall away. */
export function parentOf(p: Place): Place {
  if (!p.flow) return LIST; const { flow, run, step, runs } = p;
  if (p.add) { const { add: _add, ...rest } = p; return rest; }
  if (p.form) return run ? { flow, run, ...(step ? { step } : {}) } : { flow };
  return run || step || runs ? { flow } : LIST;
}
const same = (a: Place, b: Place) => JSON.stringify([a.flow, a.fresh, a.runs, a.run, a.step, a.form, a.add]) === JSON.stringify([b.flow, b.fresh, b.runs, b.run, b.step, b.form, b.add]);

class Nav {
  at = $state.raw<Place>(LIST);
  /** what "+" was pressed for: not in the entry, the arrows of a scheme go stale */
  addAt = $state.raw<AddAt | null>(null);
  /** Something of the page that has no entry of its own stands over it (a small window): the browser's Back closes it first. Whoever opens one sets this and takes it away. */
  over: (() => void) | null = null;
  #kept: Place | null = null;

  #write(at: Place, deep: number, push: boolean) {
    const e = entryOf(history.state), over = !!(at.run || at.runs || at.step || at.form || at.add), base = over && e && e.at.flow === at.flow ? e.base : deep;
    const s = { ...((history.state as Record<string, unknown> | null) ?? {}), flow: { at, deep, base } };
    if (push) history.pushState(s, ''); else history.replaceState(s, '');
  }
  #go(p: Place) {
    const was = this.at.flow; this.at = p; this.over = null;
    // (out of a workflow: the run that ended there leaves its cards)
    if (was && was !== p.flow) { const f = flows.open(was); f.pick(null); f.clear(); }
    if (p.flow) flows.open(p.flow).pick(p.run ?? null);
  }
  /** `push` — Back returns to where the owner is now; `swap` — another step, another run, the next settings: Back leads past them. */
  to(p: Place, how: 'push' | 'swap' = 'push') { untrack(() => { if (!same(p, this.at)) this.#write(p, (entryOf(history.state)?.deep ?? 0) + (how === 'push' ? 1 : 0), how === 'push'); this.#go(p); }); }
  /** the place "‹" was pressed at, while the browser is on its way out of it (the time is for one that never goes) */
  #leaves: Place | null = null; #leavesT: ReturnType<typeof setTimeout> | undefined;
  /** The page's own "‹" and "×": one page back, however often they are pressed. The browser goes a moment after it is told to, and a second press in that moment — a
   *  double tap, Escape twice — would take one more page with it, from the page of a workflow the app itself. */
  up = (): void => {
    if (this.#leaves === this.at) return; if (!((entryOf(history.state)?.deep ?? 0) > 0)) return this.to(parentOf(this.at), 'swap');
    this.#leaves = this.at; clearTimeout(this.#leavesT); this.#leavesT = setTimeout(() => { this.#leaves = null; }, 800); history.back();
  };
  /** Back to the workflow itself, past every page of it that is open — a run of before, a step of that run, the list it was chosen from —: "To the scheme", a start,
   *  the pill. One page back would only shut the step, and the run of before would still be there. */
  out = (): void => {
    const { flow } = this.at, e = entryOf(history.state), n = e ? e.deep - e.base : 0; if (!flow || this.#leaves === this.at) return; if (n < 1) return this.to({ flow }, 'swap');
    this.#leaves = this.at; clearTimeout(this.#leavesT); this.#leavesT = setTimeout(() => { this.#leaves = null; }, 800); history.go(-n);
  };
  /** From an address: the pages before it get entries too, so Back goes through the workflow to the list. */
  jump(p: Place) {
    untrack(() => {
      if (!p.flow) return this.to(LIST); if (this.at.flow !== p.flow) { if (this.at.flow || this.at.fresh) this.to(LIST); this.to({ flow: p.flow }); }
      if (!same(this.at, p)) this.to(p); flows.open(p.flow).follow = true;
    });
  }
  /** The settings of a step from what it did: over the run while that goes on; one that is over is left for them — the first edit takes it off the cards. */
  form(id: string) { const { step: _step, form: _form, ...rest } = this.at; if (rest.flow) this.to(flows.open(rest.flow).run?.open ? { ...rest, step: id, form: true } : { flow: rest.flow, step: id, form: true }); }
  /** "Open the chat": the chat gets an entry without our key, and Back finds the one under it (flowsLite.ts
  `watchFlowBack`). */
  chat(ws: string, id: string) { const { flow: _ours, ...rest } = (history.state as Record<string, unknown> | null) ?? {}; history.pushState(rest, ''); ui.goto({ project: ws, kind: 'session', id }); }

  /** The page is on the screen: the place is what the entry says, else where the page was when it was left. Returns the cleanup. */
  mount(): () => void {
    return untrack(() => {
      const here = entryOf(history.state), p = here?.at ?? this.#kept ?? LIST; if (!here) this.#write(p, 0, false); this.#go(p);
      const pop = () => this.#pop(); window.addEventListener('popstate', pop);
      return () => { window.removeEventListener('popstate', pop); this.#kept = this.at.add ? parentOf(this.at) : this.at; this.over = null; dropEntry(); };
    });
  }
  #pop() {
    const e = entryOf(history.state), byHand = this.#leaves === null, was = this.at; this.#leaves = null;
    // what stands over the page goes first, the page stays: the same place gets its entry back
    if (menu.open || modelPicker.owner || this.over) {
      if (menu.open) menu.close(true);
      // (as a press outside closes it: what was chosen is handed over)
      else if (modelPicker.owner) modelPicker.toggle(modelPicker.owner, null as never, null as never);
      else { const shut = this.over; this.over = null; shut?.(); }
      return this.#write(this.at, (e?.deep ?? -1) + 1, true);
    }
    const at = e?.at ?? LIST;
    // (the browser's own Back out of what stands beside the canvas shuts it as "×" does: else what the run wants would open in its place at once)
    if (byHand && was.flow && was.flow === at.flow && was.step && !was.form && !at.step && !at.runs) flows.open(was.flow).shut();
    this.#go(at);
  }
}
export const nav = new Nav();
