// What lies over a room: "Members" over the chat, what a bot read and did, the form of a new room, and the schedule: its list, one of its jobs. It has an entry of
// its own in the browser's history (`history.state.roomPage`), so Back of the phone, "‹", "×" and Escape all do the same: one thing goes. The pattern is
// settingsPage.svelte.ts; the room itself has no entry, as a bot's chat has none. A page takes the place of the one that is there — but a job opened out of the
// list lies over the list, an entry more (`roomDeep` — so many pages lie under it): Back leads to the list, and from it to the room. And where a press in a job
// leads to a line of the feed, the feed is an entry more over that job (`feed`): Back leads to the job again.
import { tick } from 'svelte';
import { ui } from '../state.svelte';
type HState = Record<string, unknown> | null;
/** the present entry without what is ours in it */
const bare = (): Record<string, unknown> => { const { roomPage: _page, roomDeep: _deep, roomView: _view, roomOwn: _own, ...rest } = (history.state as HState) ?? {}; return rest; };
let views = 0;

/** Bot `bot` is opened out of "Members" that lie over room `room`: their entry is left behind, and Back of the phone, which would do nothing with it, opens the room again — while that bot is still what he looks at */
export function backToRoom(room: string, bot: string): void {
  history.replaceState({ ...bare(), roomBack: room }, '');
  const back = () => { if ((history.state as HState)?.roomBack === room) return; window.removeEventListener('popstate', back); if (ui.section === 'routines' && ui.botsTab === 'bots' && ui.botSel === bot && !ui.roomSel && !ui.roomNew && !ui.botNew) ui.openRoom(room); };
  window.addEventListener('popstate', back);
}

export class RoomPage {
  /** `members`, `form`, `trace:<bot>:<number of the line, or none>`, `jobs`, `job:<number, or new>`; '' — nothing lies over (`feed` in an entry is the same: nobody's page) */
  at = $state('');
  #pop: (() => void) | null = null; #leaves = false; #from: Element | null = null;
  /** whose the entries of the schedule are: a list that was left under a job when the room went off the screen is nobody's, and does not open in the next room */
  readonly #view = `${Date.now().toString(36)}-${++views}`;
  constructor(private readonly mine: (at: string) => boolean) {}
  #here(): string { const s = history.state as HState, at = s?.roomPage; return typeof at === 'string' && this.mine(at) && (s?.roomView === this.#view || !/^jobs?\b/.test(at)) ? at : ''; }
  /** so many entries are ours, the present one and those under it; 0 — it is none of ours */
  get #own(): number { const s = history.state as HState; return s?.roomView === this.#view && typeof s.roomOwn === 'number' ? s.roomOwn : 0; }
  get #deep(): number { const n = (history.state as HState)?.roomDeep; return this.#here() && typeof n === 'number' ? n : 0; }
  /** '' — the room: all that lies over it goes at once */
  open(at: string) {
    const was = this.#here(), deep = this.#deep, job = at.startsWith('job:'); if (!at) return this.#leave(deep + 1);
    // (from a job to the list it was opened from: that is the way back)
    if (at === 'jobs' && was.startsWith('job:') && deep) return this.back();
    if (!this.at) this.#from = document.activeElement; const over = job && was === 'jobs', s = { ...((history.state as HState) ?? {}), roomPage: at, roomView: this.#view, roomDeep: over ? deep + 1 : deep, roomOwn: this.#own + (was && !over ? 0 : 1) };
    if (was && !over) history.replaceState(s, ''); else history.pushState(s, ''); this.at = at; this.#leaves = false;
  }
  back = (): void => this.#leave(1);
  /** A press in the page that lies over the room has led to a line of the feed — of a past run, of one he has just started —: the page gives way, and stays under it */
  feed = (): void => { if (this.#here()) history.pushState({ ...bare(), roomPage: 'feed', roomView: this.#view, roomOwn: this.#own + 1 }, ''); this.at = ''; this.#home(); };
  /** The room is left by its own "‹", for the list of a phone: what lies under the feed goes first, or Back would do nothing there, once for each */
  out(then: () => void): void {
    const n = this.#own; if (!n) return then(); const go = () => { clearTimeout(c); window.removeEventListener('popstate', go); then(); }, c = setTimeout(go, 500); window.addEventListener('popstate', go); history.go(-n);
  }
  /** (the browser goes a moment after it is told to: a second press in that moment would take one more page with it) */
  #leave(n: number): void { if (this.#leaves) return; if (this.#here()) { this.#leaves = true; history.go(-n); setTimeout(() => { this.#leaves = false; }, 800); } else this.at = ''; }
  /** Called once it is shown. Returns the way out: what is ours goes from the entry, so that no other part of the app reads it */
  mount(): () => void {
    this.#clear(); this.#pop = () => { this.#leaves = false; const was = this.at; this.at = this.#here(); if (was && !this.at) this.#home(); }; window.addEventListener('popstate', this.#pop);
    return () => { if (this.#pop) window.removeEventListener('popstate', this.#pop); this.#pop = null; this.#clear(); this.at = ''; };
  }
  /** it has gone with the focus in it: whoever works by the keys is where he came from (a finger is not: the field would bring its keyboard up) */
  #home() { const el = this.#from; this.#from = null; if (matchMedia('(pointer: coarse)').matches) return; void tick().then(() => { if (el instanceof HTMLElement && el.isConnected && (!document.activeElement || document.activeElement === document.body)) el.focus({ preventScroll: true }); }); }
  #clear() { const s = history.state as HState; if (s && 'roomPage' in s) history.replaceState(bare(), ''); }
}
