// What the owner has read, on all his devices alike. The marks have one place, the service (agents/src/readmarks.rs): it says how many answers of which chat he
// has not seen, and behind which line they stand, to every page alike — all of it when the hub greets a page, then what changes (`read`). A page counts nothing
// itself; it says what was seen on it (`Reading`). What was read without a network waits on the device and goes with the network; the numbers told last are kept
// for a start without one.
import { untrack } from 'svelte';
import { SvelteSet } from 'svelte/reactivity';
import { own } from './api';
import { liveIds } from './botThreads';
import { roomOfChat } from './roomsLite';
import { stepOfChat } from './flowsLite';
import { forgetting } from './ownerData';
import { data, hubTaps, msg } from './state.svelte';
import { t } from './i18n';
import { toast } from './toast.svelte';
import type { Bot, SessionInfo } from './api';
import type { MenuItem } from './menu.svelte';

/** What is new in a chat or in a room: `new` — how many answers; `of` — what is said when all of them were seen; `from` — the line of the feed behind which nothing was (of a chat 0: not known, the answers are counted back from the
 *  last); `end` — the line the last answer of a chat ended on: a feed that does not have it yet has not shown him all; `hand` — the owner has put it aside himself, and this is the number of that */
export type Fresh = { new: number; of: number; from: number; end?: number; hand?: number };
type Mark = { n: number; seq: number; hand: number };

export const chatKey = (project: string, id: string) => `c:${project}/${id}`;
export const simpleKey = (id: string) => `s:${id}`;
export const roomKey = (id: string) => `r:${id}`;
/** Whether a chat has a number of its own: not the one of a step of a workflow, a bot's place in a room, a worker of a bot */
export const numbered = (s: SessionInfo | null | undefined): boolean => !!s && !stepOfChat(s) && roomOfChat(s) === null && s.bot?.kind !== 'worker';

/** …what was told last; what was read here and nobody has taken yet */
const KEPT = 'agents.read', WAITS = 'agents.read.wait';
/** marks of one request (agents readmarks.rs takes two thousand; one that outlives its page is to be short) */
const AT_ONCE = 300;
const count = (v: unknown): number | null => (typeof v === 'number' && Number.isSafeInteger(v) && v >= 0 ? v : null);
export function freshOf(v: unknown): Fresh | null {
  const o = (v ?? {}) as Partial<Fresh>, n = count(o.new), of = count(o.of), from = count(o.from), end = count(o.end), hand = count(o.hand);
  return n && of !== null && from !== null ? { new: n, of, from, ...(end !== null ? { end } : {}), ...(hand ? { hand } : {}) } : null;
}
function stored<T>(key: string, read: (v: unknown) => T | null): Record<string, T> {
  const out: Record<string, T> = {};
  try { for (const [k, v] of Object.entries((JSON.parse(localStorage.getItem(key) ?? '{}') ?? {}) as object)) { const x = read(v); if (x) out[k] = x; } } catch { /* nothing is kept */ }
  return out;
}
function store(key: string, v: object) { try { if (forgetting()) return; if (Object.keys(v).length) localStorage.setItem(key, JSON.stringify(v)); else localStorage.removeItem(key); } catch { /* the device keeps nothing */ } }
const markOf = (v: unknown): Mark | null => { const o = (v ?? {}) as Partial<Mark>, n = count(o.n), seq = count(o.seq), hand = count(o.hand); return n === null || seq === null ? null : { n, seq, hand: hand ?? 0 }; };
const later = (a: Mark | undefined, b: Partial<Mark>): Mark => ({ n: Math.max(a?.n ?? 0, b.n ?? 0), seq: Math.max(a?.seq ?? 0, b.seq ?? 0), hand: b.hand || a?.hand || 0 });
const alike = (a: object | undefined, b: object | undefined) => JSON.stringify(a) === JSON.stringify(b);

class Marks {
  /** as the service has told them */
  private map = $state<Record<string, Fresh>>(stored(KEPT, freshOf));
  /** what was read on this page, until the service's own word of it is here; `sent` — it has it */
  private mine = $state<Record<string, Mark & { sent?: boolean }>>(stored(WAITS, markOf));
  /** the chats he looks at now, to their ends (`Reading`), each with the mark by hand he came to: what is new there is read in a moment, and no list is to flash with it */
  private watched = $state<Record<string, number>>({});
  /** how many times all of it was told to this page: 0 — what stands here is of the last time the app was open */
  told = $state(0);
  /** what is to be taken to the service: here, and on the device for the next start */
  private waits: Record<string, Mark> = stored(WAITS, markOf);
  private going = false; private again = false; private soon: ReturnType<typeof setTimeout> | undefined; private keeps: ReturnType<typeof setTimeout> | undefined;

  constructor() {
    hubTaps.add((m) => { if (m.kind === 'read') { this.words++; this.take(m); } else if (m.kind === 'hub_open') this.send(); });
  }
  /** (a service of before has none; before the first word of any service what was told last stands) */
  get on(): boolean { return data.knows('read_marks') !== false; }
  /** …it is there, and has marks: by its own list of what it can, or by its word of them, which may be here first */
  private get there(): boolean { const k = data.knows('read_marks'); return k === true || (k === null && this.told > 0); }
  /** What is new under `key`, less what was read here a moment ago */
  of(key: string | null | undefined): Fresh | null {
    const f = key && this.on ? this.map[key] : undefined; if (!f || !key) return null;
    const m = this.mine[key]; if (!m || (f.hand && m.hand !== f.hand)) return f;
    if (m.n >= f.of) return null;
    // (of a chat the count says how many are left; of a room and a simple chat it is the number of a line)
    return key.startsWith('c:') ? { ...f, new: Math.max(1, Math.min(f.new, f.of - m.n)) } : f;
  }
  /** … as a list shows it */
  n(key: string | null | undefined): number { const f = this.of(key), w = this.watched[key ?? '']; return !f || (w !== undefined && (!f.hand || f.hand === w)) ? 0 : f.new; }
  sum(keys: Iterable<string>): number { let n = 0; for (const k of keys) n += this.n(k); return n; }
  watch(key: string, hand: number | null) { if (hand === null) { if (this.watched[key] !== undefined) delete this.watched[key]; } else if (this.watched[key] !== hand) this.watched[key] = hand; }

  // ---------- who has something new

  /** the chats of the bots: they stand in "Bots", not in the tree of the workspaces */
  private living = $derived(new Set(data.bots.flatMap((b) => [...liveIds(b)].map((id) => chatKey(b.workspace, id)))));
  private keys = $derived(Object.keys(this.map).filter((k) => this.n(k) > 0));
  /** the rows of the tree of "Workspaces", of the bots with their rooms, of "Chat" — by the lists as the owner sees them: a number stands nowhere he cannot come to */
  work = $derived.by(() => this.keys.filter((k) => k.startsWith('c:') && !this.living.has(k) && this.row(k)));
  bots = $derived.by(() => this.keys.filter((k) => k.startsWith('r:') || this.living.has(k)));
  /** …of the tree as it stands: the lines of the bots are in it too, each with its number (the menu of the app counts theirs once, at "Bots") */
  tree = $derived.by(() => { const here = new Set(data.projects.map((p) => p.name)); return [...this.work, ...this.bots.filter((k) => k.startsWith('c:') && here.has(k.slice(2, k.indexOf('/'))))]; });
  chat = $derived.by(() => { const there = new Set((data.chat?.sessions ?? []).map((s) => chatKey('scratch', s.id))); return this.keys.filter((k) => k.startsWith('s:') || there.has(k)); });
  private row(k: string): boolean {
    const at = k.indexOf('/'), s = data.projects.find((x) => x.name === k.slice(2, at))?.sessions.find((x) => x.id === k.slice(at + 1));
    // (a bot's chat before the list of the bots was read)
    return !!s && (data.botsLoaded || s.bot?.kind !== 'chat');
  }
  /** …of one bot, of the branch of one workspace: its chats and those of its bots, whose lines stand there */
  ofBot(b: Bot): number { return this.sum([...liveIds(b)].map((id) => chatKey(b.workspace, id))); }
  ofWorkspace(name: string): number { const there = `c:${name}/`; return this.sum(this.work.filter((k) => k.startsWith(there))) + data.bots.filter((b) => b.workspace === name).reduce((n, b) => n + this.ofBot(b), 0); }

  // ---------- the owner reads

  /** He has seen `n` of it, and its feed to line `seq`; `hand` — with the mark by hand that stood there */
  read(key: string, m: Partial<Mark>) {
    if (!this.on) return;
    const was = this.mine[key], now = later(was, m);
    if (was && was.n === now.n && was.seq === now.seq && was.hand === now.hand) return;
    this.mine[key] = { ...now }; this.waits[key] = later(this.waits[key], now);
    // (another window of the app keeps its own there)
    store(WAITS, { ...stored(WAITS, markOf), [key]: this.waits[key] });
    // (those of one moment go together; of a page that is being put away at once: it may not come back)
    clearTimeout(this.soon); if (document.visibilityState === 'hidden') this.send(); else this.soon = setTimeout(() => this.send(), 20);
  }
  readAll(keys: string[]) { for (const k of keys) { const f = this.of(k); if (f) this.read(k, { n: f.of, hand: f.hand }); } }
  /** "Mark as unread": at once or not at all — one that waited for the network would take off what was read since */
  async unread(key: string) { try { this.answer(await own('POST', '/read', { marks: [{ key, unread: true }] })); } catch (e) { toast(t('rd.failed', { why: msg(e) }), 'bad'); } }
  /** …the two of them in the menu of a chat; `said` — it has an answer to be read */
  menu(key: string, said = true): MenuItem[] {
    if (!this.there) return [];
    if (this.n(key)) return [{ icon: 'checkc', label: t('rd.read'), on: () => this.readAll([key]) }];
    return said ? [{ icon: 'unread', label: t('rd.unread'), on: () => void this.unread(key) }] : [];
  }
  menuOf(project: string, s: SessionInfo | null | undefined): MenuItem[] { return s && numbered(s) ? this.menu(chatKey(project, s.id), !s.answers || s.answers.n > 0 || (s.usage?.turns ?? 0) > 0) : []; }   // (the count begins with the update: what was said before it can be put aside too)

  // ---------- the service

  /** The hub's word, or an answer: `all` — everything there is, else what has changed */
  private take(m: Record<string, unknown>) {
    const said = (m.marks && typeof m.marks === 'object' ? m.marks : {}) as Record<string, unknown>, all = m.all === true;
    const put = (k: string, f: Fresh | null) => { if (this.mine[k]?.sent) delete this.mine[k]; if (!f) delete this.map[k]; else if (!alike(this.map[k], f)) this.map[k] = f; };
    if (all) { for (const k of Object.keys(this.map)) if (!(k in said)) put(k, null); for (const k of Object.keys(this.mine)) if (this.mine[k].sent) delete this.mine[k]; }
    for (const [k, v] of Object.entries(said)) put(k, freshOf(v));
    if (all) { this.told++; if (Object.keys(this.waits).length) this.send(); }
    clearTimeout(this.keeps); this.keeps = setTimeout(() => store(KEPT, $state.snapshot(this.map)), 1000);
  }
  /** (while the hub is there its words come in their order, and an answer may be older than the last of them) */
  private answer(r: unknown) { if (!data.hubLive) this.take((r ?? {}) as Record<string, unknown>); }
  /** What waits goes: at once, when the network or the hub is back, when the app opens */
  send() {
    if (this.going) { this.again = true; return; }
    this.going = true;
    void (async () => {
      // (… and what a window that was shut has left)
      for (const [k, m] of Object.entries(stored(WAITS, markOf))) this.waits[k] = later(this.waits[k], m);
      do {
        this.again = false;
        const keys = Object.keys(this.waits).slice(0, AT_ONCE), took = Object.fromEntries(keys.map((k) => [k, this.waits[k]])); if (!keys.length || !this.there) return;
        try { this.answer(await own('POST', '/read', { marks: keys.map((key) => ({ key, ...took[key] })) }, true)); }
        // (no network, a service that is being started anew: they wait on. A refusal is an answer)
        catch (e) { const s = (e as { status?: number }).status; if (!s || s >= 500 || s === 401) return; }
        const kept = stored(WAITS, markOf);
        for (const k of keys) {
          if (this.waits[k] === took[k]) delete this.waits[k]; if (alike(kept[k], took[k])) delete kept[k];
          const m = this.mine[k], f = this.map[k]; if (!m || this.waits[k]) continue; if (f && m.n >= f.of) m.sent = true; else delete this.mine[k];
        }
        store(WAITS, kept);
      } while (this.again || Object.keys(this.waits).length);
    })().finally(() => { this.going = false; if (this.again) this.send(); });
  }
  /** what the hub has said of them, by count */
  private words = 0;
  /** Asked for while there is no hub to say it, and as he takes the app up again (App.svelte): a phone that was put away has its sockets still, and nothing comes through them — the app finds that out some seconds later, and he has read
   *  the answer he came for by then. (What the hub has said since the question is later than the answer) */
  async ask() { const n = this.words; try { const r = await own<Record<string, unknown>>('GET', '/read'); if (n === this.words) this.take(r); } catch { /* what was told last stands */ } }
}
export const marks = new Marks();

/** The filter "new" of a list: what is new in it since the filter was pressed. A row stays under it when it is read — nothing goes from under the finger — until another is chosen */
export class Unread {
  private kept = new SvelteSet<string>();
  hold(keys: string[]) { untrack(() => { for (const k of keys) this.kept.add(k); }); }
  drop() { untrack(() => this.kept.clear()); }
  has(key: string): boolean { return this.kept.has(key); }
}

// ---------- a feed on the screen

/** He looks at the app: its window is seen and has the focus */
class Looking {
  on = $state(false);
  constructor() {
    if (typeof document === 'undefined') return;
    // (a browser of a phone may say of a page nobody has touched yet that it has no focus: a finger on it is one)
    let touched = false; const seen = () => document.visibilityState === 'visible', look = () => { this.on = seen() && (touched || document.hasFocus()); };
    // (the focus that goes into a frame of the page is still here: the browser says so a moment later)
    const soon = (e: Event) => { if (e.type === 'blur' || !seen()) touched = false; look(); setTimeout(look, 0); };
    for (const e of ['focus', 'blur', 'pageshow', 'pagehide']) window.addEventListener(e, soon);
    document.addEventListener('visibilitychange', soon); document.addEventListener('pointerdown', () => { touched = seen(); look(); }, true); look();
  }
}
export const looking = new Looking();

/** A place in the feed: the row the news begins with, and when the answer it belongs to had ended (ms) */
export type Edge = { seq: number; ts: number };
/** Where on the screen what was said to line `end` ends: at the row behind it, else with the last row there is. `of` — the number of a row */
export function footOf(box: HTMLElement | null, rows: string, of: (e: HTMLElement) => number, end: number): number | null {
  const all = box ? [...box.querySelectorAll<HTMLElement>(rows)] : []; let next: HTMLElement | null = null;
  for (let i = all.length - 1; i >= 0 && of(all[i]) > end; i--) next = all[i];
  if (next) return next.getBoundingClientRect().top;
  // (what is being written, and the dots of a turn that has begun, are behind it too)
  const last = box ? [...box.querySelectorAll<HTMLElement>('.m:not(.typing, .live)')].pop() : null; return last ? last.getBoundingClientRect().bottom : box ? box.getBoundingClientRect().top + 1 : null;
}
/** The feed is in sight at height `y`: nothing lies over it there — a sheet, a window of the app, the drawer of a phone —, and its card is not scrolled off the canvas. Of a row of points one is enough: a button, a notice lie over some of it */
export function bare(box: HTMLElement | null, y: number): boolean {
  if (!box?.clientHeight) return false; const v = box.getBoundingClientRect(), at = Math.min(Math.max(y, v.top + 3), v.bottom) - 2;
  return [.1, .3, .5, .7, .9].some((k) => box.contains(document.elementFromPoint(v.left + v.width * k, at)));
}
/** What `Reading` asks of the feed it reads */
export interface Feed {
  /** null — nobody counts it */ key: () => string | null;
  box: () => HTMLElement | null;
  /** it is what he looks at: nothing lies over it, and of the cards of the canvas it is the one he has picked */ here: () => boolean;
  /** what stands in the box is the chat as it is now */ ready: () => boolean;
  /** the last line of it; it is followed: its end is on the screen */ last: () => number; atEnd: () => boolean;
  /** a turn is under way */ busy: () => boolean;
  /** the line the last of `f.of` answers ended on; null — it is not here yet */ end: (f: Fresh) => number | null;
  /** where on the screen what was said to line `end` ends (px); null — nowhere */ foot: (end: number) => number | null;
  /** where the news begins; 'above' — further up than what is loaded; null — not here */ first: (f: Fresh) => Edge | 'above' | null;
}
/** The end of the last answer is in sight for so long: it is read (ms) */
const DWELL = 1000;
/** px: a last row cut by so little is seen to its end */
const CUT = 24;
/** What is new comes by one way, the lines by another: the marks of a chat that is opened, or that he comes back to, are so late at the most (ms) */
const LATE = 6000;
/** Nobody says when what lies over a feed is gone: it is looked at so often meanwhile (ms) */
export const PEEP = 500;

/** How a feed that stands on the screen becomes one that was read, and where the line "New since 14:02" is in it. A chat is read when the end of its last answer
 *  has been in sight for a second, in a window that is seen and has the focus. The line stands above the first answer the owner has not seen, from when the chat
 *  is opened — or from when he comes back to it — for as long as it is open; what comes while he looks gets none. What came while something lay over the feed he
 *  has not looked at. `soon` is called at whatever may change any of that */
export class Reading {
  /** the line */ line = $state.raw<Edge | null>(null);
  /** it is above the screen, and he has not been there: a button leads to it */ up = $state(false);
  /** …further up than what is loaded */ far = $state(false);
  private on = false; private seen = 0; private over = false; private been = false; private undrawn = false; private news: Fresh | null = null;
  private hand = 0; private told = 0; private came = 0;
  private timer: ReturnType<typeof setTimeout> | undefined; private waits = '';
  private frame = 0; private late: ReturnType<typeof setTimeout> | undefined; private shut = false;
  /** something lies over it, or it is off the screen: found when an answer was about to be read */ private under = false; private peep: ReturnType<typeof setTimeout> | undefined;
  constructor(private o: Feed) {}

  /** (once the feed is laid out and stands at its end; a hidden page has no frames. He goes: now) */
  soon = () => { if (this.shut) return; if (this.on && !looking.on) { this.look(); return; } if (this.frame || this.late) return; const go = () => { cancelAnimationFrame(this.frame); clearTimeout(this.late); this.frame = 0; this.late = undefined; this.look(); }; this.frame = requestAnimationFrame(go); this.late = setTimeout(go, 200); };
  /** Lines came as he looked at the end of the chat: they are no news to him */
  live() { if (this.on && !this.far && this.o.atEnd()) this.seen = Math.max(this.seen, this.o.last()); }
  /** Now, for whoever is about to lead there */
  now() { this.look(); }
  private look() {
    const o = this.o, key = o.key(), f = marks.of(key), here = looking.on && o.here();
    // (once he has gone he comes to it anew, and what lies over it then is found again)
    const was = this.under; if (was) { this.under = here && !this.bare(f); clearTimeout(this.peep); if (this.under) this.peep = setTimeout(this.soon, PEEP); }
    const on = here && !this.under;
    if (on !== this.on) this.turn(on, f, was);
    // (a mark by hand that is among those of a page that comes back stood there as he came)
    if (on && this.told !== marks.told) { this.told = marks.told; if (performance.now() - this.came < LATE) this.hand = f?.hand ?? 0; }
    if (!key || !marks.on || !o.ready()) { this.stop(key); return; }
    const news = f ?? (this.far ? this.news : null);
    if (news && (!this.line || this.over)) {
      const at = o.first(news);
      if (at === 'above') { if (!this.far) { this.far = true; this.line = null; this.over = this.been = false; } this.news = news; }
      else if (at && at.seq > this.seen) { this.line = at; this.far = this.over = this.been = false; this.undrawn = true; }
    }
    if (!f) { if (this.line) this.over = true; if (on && !this.far && o.atEnd() && marks.told && performance.now() - this.came > LATE) this.seen = Math.max(this.seen, o.last()); }
    this.button();
    // (one he has put aside while he looks at it is read when he comes back to it)
    const end = on && f && !(f.hand && f.hand !== this.hand) ? o.end(f) : null;
    if (!f) { this.stop(on && o.atEnd() ? null : key); if (on && o.atEnd()) marks.watch(key, this.hand); return; }
    if (end === null || !this.sees(end)) { this.stop(key); return; }
    const what = `${f.of}/${f.hand ?? 0}`; marks.watch(key, this.hand); if (this.timer && this.waits === what) return;
    this.stop(null); this.waits = what; this.timer = setTimeout(() => { this.timer = undefined; this.read(what); }, DWELL);
  }
  private read(what: string) {
    const o = this.o, key = o.key(), f = marks.of(key), end = f && o.end(f); if (!key || !f || end == null || what !== `${f.of}/${f.hand ?? 0}` || !looking.on || !o.here() || !this.sees(end)) { this.look(); return; }
    // (he is not at it, and all that came is news to him)
    if (!this.bare(f)) { this.under = true; this.seen = 0; this.look(); return; }
    marks.read(key, { n: f.of, seq: o.atEnd() ? Math.max(end, o.last()) : end, hand: f.hand }); this.look();
  }
  /** `key` — the lists show its number again */
  private stop(key: string | null) { clearTimeout(this.timer); this.timer = undefined; if (key) marks.watch(key, null); }
  /** He comes to the chat, or goes: from one at work he takes along how far he has seen it, and the news begins there. (He leaves the app with a sheet over the chat: what came under it he has not seen. The
   *  drawer or the search he goes to another chat by have just come over it) */
  private turn(on: boolean, f: Fresh | null, same = false) {
    this.on = on; const o = this.o, key = o.key();
    // (`same` — what lay over it is gone: he has not come anew, and what he has put aside under it stays so)
    if (on) { if (!same) { this.hand = f?.hand ?? 0; this.told = marks.told; this.came = performance.now(); } }
    else if (key && !f && o.ready() && o.atEnd() && o.busy() && (looking.on || this.bare(null))) marks.read(key, { seq: o.last() });
  }
  /** (…or he was at the end of the chat as it came, and is there still: what the next turn has written has pushed it up, and he goes with it. It is no news to him — the line above says so —, and no number) */
  private sees(end: number): boolean { if (this.on && end <= this.seen && this.o.atEnd()) return true; const box = this.o.box(), y = this.o.foot(end); if (!box?.clientHeight || y === null) return false; const v = box.getBoundingClientRect(); return y > v.top && y <= v.bottom + CUT; }
  /** …with nothing over it, there or at the edge of the box that is nearest to it */
  private bare(f: Fresh | null): boolean { const box = this.o.box(), end = f && this.o.end(f); return bare(box, (end == null ? null : this.o.foot(end)) ?? box?.getBoundingClientRect().bottom ?? 0); }
  private button() {
    // (nothing is measured in a feed that has no line, and none once he has been at it: thirty chats of a canvas are opened together)
    if (!this.line || this.been) { this.up = this.far; return; }
    // (a line of this moment is not drawn yet: where it stands is seen a frame later)
    if (this.undrawn) { this.undrawn = false; this.up = false; this.soon(); return; }
    const box = this.o.box(), el = box?.querySelector<HTMLElement>('[data-new-line]');
    // (a feed that is being put at its end is not there yet: its scroll calls again)
    if (box && this.o.atEnd() && box.scrollHeight - box.scrollTop - box.clientHeight > 48) return;
    // (a row that is folded away is above)
    if (el && box?.clientHeight && el.getBoundingClientRect().bottom > box.getBoundingClientRect().top + 2) this.been = true;
    this.up = !this.been || this.far;
  }
  /** He was led there */
  there() { this.been = true; this.up = false; }
  /** The chat is closed */
  gone() { const key = this.o.key(); if (this.on) this.turn(false, marks.of(key)); this.stop(key); this.shut = true; cancelAnimationFrame(this.frame); clearTimeout(this.late); clearTimeout(this.peep); }
}
