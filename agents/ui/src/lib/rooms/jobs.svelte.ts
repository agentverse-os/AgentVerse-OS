// "Schedule": messages a room sends itself by the clock. What the view of a room, its feed and its state ask of it, and the schedule of a room as the pages over
// it have it (RoomJobs.svelte, RoomJob.svelte): what was read, what he has just pressed, what is typed and not saved. Its words are in jobsSay.ts.
//
// What is typed outlives the page, the room and the app (this device keeps it, beside the draft of the room: kept.ts); it goes when it is saved, with "Cancel",
// with its job and its room, and with everything of the owner's when he signs out.
//
// The list is read when its page is opened, and again at a frame of the room, once a second at most; with it the past runs of the job that is open. A reading that was on its way while a press was answered may have been put together
// before it: it is done over.
import { data, hubTaps } from '../state.svelte';
import { t } from '../i18n';
import { insist, randomKey, unheard, type Refused } from '../flowsLite';
import { lasting } from '../lasting.svelte';
import { forgetting } from '../ownerData';
import { rooms } from '../rooms.svelte';
import { toasts } from '../toast.svelte';
import { ROOM_SIZE, roomApi, roomNo, type Asks, type JobChange, type NewJob, type RoomJob, type RoomJobs, type RoomLine, type RoomLive, type RoomRun } from '../roomsLite';

/** the service has this part: nothing of it is drawn before */
export const hasJobs = (): boolean => data.knows('room_jobs') === true;
/** The pages that lie over a room (page.svelte.ts): `jobs` — the list, `job:new` — the form of a new one, `job:<id>` — one of them; no such page while the part is not there */
export const isJobs = (at: string): boolean => hasJobs() && /^(?:jobs|job:(?:new|\d{1,15}))$/.test(at);
/** A run that ended quietly changes lines the page has: one of `live.hid` goes, one of `live.quiet` turns grey. Asked at every answer; the same array when nothing has changed */
export function settleRuns(lines: RoomLine[], live: RoomLive): RoomLine[] {
  const hid = new Set(live.hid ?? []), quiet = new Map((live.quiet ?? []).map((q) => [q.n, q])); let changed = false;
  const now = lines.filter((l) => !hid.has(l.n)).map((l): RoomLine => {
    const q = l.kind === 'owner' || l.kind === 'job' ? quiet.get(l.n) : undefined; if (!q || (l.kind !== 'owner' && l.kind !== 'job') || (l.quiet?.times === q.times && l.quiet.last === q.last)) return l;
    changed = true; return { ...l, quiet: { times: q.times, last: q.last } };
  });
  return changed || now.length !== lines.length ? now : lines;
}

/** one reading for all frames of so long; without the hub it is asked so often; when a new message goes until he says otherwise */
const GAP = 1000, POLL = 3000;
export const NEW = '0 9 * * *';
export type Id = number | 'new';
export type Time = { cron: string } | { at: string };
/** What is typed of a job and not saved; what is not there is as the job has it. `named` — whom the text calls by name at its start, and `before` — whom it asked until then: the name taken out, it asks them again */
export interface Typed { text?: string; asks?: Asks; time?: Time; named?: string; before?: Asks }
type Drafts = Partial<Record<Id, Typed>>;
const sameAsks = (a: Asks, b: Asks) => JSON.stringify(a) === JSON.stringify(b);
/** What of job `j` is typed anew, as the service takes it; {} — nothing */
export function changeOf(j: RoomJob, d: Typed): JobChange {
  const text = d.text?.trim(), time = d.time; if (!time) return { ...(text !== undefined && text !== j.text.trim() ? { text } : {}), ...(d.asks && j.made_by !== 'bot' && !sameAsks(d.asks, j.asks) ? { asks: d.asks } : {}) };
  return { ...changeOf(j, { ...d, time: undefined }), ...('cron' in time ? (time.cron !== j.schedule ? { schedule: time.cron } : {}) : j.schedule || time.at !== j.at_local ? { at: time.at } : {}) };
}

// ---------- what this device keeps of it
const KEY = 'agents.draft.jobs:', isAsks = (v: unknown): v is Asks => v === 'lead' || v === 'all' || (Array.isArray(v) && v.every((x) => typeof x === 'string'));
function draftsOf(room: string): Drafts {
  const out: Drafts = {}; try {
    for (const [k, v] of Object.entries((JSON.parse(localStorage.getItem(KEY + room) ?? '{}') ?? {}) as Record<string, Record<string, unknown> | null>)) {
      const id: Id = k === 'new' ? k : Number(k); if (!v || typeof v !== 'object' || (id !== 'new' && !Number.isSafeInteger(id))) continue; const time = v.time as Record<string, unknown> | undefined;
      const d: Typed = { ...(typeof v.text === 'string' ? { text: v.text } : {}), ...(isAsks(v.asks) ? { asks: v.asks } : {}), ...(typeof time?.cron === 'string' ? { time: { cron: time.cron } } : typeof time?.at === 'string' ? { time: { at: time.at } } : {}), ...(typeof v.named === 'string' ? { named: v.named } : {}), ...(isAsks(v.before) ? { before: v.before } : {}) }; if (Object.keys(d).length) out[id] = d;
    }
  } catch { /* the device keeps nothing */ } return out;
}
function keepDrafts(room: string, d: Drafts) { try { if (forgetting()) return; if (Object.keys(d).length) localStorage.setItem(KEY + room, JSON.stringify(d)); else localStorage.removeItem(KEY + room); } catch { /* as above */ } }

export class Schedule {
  list = $state.raw<RoomJobs | null>(null);
  /** it was read since its page was opened: only then is a job that is not in it no more, and an empty one empty */
  fresh = $state(false);
  /** why the last reading failed: what was read before stays */
  error = $state('');
  runs = $state.raw<Record<number, RoomRun[]>>({});
  typed = $state.raw<Drafts>({});
  /** the switches as he has pressed them, until the service has answered; those that have not turned: how he wanted them, and why not — until the next press */
  #wants = $state.raw<Record<number, boolean>>({});
  stuck = $state.raw<Record<number, { on: boolean; why: string }>>({});
  /** the number of the message he has set last; the word on the screen that something was left unsaved, by its toast */
  added = 0; #left: { id: Id; toast: number } | null = null;
  #turning = new Map<number, Promise<unknown>>(); #open: number | null = null; #going: Promise<void> | null = null; #again = false; #began = 0; #presses = 0; #timer: ReturnType<typeof setTimeout> | undefined; #keys = new Map<string, string>();
  constructor(readonly room: string) { this.typed = draftsOf(room); }

  // ---------- what is shown
  get jobs(): RoomJob[] { const w = this.#wants; return (this.list?.jobs ?? []).map((j) => (w[j.id] === undefined ? j : { ...j, enabled: w[j.id] })); }
  one(id: Id | null): RoomJob | null { return typeof id === 'number' ? this.jobs.find((j) => j.id === id) ?? null : null; }
  /** those that are over take no place */
  get full(): boolean { return !!this.list && this.list.jobs.filter((j) => !j.done).length >= this.list.limits.jobs; }
  get most(): number { return this.list?.limits.text ?? ROOM_SIZE.job; }
  /** what is typed in the form of `id` now; null — nothing is */
  type(id: Id, v: Typed | null): void { const { [id]: _was, ...rest } = this.typed; this.typed = v && Object.keys(v).length ? { ...rest, [id]: v } : rest; keepDrafts(this.room, this.typed); }
  /** something is typed for `id` that the service does not have */
  unsaved(id: Id): boolean { const d = this.typed[id]; if (!d) return false; if (id === 'new') return !!d.text?.trim(); const j = this.one(id); return !!j && Object.keys(changeOf(j, d)).length > 0; }
  /** The page of `id` was left with that in it: `toast` — the word that says so, with its button. It is taken away when the page is opened again */
  left(id: Id, toast: number): void { this.#left = { id, toast }; }
  back(id: Id): void { if (this.#left?.id === id) { toasts.drop(this.#left.toast); this.#left = null; } }
  /** "Save" of what is typed for `id`, wherever it is pressed: '' — the service has it as he has written it */
  async keep(id: Id): Promise<string> {
    const d = this.typed[id] ?? {}, time: Time = d.time ?? { cron: NEW }; if (id === 'new') return this.add({ text: (d.text ?? '').trim(), asks: d.asks ?? 'lead', ...('cron' in time ? { schedule: time.cron } : { at: time.at }) });
    const j = this.one(id), b = j ? changeOf(j, d) : {}; return Object.keys(b).length ? this.change(id, b) : '';
  }

  // ---------- reading
  /** Its page is on the screen. Returns the way out */
  mount(): () => void {
    const tap = (m: Record<string, unknown>) => { if (m.kind === 'bot_room' && m.room === this.room && m.n !== null) this.#soon(); else if (m.kind === 'hub_open' || (m.kind === 'workspaces' && m.lagged === true)) void this.read(); }, poll = setInterval(() => { if (!data.hubLive) void this.read(); }, POLL);
    this.fresh = false; hubTaps.add(tap); void this.read(); return () => { hubTaps.delete(tap); clearInterval(poll); clearTimeout(this.#timer); this.#timer = undefined; };
  }
  /** the job that is open: its past runs are read with the list */
  look(job: number | null): void { if (this.#open === job) return; this.#open = job; if (job !== null) void this.read(); }
  #soon() { if (this.#timer !== undefined) return; this.#timer = setTimeout(() => { this.#timer = undefined; void this.read(); }, Math.max(0, this.#began + GAP - Date.now())); }
  /** one at a time; whoever asks meanwhile waits for one more, begun after he asked */
  read(): Promise<void> { if (this.#going) { this.#again = true; return this.#going; } return (this.#going = this.#read().finally(() => { this.#going = null; })); }
  async #read(): Promise<void> {
    do {
      this.#again = false; this.#began = Date.now(); const job = this.#open, presses = this.#presses, [list, runs] = await Promise.allSettled([roomApi.jobs(this.room), job === null ? null : roomApi.jobRuns(this.room, job)]);
      if (presses !== this.#presses) { this.#again = true; continue; }
      if (list.status === 'fulfilled') { this.list = list.value; this.fresh = true; this.error = ''; this.#prune(list.value.jobs); } else this.error = unheard(list.reason) ? t('rm.j.lost') : this.why(list.reason);
      if (job !== null && runs.status === 'fulfilled' && runs.value) this.runs = { ...this.runs, [job]: runs.value.runs };
    } while (this.#again);
  }
  /** what was typed for a job that is no more goes with it */
  #prune(l: RoomJob[]) { for (const k of Object.keys(this.typed)) if (k !== 'new' && !l.some((j) => j.id === Number(k))) this.type(Number(k), null); }
  /** (its words need the names of the room's bots: whoever shows it gives them) */
  why: (e: unknown) => string = (e) => (e instanceof Error ? e.message : String(e));

  // ---------- presses. Each gives '' — it was done — or why not; `lost` — the words for one nobody has answered: he is to know what of it is so
  async #press<T>(lost: string, ask: () => Promise<T>, done: (v: T) => void, gone: () => void = () => {}, again?: (e: Refused) => T | null): Promise<string> {
    this.#presses++;
    try { const v = await insist(ask, again); this.#presses++; done(v); return ''; }
    catch (e) { this.#presses++; const no = roomNo(e); if (no?.why === 'gone_job') gone(); else if (no?.why === 'job' && 'job' in no) this.#put(no.job); void this.read(); return unheard(e) ? t(lost) : this.why(e); }
  }
  #put(j: RoomJob) { if (!this.list) return void this.read(); const l = this.list.jobs, there = l.some((x) => x.id === j.id); this.list = { ...this.list, jobs: there ? l.map((x) => (x.id === j.id ? j : x)) : [...l, j] }; }
  #drop(id: number) { if (this.list) this.list = { ...this.list, jobs: this.list.jobs.filter((x) => x.id !== id) }; this.type(id, null); }
  /** The same press sent again is the same job, the same run: a key stands for what was pressed until the service has answered. (An answer that was lost may have been a yes) */
  #key(of: string): string { let k = this.#keys.get(of); if (!k) this.#keys.set(of, (k = randomKey())); return k; }
  async add(b: Omit<NewJob, 'rid'>): Promise<string> {
    const of = JSON.stringify(b), rid = this.#key(of); return this.#press('rm.j.lostSave', () => roomApi.jobAdd(this.room, { ...b, rid }), (j) => { this.#keys.delete(of); this.#put(j); this.added = j.id; this.type('new', null); });
  }
  async change(id: number, b: JobChange): Promise<string> { return this.#press('rm.j.lostSave', () => roomApi.jobSave(this.room, id, b), (j) => { this.#put(j); this.type(id, null); }, () => this.#drop(id)); }
  /** "Delete"; one that is gone already is deleted */
  async remove(id: number): Promise<string> { let gone = false; const no = await this.#press('rm.j.lostAny', () => roomApi.jobRemove(this.room, id), () => this.#drop(id), () => { gone = true; this.#drop(id); }); return gone ? '' : no; }
  /** "Run now": `line` — the run's in the feed */
  async run(id: number): Promise<{ no: string; line: number }> {
    const of = `run ${id}`, key = this.#key(of); let line = 0, heard = false;
    const no = await this.#press('rm.j.lostRun', async () => { try { return await roomApi.jobRun(this.room, id, key); } catch (e) { heard = roomNo(e) !== null; throw e; } }, (j) => { heard = true; line = j.last?.line ?? 0; this.#put(j); }, () => this.#drop(id)); if (heard) this.#keys.delete(of); return { no, line };
  }
  /** The switch: shown at once, the last press is the one that holds; refused, it is as it was, and `stuck` says why */
  turn(id: number, on: boolean): Promise<string> { const { [id]: _no, ...stuck } = this.stuck; this.stuck = stuck; this.#wants = { ...this.#wants, [id]: on }; const was = this.#turning.get(id) as Promise<string> | undefined; if (was) return was; const go = this.#turn(id).finally(() => { this.#turning.delete(id); }); this.#turning.set(id, go); return go; }
  async #turn(id: number): Promise<string> {
    for (;;) { const on = this.#wants[id], no = await this.#press('rm.j.lost', () => roomApi.jobSave(this.room, id, { enabled: on }), (j) => this.#put(j), () => this.#drop(id)); if (!no && this.#wants[id] !== on) continue; const { [id]: _was, ...rest } = this.#wants; this.#wants = rest; if (no && this.one(id)) this.stuck = { ...this.stuck, [id]: { on, why: no } }; return no; }
  }
}
const open = new Map<string, Schedule>(); let tidied = false;
/** (what this device keeps of rooms that are no more goes the first time the list of the rooms is there: open.svelte.ts `roomOf`) */
function tidy() { if (tidied || !rooms.list) return; tidied = true; const there = rooms.list.map((x) => x.id); try { for (const k of Object.keys(localStorage)) if (k.startsWith(KEY) && !there.includes(k.slice(KEY.length))) localStorage.removeItem(k); } catch { /* as above */ } }
/** One for a room, kept while the app is: its page stands at once with what was read last, and what was typed in a form that was left is there again */
export const scheduleOf = (room: string): Schedule => { let s = open.get(room); if (!s) { tidy(); open.set(room, (s = lasting(() => new Schedule(room)))); } return s; };
