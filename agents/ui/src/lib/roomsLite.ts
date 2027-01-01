// The rooms of the bots — what of them the main chunk has. First the wire, in this one place: the types, the routes and the codes of the service (a change of the
// contract is an edit here). Then what the list, "Inbox", a push and a chat need without the room itself: the group `rooms`, the address, the mark of a hidden
// chat, the words of a refusal. The room — its feed, its field, the form of a new one — is a chunk of its own (rooms/part.ts with i18n/lazy/rooms.ts); `loadRooms`
// brings it.
//
// This module imports neither state.svelte.ts nor anything that does: the state reads the address and the inbox through it while it is itself being made.
import type { Component } from 'svelte';
import { own, plainId, OfflineError } from './api';
import { oneLine, unheard, type Refused } from './flowsLite';
import { t, locale } from './i18n';

// (Who is here, the instructions, the schedule, files of any kind. Every field is always there, '', 0, false, null or [] where it has nothing to say)
export interface RoomLast { n: number; kind: 'owner' | 'answer' | 'note' | 'job'; bot: string; code: string; text: string; at: number }
/** `jobs` — schedules that are switched on */
export interface RoomRow { id: string; workspace: string; name: string; lead: string; everyone: boolean; bots: string[]; state: 'quiet' | 'working' | 'waiting'; count: number; last: RoomLast | null;
  problem: '' | 'workspace_gone' | 'empty'; jobs: number; created_at: number; updated_at: number }
/** One who was ever here. `here` — he is in the room now; `gone` — the bot is deleted, name and face as they were. Neither — he was taken out: his `chat` is there still, or '' and he remembers nothing of this room.
 *  `dir` — the directory of his chat, for the links of his answers; '' — not known now */
export interface RoomBot { id: string; name: string; slug: string; avatar: string; role: string; agent: string; chat: string; here: boolean; gone: boolean; dir: string }
/** `name` '', `size` 0 — an older picture. `shown` — a picture by its first bytes, the only kind that is drawn in place; `gone` — its bytes were deleted */
export interface RoomFile { file: string; name: string; mime: string; size: number; shown: boolean; gone: boolean }
/** the run of a schedule a line is: `due` — the minute it was for, `cron` '' — of one that fires once */
export interface RunOf { id: number; name: string; due: number; cron: string }
/** nobody had anything to say: the line is grey and stands for `times` runs, the last one of minute `last` */
export interface Quiet { times: number; last: number }
export interface JobSet { id: number; name: string; cron: string; at: number | null }
interface LineBase { n: number; at: number; request: number; bot: string; text: string; files: RoomFile[] }
/** `job` — the clock has sent it, not his hand */
export interface OwnerLine extends LineBase { kind: 'owner'; rid: string; to: string[]; all: boolean; job: RunOf | null; quiet: Quiet | null }
/** a run of what a bot has set: its text is the bot's and is not sent */
export interface JobLine extends LineBase { kind: 'job'; job: RunOf; quiet: Quiet | null }
export interface AnswerLine extends LineBase { kind: 'answer'; asks: { to: string; text: string }[]; for: { by: string; text: string }[]; late: boolean; more: number; cut: number; chat: string; seq: number }
/** `lead` — of `out`: who leads now, if he who went led; `off` — of `about`: there are none any more; `job` — of `job`: what the bot has set */
export interface NoteLine extends LineBase { kind: 'note'; code: string; why: string; words: string; until: number | null; lead: string; off: boolean; job: JobSet | null }
export type RoomLine = OwnerLine | JobLine | AnswerLine | NoteLine;
/** What a bot has going in the room: one entry for a bot, whatever it is made of. `since` 0 — not known, no clock */
export interface RoomTurn { bot: string; state: 'line' | 'begins' | 'thinks' | 'waits' | 'apart' | 'stopping'; why: string; until: number | null; since: number; late: boolean }
export interface RoomReq { id: number; state: 'open' | 'over' | 'limit' | 'stopped'; why: '' | 'asks' | 'last' | 'day' | 'workspace' | 'owner'; hands: number; most: number; cost_usd: number; unpriced: boolean }
export interface RoomToday { usd: number; unpriced: boolean; limit_usd: number; added_usd: number }
/** `cut` — he was at work and did not come to the end of it; else he has not begun */
export interface RoomLeft { bot: string; by: string; text: string; cut: boolean }
/** `jobs.on` — schedules that are switched on and not over, `next` — the first run of all, `held` — so many of them stand, for the bot who set them is not here, `asleep` — the numbers of those that wake no stopped
 *  workspace. `quiet` — the newest grey lines as they are now, `hid` — the newest numbers that were folded away: for the lines the page has already */
export interface RoomLive { turns: RoomTurn[]; request: RoomReq | null; left: RoomLeft[]; can: string[]; today: RoomToday; later: { n: number; more: number }[];
  jobs: { on: number; next: number | null; held: number; asleep: number[] }; quiet: ({ n: number } & Quiet)[]; hid: number[] }
export interface RoomNow { room: RoomRow; live: RoomLive; now: number }
export interface RoomSaid extends RoomNow { line: OwnerLine; again: boolean }
/** `about` — the instructions for all; `about_at` — their version, no moment: it is given back with a change; `anew` — the line behind which the talk has begun anew */
export interface RoomOpen extends RoomNow { members: RoomBot[]; lines: RoomLine[]; requests: RoomReq[]; about: string; about_at: number; anew: number; /** what of it he has not read (readMarks.svelte.ts `Fresh`); null — nothing; none — a service of before */ read?: unknown }
/** the answer to a change */
export interface RoomSaved extends RoomRow { about: string; about_at: number; anew: number }
/** a change of the room: all of it is done, or none. `about` goes with the version it was made from */
export interface RoomChange { name?: string; about?: string; about_at?: number; add?: string; out?: string; lead?: string; everyone?: boolean; day_usd?: number }
export interface RoomsList { rooms: RoomRow[]; max: number; now: number }
/** A card of "Inbox": a room that stands until the owner presses or writes */
export interface RoomCard { key: string; project: string; room: string; name: string; bots: string[]; why: string; hands: number; most: number; left: RoomLeft[]; today: RoomToday; request: number; since: number; can: string[] }
export interface NewRoom { rid: string; workspace: string; name: string; bots: string[]; lead: string }
/** a picture as an older message carries it: in the message itself */
export interface Picture { mime: string; data: string }
/** `files` — whole uploads by their names, or pictures carried along; never both */
export interface SayBody { rid: string; text: string; files: { file: string; name: string }[] | Picture[]; to: string[]; all: boolean; shown: string[]; /** how long it has waited on the device, ms */ waited?: number }
export const picturesOf = (files: SayBody['files']): Picture[] => files.flatMap((f) => ('data' in f ? [f] : []));

// ---------- the schedule of a room
export type Asks = 'lead' | 'all' | string[];
/** why a run did not go: in the history, and in the refusal of "Run now" */
export type Skip = 'busy' | 'stands' | 'money' | 'workspace' | 'paused' | 'spending' | 'off' | 'budget' | 'you' | 'day_limit' | 'out' | 'missed' | 'expired';
/** `line` — where a press leads: its own line, or the grey one it was folded into; 0 — none */
export interface RoomRun { at: number; due: number; how: 'schedule' | 'at' | 'now'; status: 'going' | 'answered' | 'quiet' | 'failed' | 'stands' | 'stopped' | 'skipped'; why: '' | Skip; cost_usd: number; unpriced: boolean; line: number }
/** `asks` of a bot's job is he himself; `at_local` — `at` on the owner's clock, "2026-12-31 18:00"; `held` — the bot who set it is not in the room: it goes on by itself once he is back */
export interface RoomJob { id: number; made_by: 'owner' | 'bot'; bot: string; name: string; text: string; asks: Asks; schedule: string; at: number | null; at_local: string; enabled: boolean; done: boolean; held: '' | 'out'; next: number | null; /** the run that is due and has not gone yet, and what is in its way */ waits: { due: number; why: Skip } | null; last: RoomRun | null }
/** `zone`, `offsets` — the clock schedules run by; `zone_set` false — nobody has set one, it is the server's */
export interface RoomJobs { jobs: RoomJob[]; now: number; zone: string; zone_set: boolean; offsets: [number, number][]; limits: { jobs: number; gap_min: number; far_days: number; text: number } }
export interface RoomRuns { runs: RoomRun[] }
/** `schedule` — five fields — or `at` — the owner's wall clock, "2026-12-31 18:00" —, for once: one of the two */
export interface NewJob { rid: string; text: string; asks: Asks; schedule?: string; at?: string }
/** `mine` — "Let it wake": the text and the time go with it as the form shows them */
export interface JobChange { text?: string; asks?: Asks; schedule?: string; at?: string; enabled?: boolean; mine?: true }

// ---------- files of any kind
export interface Upload { have: number; whole: boolean }
export interface Freed { freed: number; files: number }
/** beside `why: 'full'` of a file: `old` — how much the three terms would free, `rooms` — the largest five */
export interface NoRoom { of: 'cap' | 'disk'; used: number; max: number; old: { days: number; bytes: number }[]; rooms: { id: string; name: string; bytes: number }[] }
export type Term = 30 | 7 | 1;
/** What would make room for `need` bytes: the first of the three terms that is enough, else the room that takes the most */
export function roomFor(no: NoRoom, need: number): { term: Term; bytes: number } | { room: string; bytes: number } | null {
  if (no.of !== 'cap') return null; const o = no.old.find((x) => x.bytes > 0 && no.used - x.bytes + need <= no.max); if (o) return { term: o.days as Term, bytes: o.bytes };
  const r = no.rooms[0]; return r ? { room: r.name, bytes: r.bytes } : null;
}

/** `files` — pictures of a message without a text (a text takes a place among them); `bytes` — of the message, its pictures in base64; `about` — the instructions for all, `job` — the text of a schedule */
export const ROOM_SIZE = { name: 60, text: 100_000, bots_min: 2, bots_max: 6, rooms: 12, files: 20, bytes: 8 * 1024 * 1024, about: 2_000, job: 2_000 } as const;
/** bytes: a file, the files of a message together, a piece on its way */
export const FILE_SIZE = { one: 50 * 1024 * 1024, all: 100 * 1024 * 1024, piece: 512 * 1024 } as const;
/** Why a message cannot go as it is: `long`; `fix` — a file stands in the field in red; `many`, and how many files it may have; `heavy` — they are more than a hundred megabytes together; `big` — its pictures, which it carries itself where
 *  the service is from before the files; '' — it can. Asked before the press is taken: the service would refuse it, and a phone would have sent all of it for that */
export function unfit(text: string, files: { data: string; size: number; bad: string }[]): { why: '' | 'long' | 'many' | 'big' | 'fix' | 'heavy'; max: number } {
  const said = text.trim(), most = said ? ROOM_SIZE.files - 1 : ROOM_SIZE.files;
  if ([...said].length > ROOM_SIZE.text) return { why: 'long', max: ROOM_SIZE.text };
  if (files.some((f) => f.bad)) return { why: 'fix', max: 0 };
  if (files.length > most) return { why: 'many', max: most };
  if (files.some((f) => !f.data)) return { why: files.reduce((n, f) => n + f.size, 0) > FILE_SIZE.all ? 'heavy' : '', max: 0 };
  // (every block has some eighty characters of its own beside the picture)
  return { why: files.reduce((n, f) => n + f.data.length + 120, new TextEncoder().encode(said).length + 40) > ROOM_SIZE.bytes ? 'big' : '', max: 0 };
}
/** The codes this build has words for (`rm.r.<why>`); any other refusal is said by the service's own words. Three have words by what stands beside the code: `full` a bot or a file, `job` by its `kind`, `not_now` by its `reason` */
const REFUSED = ['body', 'too_long', 'content', 'spending', 'gone', 'changed', 'late', 'empty', 'workspace_gone', 'many', 'adapter', 'store', 'full', 'last', 'about', 'jobs', 'job', 'gone_job', 'not_now', 'gone_file', 'lost_file', 'not_ready'];
const KINDS = ['empty', 'too_long', 'nobody', 'bad_schedule', 'never', 'too_often', 'bad_time', 'past', 'too_far'] as const, REASONS = ['busy', 'stands', 'money', 'workspace', 'paused', 'spending', 'off', 'budget', 'day_limit', 'out'];
export type JobKind = (typeof KINDS)[number];
/** A refusal as its body has it; what of it a page needs beside the words: the version that is there now, the job as it is, what would free the room for a file */
export type RoomNo = { error: string } & (
  | { why: 'full'; max: number } | ({ why: 'full' } & NoRoom) | { why: 'last' } | { why: 'about'; about: string; about_at: number } | { why: 'late'; room: RoomRow | null }
  | { why: 'jobs'; max: number } | { why: 'job'; field: 'text' | 'asks' | 'schedule' | 'at'; kind: JobKind; max: number } | { why: 'job'; job: RoomJob } | { why: 'gone_job' }
  | { why: 'not_now'; reason: Skip; bot: string } | { why: 'upload'; file: string; have: number } | { why: 'gone_file' } | { why: 'content'; field: string } | { why: 'not_ready' });
/** …read off what `own` has thrown; null — no word of the service */
export const roomNo = (e: unknown): RoomNo | null => { const r = e as Refused | null; return r?.why && r.body ? (r.body as unknown as RoomNo) : null; };

// ---------- the routes
const at = (id: string, rest = '') => `/rooms/${encodeURIComponent(id)}${rest}`;
/** A request with no answer in this time counts as one whose answer was lost. It may have been done: a room and a message are sent again under the same `rid`, the others mean the same twice. */
const PATIENCE = 20_000;
const within = <T>(p: Promise<T>): Promise<T> => new Promise((ok, no) => { const c = setTimeout(() => no(new OfflineError()), PATIENCE); p.then(ok, no).finally(() => clearTimeout(c)); });
export const roomApi = {
  list: () => own<RoomsList>('GET', '/rooms'),
  create: (b: NewRoom) => within(own<RoomOpen>('POST', '/rooms', b)),
  open: (id: string, o: { before?: number; after?: number; limit?: number } = {}) => { const q = new URLSearchParams(Object.entries(o).filter(([, v]) => v !== undefined).map(([k, v]) => [k, String(v)])); return own<RoomOpen>('GET', at(id, q.size ? `?${q}` : '')); },
  save: (id: string, b: RoomChange) => within(own<RoomSaved>('PUT', at(id), b)),
  /** "Start over": `after` — the last line on the screen */
  anew: (id: string, after: number) => within(own<RoomOpen>('POST', at(id, '/anew'), { after })),
  remove: (id: string) => within(own<void>('DELETE', at(id))),
  // (a message may carry eight megabytes over a phone's network: no patience here, the sender says "being sent")
  say: (id: string, b: SayBody) => own<RoomSaid>('POST', at(id, '/messages'), b),
  stop: (id: string, bot?: string) => within(own<RoomNow>('POST', at(id, '/stop'), bot ? { bot } : {})),
  goOn: (id: string, request: number) => within(own<RoomNow>('POST', at(id, '/continue'), { request })),
  jobs: (id: string) => own<RoomJobs>('GET', at(id, '/jobs')),
  // (the same `rid` is the same job, the same `key` the same run: both may be sent again)
  jobAdd: (id: string, b: NewJob) => within(own<RoomJob>('POST', at(id, '/jobs'), b)),
  jobSave: (id: string, job: number, b: JobChange) => within(own<RoomJob>('PUT', at(id, `/jobs/${job}`), b)),
  jobRemove: (id: string, job: number) => within(own<void>('DELETE', at(id, `/jobs/${job}`))),
  jobRun: (id: string, job: number, key: string) => within(own<RoomJob>('POST', at(id, `/jobs/${job}/run`), { key })),
  jobRuns: (id: string, job: number) => own<RoomRuns>('GET', at(id, `/jobs/${job}/runs`)),
};
const up = (id: string, rest = '') => `/uploads/${encodeURIComponent(id)}${rest}`;
/** A file goes to the host in pieces, before the message that names it. `piece` — the bytes from `from` on, of `size` in all: what the host has not is not written, and `have` says where to go on.
 *  (No patience here either: how long a piece may take the sender knows) */
export const uploadApi = {
  have: (id: string) => own<Upload>('GET', up(id)),
  piece: (id: string, from: number, size: number, bytes: Blob) => own<Upload>('PUT', up(id, `?at=${from}&size=${size}`), bytes),
  drop: (id: string) => within(own<void>('DELETE', up(id))),
  /** the files older than so many days go, in all rooms */
  free: (days: Term) => within(own<Freed>('POST', '/uploads/free', { days })),
};
/** Where a file of a line is: a picture is shown in place, anything else is downloaded */
export const roomFile = (id: string, file: string): string => `/agents/api${at(id, `/files/${encodeURIComponent(file)}`)}`;

// ---------- what comes from outside, read within bounds
const num = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) ? v : 0);
const word = (v: unknown): string => (typeof v === 'string' && /^[a-z_]{1,32}$/.test(v) ? v : '');
const list = (v: unknown, max: number): Record<string, unknown>[] => (Array.isArray(v) ? v.slice(0, max) : []).filter((x) => !!x && typeof x === 'object');
/** `rooms[]` of "Inbox": plain ids, numbers, texts within their sizes; each key once — two equal keys in a list bring the app down. A service from before sends none. */
export function readRoomCards(v: unknown): RoomCard[] {
  const out: RoomCard[] = [], seen = new Set<string>();
  for (const o of list(v, 500)) {
    const key = typeof o.key === 'string' ? o.key.slice(0, 200) : '', d = (o.today && typeof o.today === 'object' ? o.today : {}) as Record<string, unknown>;
    if (!key || seen.has(key) || !plainId(o.room) || !plainId(o.project)) continue; seen.add(key);
    out.push({ key, project: o.project, room: o.room, name: oneLine(o.name, 60), bots: (Array.isArray(o.bots) ? o.bots : []).filter(plainId).slice(0, 6), why: word(o.why), hands: num(o.hands), most: num(o.most), request: num(o.request), since: num(o.since), can: (Array.isArray(o.can) ? o.can.map(word) : []).filter(Boolean).slice(0, 5),
      left: list(o.left, 40).map((x) => ({ bot: plainId(x.bot) ? x.bot : '', by: plainId(x.by) ? x.by : '', text: oneLine(x.text, 200), cut: x.cut === true })), today: { usd: num(d.usd), unpriced: d.unpriced === true, limit_usd: num(d.limit_usd), added_usd: num(d.added_usd) } });
  }
  return out;
}
/** Whose place in a room a chat is: the room's id; '' — a hidden chat whose room is not named (yet) or is gone; null — an ordinary chat. The service's mark comes first, the workspace's
 *  word (`origin`) covers a chat the service does not know yet. It may come a moment late: nothing may depend on it but where the chat is shown. */
export function roomOfChat(s: object | null | undefined): string | null {
  const o = s as { room?: unknown; origin?: unknown } | null | undefined; if (o?.room == null && o?.origin !== 'room') return null;
  return plainId(o?.room) && o?.room !== 'gone' ? (o?.room as string) : '';
}
/** The address of a push: `?section=bots&room=<id>`; null — it names no room */
export const readRoom = (q: URLSearchParams): string | null => { const r = q.get('room'); return plainId(r) ? r : null; };

// ---------- the words
/** …the end of the key of its words, by what stands beside the code; '' — the service's own words are said */
function noKey(why: string, b: Record<string, unknown>, bot: string): string {
  if (!REFUSED.includes(why) || why === 'content') return '';
  if (why === 'full' && b.of !== undefined) return b.of === 'cap' || b.of === 'disk' ? `full_${b.of}` : '';
  if (why === 'job' && b.kind !== undefined) return (KINDS as readonly unknown[]).includes(b.kind) ? `job_${b.kind}` : '';
  // (…a bot nobody here can name: the service has said who)
  if (why === 'not_now') return REASONS.includes(b.reason as string) && (b.reason !== 'out' || bot) ? `not_${b.reason}` : '';
  return why;
}
/** Why the service refused, in the owner's language: by its code, else in its own words; no connection — "service unavailable". `name` — how a bot of the room is
called */
export function roomRefusal(e: unknown, name: (bot: string) => string = () => ''): string {
  if (unheard(e)) return e instanceof OfflineError ? e.message : t('api.offline');
  const r = e as Refused, b = (r?.body ?? {}) as Record<string, unknown>, words = e instanceof Error ? e.message : String(e), bot = typeof b.bot === 'string' && b.bot ? name(b.bot) : '', key = noKey(r?.why ?? '', b, bot);
  if (!key) return /^HTTP \d+$/.test(words) ? t('api.offline') : words;
  return t(`rm.r.${key}`, { workspace: oneLine(b.workspace, 80), max: num(b.max).toLocaleString(locale()), bot });
}

// ---------- the room itself
/** What the lazily loaded part has for the section of bots (rooms/part.ts) */
export interface RoomsPart {
  /** an open room: its head, feed, field and members; `avail` — the width of the stage it stands in (the members stand beside the chat where it leaves the chat enough);
   *  `onback` — a phone's way to the list */
  RoomView: Component<{ id: string; avail: number; onback?: () => void }>;
  /** the form of a new room; `ondone` — the room that was made */
  RoomForm: Component<{ workspace: string | null; oncancel: () => void; ondone: (id: string) => void }>;
}
let part: Promise<RoomsPart> | null = null;
/** Asked once; one that did not come does not come until the app is reloaded (flowsLite.ts `loadFlowPage`) */
export const loadRooms = (): Promise<RoomsPart> => (part ??= import('./rooms/part').then((m) => m.part));
