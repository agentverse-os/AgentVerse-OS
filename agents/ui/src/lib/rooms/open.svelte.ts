// An open room: what the service has of it, what the owner has just pressed and written, and what of his is still on its way. One object for each room that was
// opened: what was read and what is being written stay when the room is left; the text he is writing outlives a reload of the app too (kept.ts), what was read
// does not.
//
// What is read when: the last lines whole as the room opens, when a socket of the hub is back and after a snapshot that says frames were lost; at a frame only what came after the last line
// held, which brings the live part too. One reading at a time and one more behind it. The service's word is never waited for: a press shows at once, and a refusal takes it back.
import { data, hubTaps, msg } from '../state.svelte';
import { t } from '../i18n';
import { lasting } from '../lasting.svelte';
import { toast } from '../toast.svelte';
import { randomKey } from '../flowsLite';
import { ROOM_SIZE, roomApi, roomNo, roomRefusal, unfit, type RoomBot, type RoomLine, type NoRoom, type NoteLine, type Picture, type RoomChange, type RoomLive, type RoomNow, type RoomOpen, type RoomReq, type RoomRow, type RoomSaved, type RoomTurn, type SayBody } from '../roomsLite';
import { rooms } from '../rooms.svelte';
import { chosenOf, fieldOf, fieldsOnly, hasFile, heldOf, keepField, keepFile, keepHeld, letFiles, type Chosen, type Held, type Sent } from '../uploads';
import { againRoomMessage, dropRoomMessage, leaveRoom, putRoomMessage, roomMessages, textsOf, type RoomItem } from './host';
import { settleRuns } from './jobs.svelte';
import { keep, keepOnly, keptOf, letGo } from './kept';
import { answers, bare, namesAt, type Named } from './who';
import type { Written } from '../outbox';

const PAGE = 50;
/** without the hub the open room is asked so often */
const POLL = 3000;
/** the refusals the message comes back into the field with: it can be put right there */
const MENDS = ['changed', 'spending', 'content', 'too_long', 'body', 'lost_file'];
/** what was taken back can be brought back so long, as a toast with a button stands */
const UNDO = 9000;
/** A message of the owner's the feed of the service does not have yet; `pictures` — the addresses they are shown by, of those it carries itself; `files` — what
 *  goes to the host before it, `no` — what would make room for them there. `dropped` — he has taken it back; `behind` — it waits for the files of a message above
 *  it: a room keeps the order; `alone` — this page alone has it, the device has no room for its files */
export interface Unsent { rid: string; text: string; at: number; pictures: string[]; files: Sent[]; state: 'sending' | 'offline' | 'refused' | 'dropped'; why: string; words: string; no: NoRoom | null; behind?: boolean; alone?: boolean }
/** what a message is written with: pictures in it, or files by their numbers */
type Files = Picture[] | Sent[];
/** what is said under the switch until the next key or press, and where a button beside it leads */
export interface Said { words: string; to: '' | 'models' }
type Change = { everyone?: boolean; lead?: string; day_usd?: number };
const same = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x));
/** The room as a press leaves it, before the service has said so. One who comes back stands where he stood: `order` — everybody who was ever here; where the lead goes, the first of the others leads */
function changed(r: RoomRow, b: RoomChange, order: string[]): RoomRow {
  const bots = r.bots.filter((x) => x !== b.out), at = (x: string) => (order.includes(x) ? order.indexOf(x) : order.length); if (b.add && !bots.includes(b.add)) { bots.push(b.add); bots.sort((x, y) => at(x) - at(y)); }
  return { ...r, name: b.name ?? r.name, bots, lead: b.lead ?? (bots.includes(r.lead) ? r.lead : bots[0] ?? r.lead), problem: r.problem === 'empty' && bots.length ? '' : r.problem };
}
const address = (f: Picture) => `data:${f.mime};base64,${f.data}`, pictures = (l: Files): Picture[] => l.flatMap((f) => ('data' in f ? [f] : [])), sent = (l: Files): Sent[] => l.flatMap((f) => ('file' in f ? [f] : []));
function bytesOf(f: Picture): Blob { const raw = atob(f.data), b = new Uint8Array(raw.length); for (let k = 0; k < raw.length; k++) b[k] = raw.charCodeAt(k); return new Blob([b], { type: f.mime }); }
/** the files of a message that comes back into the field */
const inField = (f: Sent): Chosen => ({ ...f, bad: '', data: '', url: '' }), attached = (l: Files): Chosen[] => l.map((f, i) => { if ('file' in f) return inField(f); const b = bytesOf(f); return { file: randomKey(), name: `${i + 1}.${f.mime.replace(/^image\//, '')}`, mime: f.mime, size: b.size, shown: true, have: 0, bad: '', data: f.data, url: URL.createObjectURL(b) }; });
let listed = false;

export class OpenRoom {
  readonly id: string;
  /** as the service says it; `shown` — with what the owner has pressed and the service has not answered yet */
  room = $state.raw<RoomRow | null>(null);
  members = $state.raw<RoomBot[]>([]);
  lines = $state.raw<RoomLine[]>([]);
  requests = $state.raw<Record<number, RoomReq>>({});
  live = $state.raw<RoomLive | null>(null);
  /** the instructions for all and their version, as they were read last; the line behind which the talk has begun anew, 0 — never */
  about = $state(''); about_at = $state(0); anew = $state(0);
  /** the service's clock less ours, seconds: every clock of the room runs by it */
  skew = $state(0);
  /** why the last reading failed: what was read before stays */
  error = $state('');
  /** it is no more: `removed` — by the owner, here */
  gone = $state(false); removed = false;
  /** made a moment ago, here: its field takes the focus */
  fresh = false;
  /** What of it he had not read, as the service has said it with the first lines of it: the lines are of this moment, and the page may be behind with its marks — the
   *  app has just been taken up again, by a press on the notification of this very room, and its hub comes some seconds later. undefined — a service of before. The
   *  feed takes it, once */
  news: unknown = undefined;
  loadingOlder = $state(false);
  draft = $state<{ text: string; files: Chosen[] }>({ text: '', files: [] });
  /** files stand in the field from before the app was loaded, and the outbox has not been looked into yet */
  #filled = false;
  /** the messages that were not in the outbox yet when the app was shut */
  #left: Held[] = [];
  said = $state.raw<Said | null>(null);
  /** presses on their way: the bots told to stop ('' — everybody), the request "Continue" was pressed for, the change of the room. A reading that was on its way
   *  while one was made or answered may have been put together before it (`#presses`): it says nothing of the live part */
  halting = $state.raw<ReadonlySet<string>>(new Set());
  going = $state(0);
  wants = $state.raw<Change>({});
  /** …and those of "Room": a bot in or out, the name, the instructions — each goes by itself, in its turn (`change`) */
  ways = $state.raw<RoomChange[]>([]);
  /** Lines between the ones he was led to (`openAt`) and the newest: behind `after`, before `before`; they are read as he scrolls down (`readNewer`). null — nothing is missing */
  gap = $state.raw<{ after: number; before: number } | null>(null);
  loadingNewer = $state(false);
  /** where the feed is to go now, taken by it once: a line; 0 — its end */
  goal = $state.raw<{ n: number } | null>(null);
  #pale = $state.raw<(Unsent & { own: Files; /** it left the outbox when so many readings had begun */ left?: number; /** it is on its way into the outbox: what is read there meanwhile says nothing of it */ held?: boolean })[]>([]);
  #reads = 0; #presses = 0; #asked = 0; #took = 0; #at = 0; #busy = false; #waits: (() => void)[] = []; #ask: '' | 'after' | 'whole' = ''; #on = 0; #syncs = 0; #owed = false; #saving: Promise<string> | null = null; #known = false;
  /** the changes of the room that are not answered yet, and the last of them: they go one behind another, so the last answer is how the room is */
  #under = new Set<Promise<string>>(); #last: Promise<unknown> = Promise.resolve();

  constructor(id: string) {
    this.id = id; this.draft.text = keptOf(id).text;
    // (the fields of the rooms that are no more go with the first one that is opened, as their texts do)
    if (!listed && rooms.list) { listed = true; fieldsOnly([id, ...rooms.list.map((x) => x.id)]); } this.draft.files = fieldOf(id); this.#left = heldOf(id); this.#filled = this.draft.files.length > 0; void this.#look();
  }

  // ---------- what is shown
  get shown(): RoomRow | null { const r = this.room ?? rooms.one(this.id), order = this.members.map((m) => m.id); return r ? this.ways.reduce<RoomRow>((x, b) => changed(x, b, order), { ...r, ...(this.wants.everyone === undefined ? {} : { everyone: this.wants.everyone }), ...(this.wants.lead === undefined ? {} : { lead: this.wants.lead }) }) : null; }
  /** the instructions, with what he has saved a moment ago */
  get told(): string { return this.ways.findLast((x) => x.about !== undefined)?.about ?? this.about; }
  /** the room as the owner sees it in this moment, for who answers */
  who(named: Pick<Named, 'to' | 'all'>): { ids: string[]; all: boolean } { const r = this.shown; return r ? answers(r, named) : { ids: [], all: false }; }
  /** nothing stands over this line, whatever its number: a page that was not full began with it, or one that was asked for from the very beginning — what was there was folded away, a first run that did not go */
  #top = $state(0);
  get older(): boolean { const n = this.lines[0]?.n ?? 1; return n > 1 && n !== this.#top; }
  /** the service's clock now; what is drawn by it is drawn anew when the day it is by that clock is another: over midnight the lines of yesterday get their date */
  get now(): number { void this.#today; return Date.now() / 1000 + this.skew; }
  #today = $state('');
  /** one entry for a bot; one that was told to stop stops; one who was taken out this moment is at work here no more, whatever was read before */
  get turns(): RoomTurn[] { const h = this.halting, here = this.shown?.bots; return (this.live?.turns ?? []).filter((x) => !here || here.includes(x.bot)).map((x) => (h.has('') || h.has(x.bot) ? { ...x, state: 'stopping' as const, why: '', until: null, since: 0 } : x)); }
  get working(): boolean { return this.turns.length > 0; }
  bots = $derived((this.shown?.bots ?? []).map((id) => this.bot(id)));
  /** also one that is gone, by the name he had; one nobody knows — "Bot" */
  bot(id: string): RoomBot {
    const own = this.members.find((m) => m.id === id); if (own) return own; const b = data.bot(id);
    return { id, name: b?.name || t('rm.add.bot'), slug: b?.slug ?? '', avatar: b?.avatar ?? '', role: b?.role ?? '', agent: b?.agent ?? '', chat: '', here: false, gone: false, dir: '' };
  }
  /** "2 more": it grows without a new line */
  more(l: { n: number; more: number }): number { return this.live?.later.find((x) => x.n === l.n)?.more ?? l.more; }
  /** what of this room is not in its feed yet, in the order it was written */
  get unsent(): Unsent[] { const there = new Set(this.lines.map((l) => (l.kind === 'owner' ? l.rid : ''))); return this.#pale.filter((p) => !there.has(p.rid)); }
  /** What bot `l.bot` was asked before note `l` and has not answered — the last word to him: the owner's, without the names it began with, or a colleague's —, for
   *  "Ask again". null: he is not to be asked so — he has answered since, is at it, is not here any more, it is of a request before the last one, or the room has
   *  begun anew since: he does not remember it */
  unanswered(l: RoomLine): string | null {
    if (l.kind !== 'note' || l.code !== 'no_answer' || !this.shown?.bots.includes(l.bot) || this.shown.problem || l.n < this.anew || l.request !== this.live?.request?.id || this.turns.some((x) => x.bot === l.bot)) return null;
    const k = this.lines.findIndex((x) => x.n === l.n); if (this.lines.slice(k + 1).some((x) => x.bot === l.bot && (x.kind === 'answer' || (x as NoteLine).code === 'no_answer'))) return null;
    for (let i = k - 1; i >= 0 && this.lines[i].request === l.request; i--) {
      const x = this.lines[i]; if (x.kind === 'owner' && x.to.includes(l.bot)) return x.text.slice(namesAt(x.text, this.bots).at).replace(/^[\s,;:]+/, '');
      const his = x.kind === 'answer' && !x.late ? x.asks.filter((a) => a.to === l.bot).map((a) => a.text) : []; if (his.length) return his.join('\n');
    }
    return null;
  }
  /** nothing stands behind the names, and no picture: "@all," sent by a slip would set every bot to work on nothing */
  get bare(): boolean { return !this.draft.files.length && bare(this.draft.text, namesAt(this.draft.text, this.bots)); }
  /** why what is written cannot go as it is */
  get unfit() { return unfit(this.draft.text, this.draft.files); }

  // ---------- reading
  /** The room is on the screen. Returns the way out */
  mount(): () => void {
    this.#on++; const tap = (m: Record<string, unknown>) => {
      if (m.kind === 'bot_room' && m.room === this.id) { if (m.n === null) this.#lost(); else void this.#read(m.whole === true ? 'whole' : 'after'); }
      else if (m.kind === 'hub_open' || (m.kind === 'workspaces' && m.lagged === true)) void this.#read('whole');
    }, out = () => void this.#sync(), poll = setInterval(() => { this.#today = new Date(this.now * 1000).toDateString(); if (!data.hubLive) void this.#read('after'); }, POLL);
    hubTaps.add(tap); window.addEventListener('agents:outbox', out); void this.#read('whole'); void this.#sync();
    return () => { this.#on--; hubTaps.delete(tap); window.removeEventListener('agents:outbox', out); clearInterval(poll); };
  }
  read(): Promise<void> { return this.#read('whole'); }
  /** Line `n` is wanted on the screen — a hit of the search, a run of the schedule, one he has just started: the page around it is read if it is not here, and the
   *  feed goes there. What lies between that page and the newest lines comes as he scrolls (`gap`); where he was led before goes. One that is there no more — a
   *  quiet run was folded away — is the grey line it went into, or the next one after it; one that does not come is the end */
  async openAt(n: number): Promise<void> {
    if (n > (this.lines.at(-1)?.n ?? 0)) await this.#read('after');
    const g = this.gap, l = this.lines;
    // (among the newest lines, which are held and not shown while he stands at an old place)
    if (g && n >= g.before) this.latest();
    else if (n < (l[0]?.n ?? 0) || (g && n > g.after)) {
      let a: RoomOpen; try { a = await roomApi.open(this.id, { before: n + PAGE / 2, limit: PAGE }); } catch (e) { if (this.#isGone(e)) this.#lost(); else toast(roomRefusal(e), 'bad'); return; }
      if (!a.lines.length) return; this.latest(); const first = this.lines[0]?.n ?? 0, to = a.lines.at(-1)!.n; this.#sums(a.requests); this.#lines(a.lines); this.gap = first > to + 1 ? { after: to, before: first } : null;
    }
    this.goal = { n };
  }
  /** The next page down from where he was led; false — it did not come (nobody is told: the feed has a button for it) */
  async readNewer(): Promise<boolean> {
    const g = this.gap; if (!g || this.loadingNewer) return false; this.loadingNewer = true;
    try {
      const a = await roomApi.open(this.id, { after: g.after, limit: PAGE }); if (this.gap !== g) return true;
      const to = a.lines.at(-1)?.n ?? 0; this.#sums(a.requests); this.#lines(a.lines); this.gap = a.lines.length < PAGE || to >= g.before - 1 ? null : { ...g, after: to }; return true;
    } catch (e) { if (this.#isGone(e)) this.#lost(); return false; } finally { this.loadingNewer = false; }
  }
  /** The newest lines again: the place he was led to goes */
  latest(): void { const g = this.gap; if (!g) return; this.gap = null; this.lines = this.lines.filter((x) => x.n >= g.before); }
  /** over when a reading that began after this was asked is over, however it ended */
  #read(what: 'after' | 'whole'): Promise<void> { if (this.#ask !== 'whole') this.#ask = what; const over = new Promise<void>((ok) => this.#waits.push(ok)); if (!this.#busy) void this.#reading(); return over; }
  async #reading(): Promise<void> {
    this.#busy = true;
    while (this.#ask && !this.gone) {
      const waits = this.#waits.splice(0), last = this.lines.at(-1)?.n ?? 0, whole = this.#ask === 'whole' || this.#owed || !this.room; this.#ask = ''; const n = ++this.#reads, turn = ++this.#asked, presses = this.#presses;
      try {
        const a = await roomApi.open(this.id, whole ? { limit: PAGE } : { after: last, limit: PAGE }), first = a.lines[0]?.n ?? 0; if (whole ? a.lines.length < PAGE : !last) this.#top = first;
        // (away for longer than a page: the lines between are read on from the last one held, before the end is shown)
        if (whole && last && first > last + 1) { for (let from = last; from < first - 1;) { const gap = await roomApi.open(this.id, { after: from, limit: 200 }); if (!gap.lines.length) break; this.#lines(gap.lines); this.#sums(gap.requests); from = gap.lines.at(-1)!.n; } }
        this.#take(a, turn, presses !== this.#presses); this.error = ''; if (whole) this.#owed = false;
        // (a message that has left the outbox before this reading began: its line is here now, or it does not come)
        if (this.#pale.some((p) => p.left !== undefined && p.left < n)) { this.#pale = this.#pale.filter((p) => !(p.left !== undefined && p.left < n)); this.#note(); }
        if (!this.#ask && ((!whole && a.lines.length >= PAGE) || presses !== this.#presses)) this.#ask = 'after';
      // (what was asked for while this one was on its way — the socket is back — is read all the same)
      } catch (e) { if (this.#isGone(e)) this.#lost(); else { this.error = roomRefusal(e); this.#owed ||= whole; } }
      if (this.#left.length && this.room) void this.#sync();
      for (const over of waits) over();
    }
    this.#busy = false; for (const over of this.#waits.splice(0)) over();
  }
  /** Any answer about the room. One that is older than what is shown — asked before it and made no later —, or was put together before the owner's last press was answered, brings its new lines alone: false */
  #take(a: RoomNow & Partial<RoomOpen>, turn: number, stale = false): boolean {
    if (a.lines) this.#lines(a.lines); if (a.requests) this.#sums(a.requests); if (stale || (turn < this.#took && a.now <= this.#at)) return false;
    this.#took = Math.max(turn, this.#took); this.#at = a.now; if (!this.room && a.lines?.length) this.news = a.read; this.room = a.room; this.live = a.live; if (a.members) this.members = a.members; if (a.live.request) this.#sums([a.live.request]); rooms.take(a.room);
    // (the runs that have ended quietly meanwhile; the instructions stand in a room that was opened, not in the answer to a press)
    const top = !this.older; this.lines = settleRuns(this.lines, a.live); if (top) this.#top = this.lines[0]?.n ?? 0; if (a.about_at !== undefined) { this.about = a.about ?? ''; this.about_at = a.about_at; this.anew = a.anew ?? 0; }
    // (`now` is a whole second, cut off: the greatest difference seen is the nearest to the true one; one that has moved by more is another clock)
    const s = a.now - Date.now() / 1000; if (!this.#known || s > this.skew || s < this.skew - 1.5) { this.skew = s; this.#known = true; } return true;
  }
  /** A page of the feed takes the place of what is held between its first line and its last: a line that is not in it was folded away meanwhile */
  #lines(l: RoomLine[]) {
    if (!l.length) return; const last = this.lines.at(-1)?.n ?? 0, from = l[0].n, to = l.at(-1)!.n; if (from > last) { this.lines = [...this.lines, ...l]; return; }
    this.lines = [...this.lines.filter((x) => x.n < from), ...l, ...this.lines.filter((x) => x.n > to)];
  }
  #sums(q: RoomReq[]) { if (q.length) this.requests = { ...this.requests, ...Object.fromEntries(q.map((x) => [x.id, x])) }; }
  /** The page above; false — it did not come: `quiet` — and nobody is told, he only scrolled */
  async readOlder(quiet = false): Promise<boolean> {
    if (this.loadingOlder || !this.older) return false; this.loadingOlder = true;
    try { const a = await roomApi.open(this.id, { before: this.lines[0].n, limit: PAGE }); this.#sums(a.requests); this.#lines(a.lines); if (a.lines.length < PAGE) this.#top = this.lines[0].n; return a.lines.length > 0; }
    catch (e) { if (this.#isGone(e)) this.#lost(); else if (!quiet) toast(roomRefusal(e), 'bad'); return false; } finally { this.loadingOlder = false; }
  }
  /** (a bare 404 is a service that knows no rooms: no word about this one) */
  #isGone = (e: unknown) => (e as { why?: string } | null)?.why === 'gone';
  /** (opened once more by an old address it is asked for anew) */
  #lost() {
    if (this.gone) return; this.gone = true; open.delete(this.id);
    // (deleted here: he is out of it before the list is without it, whichever comes first, the answer or the word of the hub — a room that goes while it is open is told as one somebody else has deleted)
    if (this.removed) leaveRoom(this.id); rooms.drop(this.id); letGo(this.id);
  }

  // ---------- presses
  /** ■ of one bot, or of the whole room. (An answer that says nothing — what is shown was asked for after the press — leaves it as pressed until a reading says how it is; "Continue" too) */
  async stop(bot = ''): Promise<void> {
    if (this.halting.has(bot)) return; this.halting = new Set([...this.halting, bot]); this.#presses++;
    try { const turn = ++this.#asked, a = await roomApi.stop(this.id, bot || undefined); this.#presses++; if (!this.#take(a, turn)) await this.#read('after'); } catch (e) { this.#refused(e); } finally { this.halting = new Set([...this.halting].filter((x) => x !== bot)); }
  }
  /** "Continue", for the request that is on the screen */
  async goOn(): Promise<void> {
    const q = this.live?.request; if (!q || this.going) return; this.going = q.id; this.#presses++;
    try { const turn = ++this.#asked, a = await roomApi.goOn(this.id, q.id); this.#presses++; if (!this.#take(a, turn)) await this.#read('after'); } catch (e) { this.#refused(e, (e as { why?: string }).why === 'late'); } finally { this.going = 0; }
  }
  /** The switch, the lead, the day limit: shown at once, saved one after another, the last word of each. '' — saved; else why not, and the former state is back */
  save(b: Change): Promise<string> { this.wants = { ...this.wants, ...b }; this.#presses++; return (this.#saving ??= this.#save().finally(() => { this.#saving = null; })); }
  async #save(): Promise<string> {
    while (Object.keys(this.wants).length) {
      const b = this.wants; try { const row = await this.#next(() => roomApi.save(this.id, b)); this.#presses++; this.#saved(row); if (b.day_usd !== undefined && this.live) this.live = { ...this.live, today: { ...this.live.today, limit_usd: b.day_usd } }; this.wants = Object.fromEntries(Object.entries(this.wants).filter(([k, v]) => b[k as keyof Change] !== v)); }
      catch (e) { this.wants = {}; if (this.#isGone(e)) { this.#lost(); return ''; } void this.#read('after'); return roomRefusal(e); }
    }
    return '';
  }
  get saving(): boolean { return this.wants.everyone !== undefined; }
  #next<T>(go: () => Promise<T>): Promise<T> { const p = this.#last.then(go); this.#last = p.catch(() => {}); return p; }
  /** (a service put back to one from before answers with the bare row) */
  #saved(row: RoomRow | RoomSaved) { this.room = row; rooms.take(row); if ('about_at' in row) { this.about = row.about; this.about_at = row.about_at; this.anew = row.anew; } }
  /** A press of "Room": a bot in or out, the name, the instructions. Shown at once — in the list of the rooms too —, sent in its turn and by itself: "Remove" and
   *  "Bring back" joined into one would be nothing. '' — it is done; else why not, and what was there is there again */
  change(b: RoomChange): Promise<string> {
    this.ways = [...this.ways, b]; this.#presses++; if (this.shown) rooms.take(this.shown);
    return this.#follow(async () => {
      let no = '', gone = false;
      try { this.#saved(await this.#next(() => roomApi.save(this.id, b))); }
      catch (e) { const said = roomNo(e); gone = this.#isGone(e); no = roomRefusal(e, (id) => this.bot(id).name); if (said?.why === 'about') { this.about = said.about; this.about_at = said.about_at; } }
      this.#presses++; this.ways = this.ways.filter((x) => x !== b); if (gone) { this.#lost(); return no; } if (this.shown) rooms.take(this.shown); void this.#read('after'); return no;
    });
  }
  /** "Start over", behind the changes that are on their way: the bots forget the talk, the feed stays, its divider at the end. '' — it is so, by this press or by another device's; else why not */
  beginAnew(): Promise<string> {
    return this.#follow(async () => {
      this.#presses++; try { const turn = ++this.#asked, a = await this.#next(() => roomApi.anew(this.id, this.lines.at(-1)?.n ?? 0)); this.#presses++; this.latest(); if (!this.#take(a, turn)) await this.#read('after'); this.goal = { n: 0 }; return ''; }
      catch (e) { this.#presses++; if (this.#isGone(e)) this.#lost(); else if ((e as { why?: string }).why === 'late') { this.#refused(e, true); this.goal = { n: 0 }; return ''; } return roomRefusal(e); }
    });
  }
  /** a change that a message written after it waits for */
  #follow(go: () => Promise<string>): Promise<string> { const p = go(); this.#under.add(p); void p.finally(() => this.#under.delete(p)); return p; }
  /** The changes of the room that are on their way, for a message written behind them (`#put`): '' — they went, or there are none; else why not. All of them wait here: a message may not overtake "Add" */
  async #settled(): Promise<string> { return (await Promise.all([...this.#under, this.#saving ?? ''])).findLast((x) => x) ?? ''; }
  /** '' — it is deleted; else why not */
  async remove(): Promise<string> {
    this.removed = true;
    try { await roomApi.remove(this.id); } catch (e) { if (!this.#isGone(e) && !this.gone) { this.removed = false; return roomRefusal(e); } }
    this.forget(); this.#lost(); return '';
  }
  /** The room is no more: what was not sent leaves the outbox; the texts, for the owner to copy — with what he was writing */
  forget(): string[] { const texts = [...this.#left, ...this.unsent.filter((p) => p.state !== 'dropped')].map((p) => p.text).concat(this.draft.text.trim()).filter(Boolean); for (const p of this.#pale) { void dropRoomMessage(p.rid); if (p.state === 'dropped') this.#let(p); } letFiles([...this.#left.flatMap((p) => p.files), ...this.draft.files], true); this.#left = []; this.#pale = []; this.draft = { text: '', files: [] }; this.#note(); letGo(this.id); return texts; }
  #refused(e: unknown, news = false) { if (this.#isGone(e)) return this.#lost(); toast(roomRefusal(e), news ? 'info' : 'bad'); void this.#read('after'); }

  // ---------- the owner's message
  /** A file is chosen: it stands in the field at once, one that does not fit — in red, with the reason —, and its bytes are kept on this device until its message has gone (uploads.ts `chosenOf`). `folder` — it is none, and is not sent */
  async attach(f: File, folder = false): Promise<void> { const { file, bytes } = await chosenOf({ f, folder }); this.draft.files.push(file); this.#note(); if (bytes) void keepFile(file.file, bytes); }
  /** (by its number, not by its place: the second press of a hurried finger would take the next one) */
  detach(file: string): void { const i = this.draft.files.findIndex((x) => x.file === file); if (i < 0) return; const [f] = this.draft.files.splice(i, 1); if (f.url) URL.revokeObjectURL(f.url); this.#note(); letFiles([f], true); }
  /** What this device is to keep for the room beside the text of the field (kept.ts): its files, and the messages the outbox does not have — on their way into it, or of this page alone. (Pictures in the message itself are not kept, as in a
   *  bot's own chat) */
  #note(): void { keepHeld(this.id, [...this.#left, ...this.#pale.filter((p) => p.held || p.alone)]); keepField(this.id, this.draft.files.filter((f) => !f.data)); }
  /** The app is open again: what had not reached the outbox stands in the field once more — unless it has gone all the same: the outbox has it, or the feed, once that was read (before it there is no field either) */
  #return(items: RoomItem[]): void {
    if (!this.#left.length || !this.room) return; const there = new Set([...items.map((x) => x.room?.rid ?? x.id), ...this.lines.map((l) => (l.kind === 'owner' ? l.rid : ''))]), l = this.#left.filter((x) => !there.has(x.rid)); this.#left = [];
    // (shut between the two records: the text of the field is the message's own, and so are its files)
    if (l.length) { this.draft.text = [...l.map((x) => x.text).filter((x) => x !== this.draft.text.trim()), this.draft.text].filter((x) => x.trim()).join('\n\n'); const own = l.flatMap((x) => x.files); this.draft.files = [...own.map(inField), ...this.draft.files.filter((f) => !own.some((x) => x.file === f.file))]; }
    keep(this.id, { text: this.draft.text }); this.#note(); void this.#look();
  }
  /** The files that stand in the field again — after a reload, out of a message —: one whose bytes the browser has thrown away stands in red */
  async #look(): Promise<void> {
    for (const f of [...this.draft.files]) if (!f.bad && !f.data && !(await hasFile(f.file))) { const x = this.draft.files.find((y) => y.file === f.file); if (x) x.bad = 'gone'; }
  }
  /** What is written goes, to those the page names as answering; false — it cannot. The field is free at once, the message stands pale in the feed */
  send(): boolean {
    const text = this.draft.text.trim(), all = $state.snapshot(this.draft.files) as Chosen[], named = namesAt(this.draft.text, this.bots), who = this.who(named);
    if (!this.shown || (!text && !all.length) || this.bare || this.unfit.why || !who.ids.length) return false;
    // (never both: a picture of the first moment, before the service was known to take files, goes as they do)
    const old = all.every((f) => f.data); if (!old) for (const f of all) if (f.data) void keepFile(f.file, bytesOf(f));
    const own: Files = old ? all.map(({ mime, data }) => ({ mime, data })) : all.map(({ file, name, mime, size, shown, have }) => ({ file, name, mime, size, shown, have })), b: Written = { rid: randomKey(), text, files: own, to: named.to, all: named.all, shown: who.ids }; this.said = null;
    this.#pale = [...this.#pale, { rid: b.rid, text, at: this.now, own, pictures: pictures(own).map(address), files: sent(own), state: 'sending', why: '', words: '', no: null, held: true }]; for (const f of all) if (f.url) URL.revokeObjectURL(f.url); this.draft = { text: '', files: [] }; this.#note();
    void this.#put(b); return true;
  }
  /** (the switch and the lead that are being saved go first: the service counts by them who answers) */
  async #put(b: Written) {
    const no = await this.#settled(); if (this.gone) return letFiles(sent(b.files), true);
    // (taken back before it was in the outbox)
    if (!this.#pale.some((p) => p.rid === b.rid && p.state !== 'dropped')) return;
    if (no && !same(this.who(b).ids, b.shown)) { this.#back(b.rid, b.text, b.files, { words: no, to: '' }); return; }
    let kept = true; try { kept = await putRoomMessage(this.shown?.workspace ?? '', this.id, b); } catch (e) { this.#back(b.rid, b.text, b.files, { words: msg(e), to: '' }); return; }
    // (the room went away meanwhile: the text was given back with the others)
    if (this.gone) return dropRoomMessage(b.rid); this.#free(b.rid, !kept); await this.#sync();
  }
  #free(rid: string, alone: boolean) { this.#pale = this.#pale.map((p) => (p.rid === rid && p.held ? { ...p, held: false, alone } : p)); this.#note(); }
  /** the message is in the field again, with its files, unless something else is being written there: then it stays under its place */
  #back(rid: string, text: string, files: Files, said: Said): boolean {
    if (!this.#on || this.draft.text.trim() || this.draft.files.length) { this.#pale = this.#pale.map((p) => (p.rid === rid ? { ...p, held: false, alone: true, state: 'refused', words: said.words } : p)); this.#note(); return false; }
    this.#pale = this.#pale.filter((p) => p.rid !== rid); this.draft = { text, files: attached(files) }; this.said = said; keep(this.id, { text }); this.#note(); void this.#look(); return true;
  }
  /** "Retry" under the same `rid`, to those who answer now */
  again(rid: string): void {
    const p = this.#pale.find((x) => x.rid === rid); if (!p) return; const named = namesAt(p.text, this.bots), b = { to: named.to, all: named.all, shown: this.who(named).ids }; this.said = null;
    this.#pale = this.#pale.map((x) => (x.rid === rid ? { ...x, state: 'sending', why: '', words: '', no: null, held: true } : x)); this.#note(); void this.#again(p, b);
  }
  async #again(p: { rid: string; text: string; own: Files }, b: Pick<SayBody, 'to' | 'all' | 'shown'>) {
    let kept = true;
    try { if (await roomMessages(this.id).then((l) => l.some((x) => x.room?.rid === p.rid), () => false)) await againRoomMessage(p.rid, b); else kept = await putRoomMessage(this.shown?.workspace ?? '', this.id, { rid: p.rid, text: p.text, files: p.own, ...b }); }
    catch (e) { this.#pale = this.#pale.map((x) => (x.rid === p.rid ? { ...x, held: false, alone: true, state: 'refused', words: msg(e) } : x)); this.#note(); return; }
    this.#free(p.rid, !kept); await this.#sync();
  }
  /** "Remove": it goes no further. For a while it stands in its place still and can be brought back: a slip of the finger costs nothing, and the next message does not come under its second press. Its files are on the device until then */
  drop(rid: string): void {
    const p = this.#pale.find((x) => x.rid === rid); if (!p || p.state === 'dropped') return;
    if (data.knows('room_files') !== true) { this.#pale = this.#pale.filter((x) => x !== p); this.#note(); void dropRoomMessage(rid); return; }
    this.#pale = this.#pale.map((x) => (x.rid === rid ? { ...x, state: 'dropped', held: false, alone: false, left: undefined } : x)); this.#note(); void dropRoomMessage(rid, true);
    setTimeout(() => { const x = this.#pale.find((y) => y.rid === rid && y.state === 'dropped'); if (x) { this.#pale = this.#pale.filter((y) => y !== x); this.#let(x); } }, UNDO);
  }
  /** (the host is told of all of them: the answer of a first piece may have been lost) */
  #let(p: { own: Files }) { letFiles(sent(p.own).map((f) => ({ ...f, have: 1 })), true); }
  /** "Bring back": on its way again, behind what was written since; how much of its files is there already the host is asked (`have` is not
  nothing) */
  bring(rid: string): void {
    const p = this.#pale.find((x) => x.rid === rid && x.state === 'dropped'); if (!p) return; const own = sent(p.own).map((f) => ({ ...f, have: Math.min(f.size - 1, Math.max(1, f.have)) }));
    this.#pale = [...this.#pale.filter((x) => x !== p), own.length ? { ...p, own, files: own } : p]; this.again(rid);
  }
  /** The outbox has changed. What was read before another reading of it had begun is not looked at any more */
  async #sync() {
    const turn = ++this.#syncs; let items: RoomItem[]; try { items = await roomMessages(this.id); } catch { return; } if (turn !== this.#syncs) return;
    const of = new Map(items.map((x) => [x.room?.rid ?? x.id, x])), was = new Map(this.#pale.map((p) => [p.rid, p])); let left = false;
    // (they go one behind another: what was written after one that waits for the network waits with it)
    const waits = items.findIndex((x) => x.sending === 0 && !x.why), after = new Set(waits < 0 ? [] : items.slice(waits).filter((x) => !x.sending).map((x) => x.id));
    const heavy = items.findIndex((x) => !x.why && sent(x.room?.files ?? []).some((f) => f.have < f.size)), behind = new Set(heavy < 0 ? [] : items.slice(heavy + 1).map((x) => x.id));
    const say = (x: RoomItem): Pick<Unsent, 'state' | 'why' | 'words' | 'no' | 'behind'> => (x.why ? { state: 'refused', behind: false, why: x.why, words: roomRefusal(Object.assign(new Error(x.error ?? ''), { why: x.why, body: { workspace: this.shown?.workspace, max: ROOM_SIZE.text, ...x.no } })), no: x.no ?? null } : { state: after.has(x.id) ? 'offline' : 'sending', behind: behind.has(x.id), why: '', words: '', no: null });
    const own = (x: RoomItem): Pick<Unsent, 'files'> & { own: Files } => ({ own: x.room?.files ?? [], files: sent(x.room?.files ?? []) });
    this.#pale = [
      // (one that has left the outbox at its answer stays until a reading has its line, or it would be gone for a moment)
      ...this.#pale.map((p) => { if (p.held || p.state === 'dropped') return p; const x = of.get(p.rid); if (x) return { ...p, ...say(x), ...own(x), left: undefined }; if (p.state === 'refused' || p.left !== undefined) return p; left = true; return { ...p, left: this.#reads }; }),
      ...items.filter((x) => !was.has(x.room?.rid ?? x.id)).map((x) => ({ rid: x.room?.rid ?? x.id, text: x.text, at: x.at > 1e11 ? x.at / 1000 : x.at, pictures: pictures(x.room?.files ?? []).map(address), ...own(x), ...say(x) })),
    ];
    if (left) void this.#read('after'); this.#return(items);
    // (the app was shut in the moment a message went from the field into the outbox: its files are there, not in both)
    if (this.#filled) { this.#filled = false; const theirs = items.flatMap((x) => sent(x.room?.files ?? []).map((f) => f.file)); if (this.draft.files.some((f) => theirs.includes(f.file))) { this.draft.files = this.draft.files.filter((f) => !theirs.includes(f.file)); this.#note(); } }
    // (refused while it was looked at: what can be put right comes back into the field)
    for (const p of this.#pale) {
      if (p.state !== 'refused' || !p.why || was.get(p.rid)?.state === 'refused' || !was.has(p.rid)) continue;
      if (p.why === 'gone') return this.#lost(); if (p.why === 'changed') void this.#read('after');
      if (MENDS.includes(p.why) && this.#back(p.rid, p.text, p.own, { words: p.words, to: p.why === 'spending' ? 'models' : '' })) void dropRoomMessage(p.rid, true);
    }
  }
}
const open = new Map<string, OpenRoom>(); let tidied = false;
/** (what this device keeps of rooms that are no more goes the first time a room is opened and the list is there) */
export const roomOf = (id: string): OpenRoom => { if (!tidied && rooms.list) { tidied = true; keepOnly([id, ...rooms.list.map((x) => x.id)]); } let r = open.get(id); if (!r) open.set(id, (r = lasting(() => new OpenRoom(id)))); return r; };
textsOf.ask = (id) => open.get(id)?.forget() ?? [];
