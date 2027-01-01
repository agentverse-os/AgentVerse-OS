// The jobs of a bot: the owner's routes of them (agents botjobs.rs `list`, `create`, `update`, `remove`, `run_now`, `runs`), every answer read
// within bounds — the names, the texts and the answers are the bot's words —, and their words for the owner. A module of its own next to api.ts
// (which gives its `own` out).
//
// The screens show the jobs only with a service that names `bot_jobs` in its health (`data.knows`) and a workspace whose agent knows the runs
// of the jobs (`bot_jobs` of its adapter, botJobsLite.ts `jobsOn`); how a run's turn ended — with an agent that says it (`bot_inbox_ends`): an
// older one leaves a run "delivered", never "unknown".
//
// The module is the block's (BotJobs.svelte and what it shows), a chunk of its own with it; what of the jobs the main chunk needs — the line of
// a bot, the levels of the adapter, the signing of a webhook, the loading of the block — is botJobsLite.ts. The block's words come with it:
// added to the dictionaries here, before the block draws anything.
import { own, plainId, type CronForm } from './api';
import { t, lang, addMessages } from './i18n';
import { JOB_WORDS } from './i18n/said';
import { msOf } from './botJobsLite';
import { rooms } from './rooms.svelte';
import { data } from './state.svelte';
import words from './i18n/lazy/jobs';
addMessages(words);

// ---- the routes
/** What the owner's form sends (botjobs.rs `asked` of the owner): the name, the text, a schedule — cron of the owner's clock — or a term —
 *  `YYYY-MM-DD HH:MM` of the owner's clock —, where the result of its runs goes, whether it is on. An edit sends what changed alone: a
 *  schedule or a term sent again starts the job anew (a term that fired would be refused as past) */
export interface JobBody { name?: string; text?: string; schedule?: string; at?: string; result_to?: ResultTo; enabled?: boolean }
export type ResultTo = 'chat' | 'channels' | 'none';
export const RESULT_TO: readonly ResultTo[] = ['chat', 'channels', 'none'];
const jobsPath = (bot: string) => `/bots/${encodeURIComponent(bot)}/jobs`;
export const jobsApi = {
  list: (bot: string) => own<unknown>('GET', jobsPath(bot)),
  create: (bot: string, body: JobBody) => own<unknown>('POST', jobsPath(bot), body),
  update: (bot: string, job: number, body: JobBody) => own<unknown>('PUT', `${jobsPath(bot)}/${job}`, body),
  remove: (bot: string, job: number) => own<void>('DELETE', `${jobsPath(bot)}/${job}`),
  /** "Run now": the run, or 409 `{error, kind}` */
  run: (bot: string, job: number) => own<unknown>('POST', `${jobsPath(bot)}/${job}/run`, {}),
  runs: (bot: string, job: number) => own<unknown>('GET', `${jobsPath(bot)}/${job}/runs`),
};

// ---- the answers, within bounds (a moment — botJobsLite.ts `msOf`)
const str = (v: unknown, max: number): string | null => (typeof v === 'string' ? v.slice(0, max) : null);
/** one line of the bot's words: no control characters or separators of lines, cut */
const line = (v: unknown, max: number): string | null => { const s = str(v, max * 2); return s == null ? null : s.replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g, ' ').replace(/\s+/g, ' ').trim().slice(0, max) || null; };
/** a word of the API: a class, a state, an outcome */
const word = (v: unknown): string | null => (typeof v === 'string' && /^[a-z_]{1,40}$/.test(v) ? v : null);
/** …of a run: one that has become a message of a room has got through (`posted`: how it ended stands in the room) */
const stateOf = (v: unknown): string => { const s = word(v); return s === 'posted' ? 'delivered' : s ?? 'unknown'; };
const count = (v: unknown): number | null => (typeof v === 'number' && Number.isSafeInteger(v) && v >= 0 ? v : null);
/** `YYYY-MM-DD HH:MM` of the owner's clock */
const LOCAL = /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/;
const local = (v: unknown): string | null => (typeof v === 'string' && LOCAL.test(v) ? v : null);
/** a zone of the tz database */
const zoneOf = (v: unknown): string | null => (typeof v === 'string' && /^[A-Za-z][A-Za-z0-9_+\-/]{0,63}$/.test(v) ? v : null);
function formOf(v: unknown): CronForm | null {
  if (!v || typeof v !== 'object') return null; const o = v as Record<string, unknown>; const n = (x: unknown, max: number) => (typeof x === 'number' && Number.isInteger(x) && x >= 0 && x <= max ? x : null);
  if (o.kind === 'daily' || o.kind === 'weekdays' || o.kind === 'weekend') { const h = n(o.hour, 23), m = n(o.minute, 59); return h != null && m != null ? { kind: o.kind, hour: h, minute: m } : null; }
  if (o.kind === 'hourly') { const m = n(o.minute, 59); return m != null ? { kind: 'hourly', minute: m } : null; }
  if (o.kind === 'every_minutes' || o.kind === 'every_hours') { const k = n(o.n, 1440); return k ? { kind: o.kind, n: k } : null; }
  return null;
}

/** The last run of a job, as its record says it: what came of it, its class; how its turn ended, when, the start of its answer */
export interface JobLast { run: number; status: string; kind: string | null; at: number | null; turn: string | null; turnAt: number | null; said: string | null }
/** A job (botjobs.rs `public`): `next` — when it runs next (ms; null — off, done, or later than the 60 days the service looks ahead),
 *  `nextLocal` — the same on the owner's clock; a schedule with its form, or a term (`at`, `atLocal`) */
export interface Job { id: number; madeBy: 'bot' | 'owner'; chat: string | null; /** set in a room of the bots: it runs there, and what the service calls it; '' — in a chat of the bot */ room: string; roomName: string; bot: string; name: string; text: string; enabled: boolean; done: boolean; moved: boolean; resultTo: ResultTo;
  next: number | null; nextLocal: string | null; schedule: string | null; form: CronForm | null; at: number | null; atLocal: string | null; last: JobLast | null }
export function jobOf(v: unknown): Job | null {
  if (!v || typeof v !== 'object') return null; const o = v as Record<string, unknown>;
  const id = typeof o.job === 'number' && Number.isSafeInteger(o.job) && o.job > 0 ? o.job : null;
  const text = str(o.text, 4000);
  if (id == null || text == null) return null;
  const schedule = typeof o.schedule === 'string' && o.schedule.length <= 120 ? o.schedule : null;
  const l = o.last && typeof o.last === 'object' ? o.last as Record<string, unknown> : null;
  const run = l ? count(l.run) : null;
  return { id, madeBy: o.made_by === 'bot' ? 'bot' : 'owner', chat: typeof o.chat === 'string' && o.chat.length <= 120 ? o.chat : null, room: plainId(o.room) ? o.room : '', roomName: line(o.room_name, 60) ?? '', bot: plainId(o.bot) ? o.bot : '', name: line(o.name, 120) ?? line(text, 80) ?? '', text,
    enabled: o.enabled !== false, done: o.done === true, moved: o.moved === true, resultTo: RESULT_TO.includes(o.result_to as ResultTo) ? o.result_to as ResultTo : 'chat',
    next: msOf(o.next), nextLocal: local(o.next_local), schedule, form: schedule ? formOf(o.schedule_form) : null, at: schedule ? null : msOf(o.at), atLocal: schedule ? null : local(o.at_local),
    last: l && run != null ? { run, status: stateOf(l.status), kind: word(l.kind), at: msOf(l.at), turn: word(l.turn), turnAt: msOf(l.turn_at), said: line(l.said, 300) } : null };
}
/** The limits (botjobs.rs `limits`): of the jobs the bot sets itself — a bot's, a workspace's; of a bot's jobs at all; how often, how far,
 *  how many runs a day of the bot's own, how long a name and a text */
export interface JobLimits { bot: number; workspace: number; jobs: number; gap: number; far: number; day: number; name: number; text: number }
const LIMITS: JobLimits = { bot: 10, workspace: 30, jobs: 50, gap: 15, far: 366, day: 48, name: 80, text: 2000 };
/** The list of a bot's jobs (`GET /bots/{id}/jobs`): the jobs, the oldest first; the owner's clock now — `now` by the service's clock and
 *  `skew` how far it is from this device's —, the zone; the limits, how many more the bot may set itself (`left`), whether the owner lets it */
export interface JobsList { jobs: Job[]; now: number; nowLocal: string | null; zone: string | null; limits: JobLimits; left: number | null; allowed: boolean | null; skew: number }
export function listOf(v: unknown): JobsList | null {
  if (!v || typeof v !== 'object') return null; const o = v as Record<string, unknown>;
  if (!Array.isArray(o.jobs)) return null;
  const now = msOf(o.now) ?? Date.now();
  const lm = o.limits && typeof o.limits === 'object' ? o.limits as Record<string, unknown> : {};
  const lim = (k: string, d: number) => { const n = count(lm[k]); return n && n <= 100_000 ? n : d; };
  return { jobs: o.jobs.slice(0, 200).map(jobOf).filter((j): j is Job => !!j), now, nowLocal: local(o.now_local), zone: zoneOf(o.zone),
    limits: { bot: lim('bot_jobs', LIMITS.bot), workspace: lim('workspace_jobs', LIMITS.workspace), jobs: lim('jobs', LIMITS.jobs), gap: lim('gap_min', LIMITS.gap), far: lim('far_days', LIMITS.far), day: lim('day_runs', LIMITS.day), name: lim('name_max', LIMITS.name), text: lim('text_max', LIMITS.text) },
    left: count(o.left), allowed: typeof o.allowed === 'boolean' ? o.allowed : null, skew: msOf(o.now) != null ? now - Date.now() : 0 };
}
/** A run of a job (`GET …/jobs/{job}/runs`, the newest first; the answer of "Run now"): for which minute or term (`due`), when, how
 *  (`schedule`, `at`, `now`), what came of it and its class, the service's words; how its turn ended, the start of its answer, what became
 *  of its line to the channels */
export interface JobRun { id: number; due: number | null; at: number | null; how: string; status: string; kind: string | null; reason: string | null; turn: string | null; said: string | null; line: string | null }
export function runOf(v: unknown): JobRun | null {
  if (!v || typeof v !== 'object') return null; const o = v as Record<string, unknown>;
  const id = count(o.id); if (id == null) return null;
  return { id, due: msOf(o.due), at: msOf(o.at), how: word(o.how) ?? 'schedule', status: stateOf(o.status), kind: word(o.kind), reason: line(o.reason, 400), turn: word(o.turn), said: line(o.said, 300), line: word(o.line) };
}
export const runsOf = (v: unknown): JobRun[] | null => {
  const o = v && typeof v === 'object' ? (v as Record<string, unknown>).runs : null;
  return Array.isArray(o) ? o.slice(0, 100).map(runOf).filter((r): r is JobRun => !!r) : null;
};

// (what the bot's record and its workspace say of the jobs — `summaryOf`, `levelOf` — is botJobsLite.ts')

// ---- the owner's clock
/** `YYYY-MM-DD HH:MM` of `ms` on the clock of `zone`; null — the zone is not one this browser knows (never called without one: that would be
 *  this device's clock) */
export function wallOf(ms: number, zone: string): string | null {
  try {
    const p = Object.fromEntries(new Intl.DateTimeFormat('en-CA', { timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }).formatToParts(new Date(ms)).map(x => [x.type, x.value]));
    return `${p.year}-${p.month}-${p.day} ${p.hour === '24' ? '00' : p.hour}:${p.minute}`;
  } catch { return null; }
}
/** The table of offsets of the owner's clock the service sends with the routines (`utc_offsets`: of the owner's zone, or of the service's own
 *  clock when none is set — routines.rs `zone_offsets`) and the zone's name (null — none set) */
export type ZoneTable = { offsets: readonly (readonly [number, number])[]; name: string | null };
/** `YYYY-MM-DD HH:MM` of `ms` on the clock the times of a list are on — one way for the line, the card, the history and the form: the owner's
 *  zone by its name; one this browser does not know, or none set (the service runs the jobs by its own clock then: routines.rs `owner_tz` →
 *  `chrono::Local`) — the service's table of offsets of that clock, or, until it is read, the offset the list says now (`now_local` against
 *  `now`). Never this device's clock */
export function wallIn(list: Pick<JobsList, 'zone' | 'now' | 'nowLocal'>, ms: number, table: ZoneTable | null): string | null {
  if (list.zone) { const w = wallOf(ms, list.zone); if (w) return w; }
  if (table && table.name === list.zone && table.offsets.length) return offsetWall(ms, table.offsets);
  if (!list.nowLocal) return null;
  // (in whole quarters of an hour: `now_local` has no seconds, and the zones of the world are whole quarters)
  const p = parts(list.nowLocal);
  return offsetWall(ms, [[0, Math.round((p.day + (p.h * 60 + p.mi) * 60_000 - list.now) / 900_000) * 15]]);
}
/** `YYYY-MM-DD HH:MM` of `ms` by the service's table of the owner's zone (`[from unix, minutes ahead of UTC]`, the routines' `utc_offsets`): what
 *  the preview of a schedule says is on the clock the service runs it by */
export function offsetWall(ms: number, offsets: readonly (readonly [number, number])[]): string {
  const s = Math.floor(ms / 1000); let off = offsets[0]?.[1] ?? 0; for (const [from, m] of offsets) if (from <= s) off = m;
  const d = new Date(ms + off * 60_000); const two = (n: number) => String(n).padStart(2, '0');
  return `${d.getUTCFullYear()}-${two(d.getUTCMonth() + 1)}-${two(d.getUTCDate())} ${two(d.getUTCHours())}:${two(d.getUTCMinutes())}`;
}
const parts = (w: string) => { const m = LOCAL.exec(w)!; return { day: Date.UTC(+m[1], +m[2] - 1, +m[3]), y: +m[1], h: +m[4], mi: +m[5] }; };
/** the time of a wall moment in the words of the language ("09:00", "9:00 AM") */
const timeWords = (w: string) => { const p = parts(w); return new Date(p.day + (p.h * 60 + p.mi) * 60_000).toLocaleTimeString(lang.locale, { hour: '2-digit', minute: '2-digit', timeZone: 'UTC' }); };
/** the date of a wall moment ("19 Dec"; another year — with it) */
const dateWords = (w: string, year: boolean) => new Date(parts(w).day).toLocaleDateString(lang.locale, { day: 'numeric', month: 'short', ...(year ? { year: 'numeric' } : {}), timeZone: 'UTC' });
/** A moment of a job in words, by the owner's clock (`wall`, and the owner's `today`): today — "today at 9:00", then "tomorrow at 9:00", within
 *  the week its day ("Mon at 9:00"), later the date */
export function wallWords(wall: string, today: string | null): string {
  const time = timeWords(wall);
  if (!today || !LOCAL.test(today)) return t('bj.at.date', { date: dateWords(wall, false), time });
  const a = parts(wall), b = parts(today); const days = Math.round((a.day - b.day) / 86_400_000);
  if (days === 0) return t('bj.at.today', { time });
  if (days === 1) return t('bj.at.tomorrow', { time });
  if (days > 1 && days < 7) return t('bj.at.week', { day: new Date(a.day).toLocaleDateString(lang.locale, { weekday: 'short', timeZone: 'UTC' }), time });
  return t('bj.at.date', { date: dateWords(wall, a.y !== b.y), time });
}
/** A moment of a run in short, by the owner's clock: today — its time, another day — the date with it (a history is a column of them) */
export function wallShort(wall: string, today: string | null): string {
  const time = timeWords(wall);
  return today && LOCAL.test(today) && wall.slice(0, 10) === today.slice(0, 10) ? time : `${dateWords(wall, !!today && wall.slice(0, 4) !== today.slice(0, 4))} ${time}`;
}
/** When a job runs next, in words: within six hours — how soon ("in 40 min", "in 2 h"), later — by the owner's clock (`wallIn`); `now` — the
 *  service's clock now (ms) */
export function nextWords(j: Job, list: Pick<JobsList, 'zone' | 'now' | 'nowLocal'>, now: number, table: ZoneTable | null): string {
  if (j.next == null) return '';
  const d = j.next - now;
  if (d < 60_000) return t('bj.next.now');
  if (d < 3_600_000) return t('bj.next.min', { n: Math.round(d / 60_000) });
  if (d < 6 * 3_600_000) { let h = Math.floor(d / 3_600_000), m = Math.round((d - h * 3_600_000) / 60_000); if (m === 60) { h++; m = 0; } return m ? t('bj.next.hm', { h, m }) : t('bj.next.h', { h }); }
  const wall = j.nextLocal ?? wallIn(list, j.next, table);
  return wall ? wallWords(wall, wallIn(list, now, table)) : '';
}

// ---- the words
/** A schedule in words by its form (the words of the routines' schedules), else as written */
export function cronWords(f: CronForm | null | undefined, expr: string): string {
  const two = (n: number) => String(n).padStart(2, '0');
  switch (f?.kind) {
    case 'daily': return t('rt.cronDaily', { t: `${two(f.hour)}:${two(f.minute)}` });
    case 'weekdays': return t('rt.cronWeekdays', { t: `${two(f.hour)}:${two(f.minute)}` });
    case 'weekend': return t('rt.cronWeekend', { t: `${two(f.hour)}:${two(f.minute)}` });
    case 'hourly': return t('rt.cronHourly', { m: two(f.minute) });
    case 'every_minutes': return t('rt.cronEveryMin', { n: f.n });
    case 'every_hours': return t('rt.cronEveryH', { n: f.n });
    default: return expr;
  }
}
/** What a job stands at with no next run (`next: null` — "never" is never said: a schedule that never fires is refused by the service):
 *  off, fired, over its term, or later than the 60 days the service looks ahead */
export function idleWords(j: Job): string {
  if (!j.enabled) return t('bj.st.off');
  if (j.done) return t(j.last?.status === 'expired' ? 'bj.st.expired' : 'bj.st.fired');
  // (set in a room, it stands while the bot is not in it, and goes on by itself once he is back)
  const room = j.room ? rooms.one(j.room) : null; if (room && j.bot && !room.bots.includes(j.bot)) return t('rm.r.not_out', { bot: data.bot(j.bot)?.name ?? '' });
  if (j.next == null && j.schedule) return t('bj.st.later');
  return '';
}
/** the tone of a run or a last run: `bad` — a failure (no red for a turn stopped or of an unknown end), `warn` — skipped or waiting */
export function toneOf(status: string, turn: string | null): '' | 'ok' | 'warn' | 'bad' {
  if (status === 'failed' || status === 'expired' || turn === 'error') return 'bad';
  if (status === 'skipped' || status === 'waiting') return 'warn';
  if (turn === 'answered' || turn === 'quiet') return 'ok';
  return '';
}
// (the words of the API this app has words for — the dictionary jobs.ts has a key of each)
const STATUSES = new Set(['pending', 'queued', 'delivered', 'skipped', 'waiting', 'failed', 'expired']);
const TURNS = new Set(['answered', 'quiet', 'error', 'stopped', 'unknown']);
/** the classes of a run (`closed`, `account` and `settings` of a run that waited too long) and of a refusal of "Run now" (`busy`, `no_job`;
 *  `done` and `disabled` of an older service); the words of a record of the host's inbox a failed run has (`tries`, `start`, …) */
const CLASSES = new Set(['off', 'overlap', 'day_limit', 'workspace', 'no_chat', 'paused', 'stop_all', 'budget', 'spending', 'adapter', 'full', 'settings', 'account', 'engine', 'missed', 'removed', 'changed', 'closed', 'expired',
  'tries', 'unknown', 'gone', 'start', 'legacy', 'declined', 'lost', 'busy', 'no_job', 'done', 'disabled']);
/** …the classes whose words differ for a failed run: its record of the host's inbox expired, was closed, its end is not known */
const FAILED_OWN = new Set(['expired', 'closed', 'unknown']);
const LINES = new Set(['sent', 'quiet', 'same', 'unbound', 'off', 'bot_day', 'workspace_day']);
const HOWS = new Set(['schedule', 'at', 'now']);
/** What came of a run in a word or two: its turn's end when the agent says it (`ends`), else its state — a run delivered is "delivered", not
 *  "unknown" */
export function stateWords(status: string, turn: string | null, ends: boolean): string {
  if (status === 'delivered' && turn && ends && TURNS.has(turn)) return t(`bj.turn.${turn}`);
  return STATUSES.has(status) ? t(`bj.status.${status}`) : status;
}
/** Why a run was skipped, waits or failed — the class by the table of the dictionary (a class of `failed` may have words of its own); `refused`
 *  and a class this app does not know — the service's words of the run (`reason`), as they are */
export function classWords(status: string, kind: string | null, reason: string | null): string {
  if (!kind) return reason ?? '';
  if (kind === 'refused') return reason ?? t('bj.k.refused');
  if (status === 'failed' && FAILED_OWN.has(kind)) return t(`bj.k.failed.${kind}`);
  return CLASSES.has(kind) ? t(`bj.k.${kind}`) : reason ?? '';
}
/** What became of the line of a run of a job whose result goes to the channels */
export const lineWords = (l: string | null): string => (l && LINES.has(l) ? t(`bj.line.${l}`) : '');
/** How a run came: by the schedule, at the term, by "Run now" */
export const howWords = (how: string): string => (HOWS.has(how) ? t(`bj.how.${how}`) : '');
/** The words of a refusal of "Run now" (409 `{error, kind}`): the class by the table, else — `refused` too — the service's words */
export function runRefusal(e: unknown): string {
  const body = (e as { body?: unknown } | null)?.body; const o = body && typeof body === 'object' ? body as Record<string, unknown> : {};
  const kind = word(o.kind); const words = line(o.error, 400) ?? (e instanceof Error ? e.message : String(e));
  return kind && kind !== 'refused' && CLASSES.has(kind) ? t(`bj.k.${kind}`) : words;
}

/** The field of the form a refusal of the service stands at, and its kind. A refusal of the jobs' routes names its kind beside the words
 *  (botjobs.rs `Bad`); a service of before said the words alone, and the kind is known by their beginning — what is not, stands under the form as
 *  it is. `too_long` names the name and the text both: the form says which is too long */
export type JobField = 'name' | 'text' | 'schedule' | 'at' | 'result_to' | 'form';
const FIELDS: Record<string, JobField> = { too_long: 'text', never: 'schedule', bad_schedule: 'schedule', too_often: 'schedule', bad_time: 'at', past: 'at', too_far: 'at', limit: 'form', no_channel: 'result_to', no_job: 'form' };
export function refusalOf(words: string, named?: unknown): { kind: string | null; field: JobField } {
  if (typeof named === 'string' && Object.prototype.hasOwnProperty.call(FIELDS, named)) return { kind: named, field: FIELDS[named] };
  const w = words.trim().toLowerCase();
  for (const [head, kind, field] of JOB_WORDS) if (w.startsWith(head)) return { kind, field: field as JobField };
  return { kind: null, field: 'form' };
}
/** A refusal's words for the owner: of a kind this app knows — its own words, with the limits the list said; else the service's */
export function refusalWords(kind: string | null, words: string, l: JobLimits): string {
  // (`limit` of the owner's routes is the owner's limit of a bot's jobs: the bot's own two are of its requests)
  return kind && Object.prototype.hasOwnProperty.call(FIELDS, kind) ? t(`bj.err.${kind}`, { gap: l.gap, far: l.far, name: l.name, text: l.text, jobs: l.jobs }) : words;
}
