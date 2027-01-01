// What a bot reads and what happened to it: every call of the bot panel and the one place that reads the answers. The
// shapes of the API are the declarations in api.ts (BotContext, BotSource, BotHistoryEntry, BotDiaryLine, BotProposal,
// BotSleep, BotMemoryOptions); the panel works on the reading below — the same fields, read leniently: a field a service
// does not send (yet) is a block that is not drawn, not an error. Times: the adapter sends milliseconds (the sleep's
// `next_at` — seconds); the panel works in seconds, like the rest of the app (`sec`); the routes that name a history
// entry get its own value back (`key`).
import { own, plainId, type BotContext as ContextAnswer, type BotMemoryOptions, type BotAccess, type BotTextName, type BotSourceKey, type BotSleepResult, type BotDelivery, type BotLack } from './api';
import type { ThreadState } from './botThreads';
import { withoutFiles } from './chatFence';
import { withoutTalk } from './msgFence';
import { bounded } from './bounds';
import { workersProgress, adapterMs, type WorkerProgress } from './botProgress';

export type { BotMemoryOptions, BotAccess, BotDelivery, BotLack };
export type TextKey = BotTextName;
export type SourceKey = BotSourceKey;
/** The defaults: a new bot is created with these, a record without options reads as these */
export const MEMORY_DEFAULTS: BotMemoryOptions = {
  diary: true, diary_days: 90, sleep: true, sleep_when: 'night', sleep_hour: 3, sleep_idle_pct: 70, sleep_model: '', sleep_apply: 'auto',
  owner_approval: false, propose_soul: true, compress_in_chat: true, notify_chat: true, notify_channel: false, language: 'owner',
  // the write before compaction at 75 % of the context, the screening of entries
  flush: true, flush_pct: 75, screen: true,
};
export const memoryOptions = (v: Partial<BotMemoryOptions> | null | undefined): BotMemoryOptions => ({ ...MEMORY_DEFAULTS, ...(v ?? {}) });
/** The bounds of `flush_pct`: a whole number from 50 to 90 in steps of 5; anything else is brought to the nearest such
 *  value, what is not a number — to the default */
export const FLUSH_PCT = { min: 50, max: 90, step: 5 } as const;
export function flushPct(v: unknown): number {
  const n = typeof v === 'number' ? v : typeof v === 'string' && v.trim() ? Number(v) : NaN;
  if (!Number.isFinite(n)) return MEMORY_DEFAULTS.flush_pct;
  return Math.min(FLUSH_PCT.max, Math.max(FLUSH_PCT.min, Math.round(n / FLUSH_PCT.step) * FLUSH_PCT.step));
}
/** The defaults: every conversation of the workspace, none ticked, no writing; a record without `access` (an older
 * service) reads as these */
export const ACCESS_DEFAULTS: BotAccess = { conversations: 'all', selected: [], write: false };
export const botAccess = (v: Partial<BotAccess> | null | undefined): BotAccess => ({
  conversations: v?.conversations === 'selected' ? 'selected' : 'all', selected: Array.isArray(v?.selected) ? v.selected.filter(x => typeof x === 'string') : [], write: v?.write === true,
});
export const isText = (k: string): k is TextKey => k === 'soul' || k === 'owner' || k === 'memory';

// ---- the panel's reading of "bot context"
export type Writer = 'you' | 'bot' | 'system' | 'engine' | 'owner_agents';
/** when a source is read: at the start of a chat, on request, or at the start of every turn (`turn`: the note of the
 *  items the platform adds to the message a turn starts with) */
export type ReadWhen = 'start' | 'demand' | 'turn' | 'call';
export type Author = 'bot' | 'owner' | 'sleep' | 'outside';
export interface InForce { state: 'current' | 'changed' | 'not_started' | 'unknown' | 'n/a'; since: number | null; changed_at: number | null; lines_after: number | null; waits_for: 'restart' | 'compaction' | null }
export interface AbilityItem { kind: 'bot' | 'allowed' | 'denied'; name: string; about: string }
export interface ProjectItem { path: string; scope: 'project' | 'user'; read: ReadWhen; chars: number; text: string; cut: boolean; modified_at: number | null }
export interface ServerItem { name: string; from: 'bot' | 'workspace'; transport: string }
export interface DiaryDay { day: string; lines: number }
/** the owner's instructions for all bots of a room this bot is in */
export interface RoomItem { room: string; name: string; text: string }
/** "Workspace conversations": the access as the adapter applies it, the counts and the conversations as the service
 *  sends them — the ticked ones first, then by activity */
export interface ConvItem { id: string; title: string; engine: string; status: 'working' | 'waiting' | 'idle' | 'stopped'; started_by: 'owner' | 'bot' | 'other_bot' | 'routine'; updated_at: number | null; selected: boolean }
export type ConvAccess = Pick<BotAccess, 'conversations' | 'write'>;
export interface ConvSource { access: ConvAccess; total: number; visible: number; working: number; waiting: number; own_workers: number; items: ConvItem[] }
export interface Source {
  key: SourceKey; writer: Writer; read: ReadWhen; file: string | null; text: string | null;
  chars: number | null; limit: number | null; editable: boolean; enabled: boolean; share_pct: number | null; in_force: InForce;
  /** a text over its limit (left from an older version, or a hand edit): readable, takes no new lines */
  over: boolean;
  mode: 'dispatcher' | 'full' | null; strict: boolean; keep_days: number | null;
  abilities: AbilityItem[]; project: ProjectItem[]; servers: ServerItem[]; days: DiaryDay[]; rooms: RoomItem[];
  /** the conversations of the workspace — only on `conversations` */
  conv: ConvSource | null;
  /** only on `recap`: the event of the shown conversation that has the text (`seq`: read when the block is opened), when it was given (seconds), why, and
   *  to which engine */
  told: { seq: number; at: number | null; why: string; agent: string } | null;
  /** only on `voice`: when the voice model was given `text` (seconds; null — not yet, it would be given now), how it is to behave, and what the bot is told with a
   *  request said aloud */
  call: { at: number | null; rules: string; note: string } | null;
}
export interface PromptPart { key: string; from: number; to: number }
/** `delivery` — how this text reached the engine or will reach it; null — an adapter from before (Claude Code's appended
 *  system prompt) */
export interface Prompt { of: 'running' | 'next'; known: boolean; at: number | null; reason: 'first_request' | 'compaction' | 'engine_switched' | 'new_conversation' | null; text: string; chars: number; parts: PromptPart[]; delivery: BotDelivery | null }
/** The engine of the bot's chat as the adapter sends it: `engine` null — an adapter from before (Claude Code) */
export interface BotEngine { engine: string | null; delivery: BotDelivery | null; rules_file: string | null; lacks: BotLack[] }
/** `held` — an entry of the bot the screening held for the owner: `kind` is where it was to go, `reason` what it looks like,
 *  `turn` whose turn it came in; an ordinary proposal may carry `reason` too (a flagged personality line) */
export interface Proposal { id: string; kind: 'soul' | 'owner' | 'memory'; text: string; why: string; at: number; by: 'bot' | 'owner' | 'sleep'; held: boolean; reason: 'instruction' | 'exfil' | null; turn: 'owner' | 'other' | null }
export interface SleepCounts { added: number; merged: number; replaced: number; removed: number }
/** `ts` — seconds, for showing; `key` — the entry's ts as the adapter wrote it, for the routes that name it */
export interface HistEntry extends SleepCounts {
  ts: number; key: number; file: TextKey; by: Author; op: string;
  before_chars: number; after_chars: number; before_entries: number; after_entries: number; has_before: boolean; has_after: boolean;
  line: string | null; old: string | null; restored_from: number | null; to: 'after' | 'before' | null;
}
/** A diary line: `ts` — from its `id` (the moment it was written), `ref` — a conversation, a history entry or a proposal */
export interface DiaryLine { id: number; ts: number; day: string; origin: 'owner' | 'worker' | 'self' | 'system'; kind: string | null; ref: string | null; data: Record<string, any>; text: string }
/** What a sleep left out of the model's answer: operations over one sleep's limit of changed entries, new entries the
 * memory had no room for, operations and proposals against the rules. The rest of the answer was applied. */
export interface SleepLeft { cap: number; full: number; rule: number; proposals: number;
  /** operations and proposals the screening skipped — they read as an instruction or a command */
  screened: number; total: number }
export interface SleepRun extends SleepCounts { at: number; result: BotSleepResult; why: 'night' | 'idle' | 'owner' | null; reason: string | null; proposals: number; cost_usd: number | null; left: SleepLeft }
export interface SleepPending extends SleepCounts { at: number; before: string; after: string; before_entries: number; after_entries: number; proposals: { kind: 'soul' | 'owner'; text: string; why: string }[]; cost_usd: number | null; left: SleepLeft }
/** The sleep; null — a service without it: the switch and its options only */
export interface SleepState { available: boolean; enabled: boolean; last: SleepRun | null; pending: SleepPending | null; next_at: number | null; error: string | null }
/** The write before compaction; null — an adapter without it: the panel draws nothing of it. `pct` — the threshold
 *  the adapter applies, `sent` — the event went out in this cycle (until the next compaction) */
export interface FlushState { enabled: boolean; pct: number | null; /** when the event went out in this cycle (seconds), null — not yet */ sent: number | null; last: { at: number; pct: number | null; added: number; notes: number } | null }
export interface Now { chat_session: string | null; running: boolean; started_at: number | null; context_pct: number | null; spend_day_usd: number | null; budget_day_usd: number | null; workers_active: number | null; max_workers: number | null;
  /** the conversation the answer is about (null — the common chat that is not there yet, or an adapter from before);
   *  "at a time" as the adapter applies it, how many of the bot's conversations are in a turn and how many wait for a
   *  slot — null: an adapter from before the bot's conversations, the panel says nothing of them */
  thread: string | null; max_threads: number | null; threads_in_turn: number | null; threads_waiting: number | null;
  /** how many of them the budget of a conversation holds — `threads_waiting` counts them too: those that wait for a slot are
   *  the rest; null — an adapter from before (the panel tells them apart by the conversations' states) */
  threads_held: number | null;
  /** how many of the bot's conversations the usage limit of their account holds and how many the owner's pause holds — in
   *  neither `threads_waiting` nor `threads_held`; null — an adapter from before. `paused` — the pause as the adapter holds
   *  the bot now (`{by, at}`, seconds; null — it does not: not paused, the pause has not reached it, or an adapter from
   *  before — `pausedKnown` says whether it sent the field at all) */
  threads_limit: number | null; threads_paused: number | null; paused: { by: 'owner' | 'stop_all'; at: number | null } | null; pausedKnown: boolean;
  /** which record of the bot the adapter's settings file carries: its `updated_at` (seconds, the service's clock) — at or past the
   *  record's own, the adapter has this very record; null — not said (an adapter or a service from before) */
  settings_at: number | null;
  /** `now.at` — when the adapter began to put the answer together (ms, the adapter's clock): only to tell which is newer, this answer or a
   *  hub's frame of where the workers stand (its `at` — the same clock); never against the service's or this device's clock. Null — not
   *  said, or not a time that can be true */
  at: number | null;
  /** how many of the bot's conversations the core's spending stop holds — in neither `threads_waiting` nor `threads_held`; the stop as
   *  the adapter holds the bot (`holds`: by its settings, no older than a day; null — no verdict there), and whether the adapter sends
   *  the field at all (`hostLimitKnown`: an older agent does not — the stop holds only the owner's word there) */
  threads_host_limit: number | null; host_limit: { holds: boolean } | null; hostLimitKnown: boolean;
  /** what `spend_day_usd` is made of: the part of it that is an estimate by tokens (the engine named no price), the models
   *  whose turns are in no sum (no price in the table; no tokens from the engine either), and what the adapter has of
   *  prices — null: an adapter from before the estimate, the panel says nothing of it */
  spend_day_est_usd: number | null; spend_day_unpriced: string[]; spend_day_no_usage: string[]; spend_prices: 'table' | 'partial' | 'none' | 'omitted' | null;
  /** the engine's own built-in prompt, in tokens, when the engine counted it (`context.categories`) */
  engine_tokens: number | null }
/** A conversation of the bot as the adapter tells it (api.ts `BotThreadView`): the common chat or one open next to it,
 *  whether the answer is about it (`shown`), its title (null — the workspace does not have its session), its state in the
 *  words of botThreads.ts (a word the panel does not know reads as `unknown`), how many messages wait in its queue, how
 *  many workers it started, when it was opened (seconds; null — not known); `budget` — while the bot has a budget of its
 *  conversations: what this one spent without the owner's word, the limit, how many of its turns have no price (they are
 *  not in the sum); null — no budget, or an adapter from before it */
export interface ThreadView { session: string; common: boolean; shown: boolean; title: string | null; state: ThreadState; queued: number; workers: number; workers_active: number; context_pct: number | null; created_at: number | null;
  budget: { spent_usd: number; budget_usd: number; unpriced_turns: number } | null;
  /** when a wait wakes it, seconds (bounds.ts); null — none, its wake waits in its queue, or an adapter from before (the
   *  panel takes the time from the conversation's record in the tree then) */
  wait_until: number | null;
  /** when the usage limit of its account lets it go on, seconds; null — none, or the chain of continuations ended */
  limit_until: number | null }
export interface PanelContext {
  bot: { name: string; workspace: string; mode: 'dispatcher' | 'full' | null; model: string | null; effort: string | null; home: string | null } & BotEngine;
  /** the bot's conversations, the common chat first; empty — an adapter from before them */
  threads: ThreadView[];
  now: Now; sources: Source[]; prompt: Prompt | null; options: BotMemoryOptions; proposals: Proposal[]; proposals_error: string | null;
  history_tail: HistEntry[]; history_counts: Record<TextKey, number> | null; diary_tail: DiaryLine[]; sleep: SleepState | null;
  flush: FlushState | null;
  /** the adapter screens the bot's entries (its `options` carry `screen`); false — an older one: no line about it */
  screening: boolean;
  /** where the bot's workers stand (`workers_progress`, read within bounds by botProgress.ts); null — an agent from before:
   *  nothing of it is drawn */
  workers_progress: WorkerProgress[] | null;
}

type Raw = Record<string, any>;
const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const int = (v: unknown): number => num(v) ?? 0;
const str = (v: unknown): string | null => (typeof v === 'string' ? v : null);
const arr = (v: unknown): Raw[] => (Array.isArray(v) ? v.filter(x => x && typeof x === 'object') : []);
/** unix seconds from what the adapter sends: milliseconds (or seconds) */
export const sec = (v: unknown): number | null => { const n = num(v); return n == null ? null : n > 1e11 ? Math.floor(n / 1000) : n; };
const textKey = (v: unknown): TextKey => (v === 'soul' || v === 'owner' ? v : 'memory');
const author = (v: unknown): Author => (v === 'owner' || v === 'sleep' || v === 'outside' ? v : 'bot');
const counts = (v: Raw): SleepCounts => ({ added: int(v.added), merged: int(v.merged), replaced: int(v.replaced), removed: int(v.removed) });
/** `left` of a sleep's record; a proposal that could not be put on the owner's desk (`proposals_refused`) counts with those against the rules */
function sleepLeft(v: Raw): SleepLeft {
  const l = (v.left && typeof v.left === 'object' ? v.left : {}) as Raw;
  const x = { cap: int(l.cap), full: int(l.full), rule: int(l.rule), proposals: int(l.proposals) + int(v.proposals_refused), screened: int(l.screened) };
  return { ...x, total: x.cap + x.full + x.rule + x.proposals + x.screened };
}
const RESULTS: readonly string[] = ['applied', 'pending', 'rejected', 'failed', 'nothing'];
function inForce(v: Raw | null | undefined): InForce {
  const st = str(v?.state);
  return {
    state: st === 'current' || st === 'changed' || st === 'not_started' || st === 'unknown' ? st : 'n/a',
    since: sec(v?.since), changed_at: sec(v?.changed_at), lines_after: num(v?.lines_after),
    waits_for: v?.waits_for === 'restart' || v?.waits_for === 'compaction' ? v.waits_for : null,
  };
}
export function diaryLine(v: Raw, day = ''): DiaryLine {
  const id = num(v.id) ?? num(v.ts) ?? 0; const origin = str(v.origin);
  // (a message of the owner's that came with files: his words, without what was written behind them for the model)
  return { id, ts: sec(id) ?? 0, day: str(v.day) ?? day, origin: origin === 'owner' || origin === 'worker' || origin === 'self' ? origin : 'system', kind: str(v.kind), ref: v.ref == null ? null : String(v.ref), data: v.data && typeof v.data === 'object' ? v.data : {}, text: withoutTalk(withoutFiles(str(v.text) ?? '')) };
}
/** An old entry has no `file` and `by`: the memory, by the bot */
export function histEntry(v: Raw): HistEntry {
  return {
    ts: sec(v.ts) ?? 0, key: num(v.ts) ?? 0, file: textKey(v.file), by: author(v.by), op: str(v.op) ?? '',
    before_chars: int(v.before_chars), after_chars: int(v.after_chars), before_entries: int(v.before_entries), after_entries: int(v.after_entries),
    has_before: v.has_before !== false, has_after: v.has_after !== false, line: str(v.line), old: str(v.old), restored_from: sec(v.restored_from), to: v.to === 'before' ? 'before' : v.to === 'after' ? 'after' : null,
    ...counts(v),
  };
}
function proposal(v: Raw): Proposal {
  return { id: str(v.id) ?? '', kind: v.kind === 'owner' || v.kind === 'memory' ? v.kind : 'soul', text: str(v.text) ?? '', why: str(v.why) ?? '', at: sec(v.at) ?? 0, by: v.by === 'owner' || v.by === 'sleep' ? v.by : 'bot',
    held: v.held === true, reason: v.reason === 'instruction' || v.reason === 'exfil' ? v.reason : null, turn: v.turn === 'owner' || v.turn === 'other' ? v.turn : null };
}
function sleepRun(v: Raw | null | undefined): SleepRun | null {
  if (!v || typeof v !== 'object') return null;
  return { at: sec(v.at) ?? 0, result: (RESULTS.includes(v.result) ? v.result : 'applied') as BotSleepResult, why: v.why === 'night' || v.why === 'idle' || v.why === 'owner' ? v.why : null, reason: str(v.reason), proposals: int(v.proposals), cost_usd: num(v.cost_usd), left: sleepLeft(v), ...counts(v) };
}
function sleepPending(v: Raw | null | undefined): SleepPending | null {
  if (!v || typeof v !== 'object') return null;
  return { at: sec(v.at) ?? 0, before: str(v.before) ?? '', after: str(v.after) ?? '', before_entries: int(v.before_entries), after_entries: int(v.after_entries), proposals: arr(v.proposals).map(p => ({ kind: p.kind === 'owner' ? 'owner' : 'soul', text: str(p.text) ?? '', why: str(p.why) ?? '' })), cost_usd: num(v.cost_usd), left: sleepLeft(v), ...counts(v) };
}
/** `flush` of the answer; anything but an object — an adapter without it */
function flushState(v: Raw | null | undefined): FlushState | null {
  if (!v || typeof v !== 'object') return null;
  const l = v.last && typeof v.last === 'object' ? (v.last as Raw) : null;
  return { enabled: v.enabled !== false, pct: num(v.pct), sent: sec(v.sent), last: l ? { at: sec(l.at) ?? 0, pct: num(l.pct), added: int(l.added), notes: int(l.notes) } : null };
}
const CONV_STATUS: readonly string[] = ['working', 'waiting', 'idle', 'stopped'];
const STARTED_BY: readonly string[] = ['owner', 'bot', 'other_bot', 'routine'];
/** The conversations block: a field not sent reads as the defaults — all conversations, writing off — and the counts as the
 *  list has them */
function conv(v: Raw, items: Raw[]): ConvSource {
  const a = (v.access && typeof v.access === 'object' ? v.access : {}) as Raw;
  const list: ConvItem[] = items.map(x => ({
    id: str(x.id) ?? '', title: str(x.title) ?? '', engine: str(x.engine) ?? '', status: (CONV_STATUS.includes(x.status) ? x.status : 'idle') as ConvItem['status'],
    started_by: (STARTED_BY.includes(x.started_by) ? x.started_by : 'owner') as ConvItem['started_by'], updated_at: sec(x.updated_at), selected: x.selected === true,
  })).filter(x => !!x.id);
  const scope = a.conversations === 'selected' ? 'selected' : 'all';
  return {
    access: { conversations: scope, write: a.write === true }, total: num(v.total) ?? list.length,
    visible: num(v.visible) ?? (scope === 'all' ? list.length : list.filter(x => x.selected).length),
    working: num(v.working) ?? list.filter(x => x.status === 'working').length, waiting: num(v.waiting) ?? list.filter(x => x.status === 'waiting').length,
    own_workers: int(v.own_workers), items: list,
  };
}
function source(v: Raw): Source {
  const key = str(v.key) as SourceKey; const items = arr(v.items);
  return {
    key, writer: v.writer === 'you' || v.writer === 'bot' || v.writer === 'engine' || v.writer === 'owner_agents' ? v.writer : 'system', read: v.read === 'demand' ? 'demand' : v.read === 'turn' ? 'turn' : v.read === 'call' ? 'call' : 'start', file: str(v.file), text: str(v.text),
    chars: num(v.chars), limit: num(v.limit), editable: v.editable === true, enabled: v.enabled !== false, share_pct: num(v.share_pct), in_force: inForce(v.in_force), over: v.over === true,
    mode: v.mode === 'full' || v.mode === 'dispatcher' ? v.mode : null, strict: v.strict === true, keep_days: num(v.keep_days),
    abilities: key === 'abilities' ? items.map(x => ({ kind: x.kind === 'bot' || x.kind === 'denied' ? x.kind : 'allowed', name: str(x.name) ?? '', about: str(x.about) ?? '' })) : [],
    project: key === 'project' ? items.map(x => ({ path: str(x.path) ?? '', scope: x.scope === 'user' ? 'user' : 'project', read: x.read === 'demand' ? 'demand' : 'start', chars: int(x.chars), text: str(x.text) ?? '', cut: x.cut === true, modified_at: sec(x.modified_at) })) : [],
    servers: key === 'servers' ? items.map(x => ({ name: str(x.name) ?? '', from: x.from === 'bot' ? 'bot' : 'workspace', transport: str(x.transport) ?? '' })) : [],
    days: key === 'diary' ? items.map(x => ({ day: str(x.day) ?? '', lines: int(x.lines) })) : [],
    rooms: key === 'rooms' ? items.map(x => ({ room: plainId(x.room) ? x.room : '', name: str(x.name) ?? '', text: str(x.text) ?? '' })).filter(x => !!x.room) : [],
    conv: key === 'conversations' ? conv(v, items) : null,
    told: key === 'recap' && Number.isSafeInteger(v.seq) && v.seq > 0 ? { seq: v.seq, at: sec(v.at), why: str(v.why) ?? '', agent: str(v.agent) ?? '' } : null,
    call: key === 'voice' ? { at: sec(v.at), rules: str(v.rules) ?? '', note: str(v.note) ?? '' } : null,
  };
}
/** Model names as the adapter read them from the workspace's usage journal: text only, a bounded number of a bounded length */
const models = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && !!x.trim()).slice(0, 20).map(x => (x.length > 100 ? x.slice(0, 100) + '…' : x)) : []);
/** The engine's own prompt in its context count: the category "System prompt" of `get_context_usage` */
const engineTokens = (c: Raw | null | undefined) => num(arr(c?.categories).find(x => /system\s*prompt/i.test(String(x.name)))?.tokens);
const THREAD_STATES: readonly string[] = ['working', 'waiting', 'waiting_slot', 'waiting_budget', 'waiting_wake', 'waiting_limit', 'paused', 'waiting_settings', 'waiting_host_limit', 'idle', 'stopped', 'missing'];
/** `now.paused` of the context: `{by, at}` — how the adapter holds the bot; anything else — it does not */
function nowPaused(v: unknown): Now['paused'] {
  const p = v && typeof v === 'object' && !Array.isArray(v) ? (v as Raw) : null;
  return p && (p.by === 'owner' || p.by === 'stop_all') ? { by: p.by, at: bounded(p.at, 'time') } : null;
}
/** `budget` of a conversation: sums that can be true (bounds.ts: $0 to $1 000 000), a limit above 0 (no budget otherwise), a
 *  count of turns that is a safe integer (else none is said) */
function threadBudget(v: unknown): ThreadView['budget'] {
  const b = v && typeof v === 'object' ? (v as Raw) : null; const spent = bounded(b?.spent_usd, 'usd'); const limit = bounded(b?.budget_usd, 'usd'); const n = bounded(b?.unpriced_turns, 'count');
  return spent != null && limit != null && limit > 0 ? { spent_usd: spent, budget_usd: limit, unpriced_turns: n ?? 0 } : null;
}
/** `threads` of the answer: only entries that name a session with a plain id (it is the workspace's word) */
function threadView(v: Raw): ThreadView {
  return { session: plainId(v.session) ? v.session : '', common: v.common === true, shown: v.shown === true, title: str(v.title), state: (THREAD_STATES.includes(v.state) ? v.state : 'unknown') as ThreadState,
    queued: int(v.queued), workers: int(v.workers), workers_active: int(v.workers_active), context_pct: num(v.context_pct), created_at: sec(v.created_at), budget: threadBudget(v.budget), wait_until: bounded(v.wait_until, 'time'), limit_until: bounded(v.limit_until, 'time') };
}
/** The list as the panel draws it — keyed by session, one common chat, one conversation shown. The answer is the
 *  workspace's word, so a repeat in it is left out the way a repeat in the bot's record is (botThreads.ts `threadsOf`):
 *  the first entry of a session stays, the marks `common` and `shown` stay with the first that carries each. */
function threadViews(v: unknown): ThreadView[] {
  const seen = new Set<string>(); const out: ThreadView[] = []; let common = false; let shown = false;
  // (the bot's places in the rooms are not among the chats of its panel; its counts stay as the adapter gives them)
  for (const x of arr(v).filter(o => o.kind !== 'room').map(threadView)) {
    if (!x.session || seen.has(x.session)) continue;
    seen.add(x.session);
    out.push({ ...x, common: x.common && !common, shown: x.shown && !shown });
    common ||= x.common; shown ||= x.shown;
  }
  return out;
}
/** why the start text was given (the chat changed its engine; its engine began a conversation of its own anew); a word not known — the general words */
const REASONS: readonly unknown[] = ['first_request', 'compaction', 'engine_switched', 'new_conversation'];
const DELIVERIES: readonly string[] = ['system_prompt', 'instructions', 'rules_file', 'preamble'];
const LACKS: readonly string[] = ['dispatcher', 'context_near_full', 'rules_after_compaction', 'acting_without_asking'];
const delivery = (v: unknown): BotDelivery | null => (typeof v === 'string' && DELIVERIES.includes(v) ? (v as BotDelivery) : null);
/** The answer of GET …/context as the panel reads it */
export function readContext(r: Partial<ContextAnswer> & Raw): PanelContext {
  const b = (r.bot ?? {}) as Raw; const n = (r.now ?? {}) as Raw; const p = r.prompt as Raw | null | undefined; const s = r.sleep as Raw | null | undefined;
  const hc = r.history_counts as Raw | null | undefined; const o = r.options as Raw | null | undefined;
  return {
    bot: { name: str(b.name) ?? '', workspace: str(b.workspace) ?? '', mode: b.mode === 'full' || b.mode === 'dispatcher' ? b.mode : null, model: str(b.model), effort: str(b.effort), home: str(b.home),
      // what is not known is not drawn — an unknown word of a newer adapter is left out, not guessed …and a
      // word said twice is said once: the panel lists them keyed by the word
      engine: str(b.engine), delivery: delivery(b.delivery), rules_file: str(b.rules_file), lacks: [...new Set((Array.isArray(b.lacks) ? b.lacks : []).filter((x: unknown): x is BotLack => typeof x === 'string' && LACKS.includes(x)))] },
    threads: threadViews(r.threads),
    now: {
      thread: plainId(n.thread) ? n.thread : null, max_threads: num(n.max_threads), threads_in_turn: num(n.threads_in_turn), threads_waiting: num(n.threads_waiting), threads_held: bounded(n.threads_held, 'count'),
      threads_limit: bounded(n.threads_limit, 'count'), threads_paused: bounded(n.threads_paused, 'count'), paused: nowPaused(n.paused), pausedKnown: 'paused' in n, settings_at: bounded(n.settings_at, 'time'), at: adapterMs(n.at),
      threads_host_limit: bounded(n.threads_host_limit, 'count'), host_limit: n.host_limit && typeof n.host_limit === 'object' && !Array.isArray(n.host_limit) ? { holds: n.host_limit.holds === true } : null, hostLimitKnown: 'host_limit' in n,
      chat_session: str(n.chat_session), running: n.running === true, started_at: sec(n.process_started_at),
      context_pct: num(n.context_pct) ?? num(n.context?.pct), spend_day_usd: num(n.spend_day_usd), budget_day_usd: num(n.budget_day_usd),
      workers_active: num(n.workers_active), max_workers: num(n.max_workers), engine_tokens: engineTokens(n.context),
      spend_day_est_usd: num(n.spend_day_est_usd), spend_day_unpriced: models(n.spend_day_unpriced), spend_day_no_usage: models(n.spend_day_no_usage),
      spend_prices: n.spend_prices === 'table' || n.spend_prices === 'partial' || n.spend_prices === 'none' || n.spend_prices === 'omitted' ? n.spend_prices : null,
    },
    sources: arr(r.sources).map(source).filter(x => !!x.key),
    prompt: p && typeof p.text === 'string' ? { of: p.of === 'running' ? 'running' : 'next', known: p.known !== false, at: sec(p.at), reason: REASONS.includes(p.reason) ? p.reason : null, text: p.text, chars: num(p.chars) ?? p.text.length, parts: arr(p.parts).map(x => ({ key: str(x.key) ?? '', from: int(x.from), to: int(x.to) })), delivery: delivery(p.delivery) } : null,
    options: memoryOptions(r.options), proposals: arr(r.proposals).map(proposal), proposals_error: str(r.proposals_error),
    history_tail: arr(r.history_tail).map(histEntry), history_counts: hc && typeof hc === 'object' ? { soul: int(hc.soul), owner: int(hc.owner), memory: int(hc.memory) } : null,
    diary_tail: arr(r.diary_tail).map(x => diaryLine(x)),
    sleep: s && typeof s === 'object' && s.available !== false ? { available: true, enabled: s.enabled !== false, last: sleepRun(s.last), pending: sleepPending(s.pending), next_at: sec(s.next_at), error: str(s.error) } : null,
    flush: flushState(r.flush as Raw | null | undefined),
    screening: !!o && typeof o === 'object' && typeof o.screen === 'boolean',
    workers_progress: workersProgress(r.workers_progress),
  };
}

// ---- "Chronicle": built from the fields of the diary's lines and of the history entries — no text is
// parsed
/** One line of "Chronicle". `kind` — a kind of the diary's lines, or `text` — a change of a text (`entry` when the history
 *  has it at hand, else `file`/`by`/`op` from the line); `data` — the line's fields; `conv` — the conversation of the
 *  workspace the bot wrote to or stopped */
export interface ChronEvent { ts: number; kind: string; worker: string | null; data: Record<string, any>; entry: HistEntry | null; file?: TextKey; by?: Author; op?: string; conv?: string | null;
  /** the entry a `write_held` line is about (its `data.text`, secrets masked): the line's own text says only that an entry
   *  was held — the bot reads its diary back, and the entry must not come back to it from there */
  text?: string }
/** The kinds of the diary's lines the chronicle shows */
export const CHRON_KINDS = ['worker_started', 'worker_done', 'worker_waiting', 'worker_failed', 'budget_reached', 'chat_started', 'chat_process', 'compacted', 'adapter_restarted', 'text_changed', 'options_changed', 'proposal_added', 'proposal_accepted', 'proposal_rejected', 'sleep', 'diary_full', 'conversation_message', 'conversation_stopped',
  // the write before compaction (done, or skipped), an entry held by the screening, written with the owner's consent,
  // declined
  'context_flush', 'flush_skipped', 'write_held', 'write_released', 'write_dropped',
  // a task closed, by the bot or by the owner (agentd botitems.rs; at most 20 such lines a day); the owner answered the
  // bot's question on a task (an option by its number alone — its name is the bot's words —, or in words)
  'item_closed', 'item_answered',
  // a worker hit the usage limit of its account (`window`, `resets_at`, `pool`, `cost_usd`)
  'worker_limit',
  // the bot removed a copy of the repository it made for its workers (`copy`, `branch`, `path`, `branch_deleted`)
  'copy_removed',
  // the chain of continuations after the limit ended — the bot stands (`window`, `continued`; `ref` — the conversation); the owner's pause put
  // and lifted, "Stop everything" (`by`; `interrupted`, `unconfirmed`, `workers`; `late` — it reached the workspace with its settings,
  // `continuations`); the core's spending stop put, held by another limit, lifted (`reason`, `reason_was`; `stale`)
  'limit_stopped', 'paused', 'unpaused', 'stopped_all', 'host_limit', 'host_limit_over',
  // a worker's going on by itself called off — its continuation after the limit (`limit_called_off`: `by`, `continues_at`, `title`), what
  // waited in its queue for the owner's pause alone (`queue_called_off`: `by`, `title`); `ref` — the worker —; a conversation or a worker
  // gone on after the limit (`limit_over`: `n`, `continues`, `title`; `ref` — the conversation or the worker)
  'limit_called_off', 'queue_called_off', 'limit_over',
  // a chat of the bot went to another engine (`from`, `to`; `back` — to the one it had just left); `ref` — the chat
  'engine_switched'] as const;
// (`copy_removed` named no worker — its line had no `ref` —, the API lists it among the workers' kinds, its `ref` is the worker that
// worked in the copy last)
const WORKER_KINDS = new Set(['worker_started', 'worker_done', 'worker_waiting', 'worker_failed', 'budget_reached', 'worker_limit', 'copy_removed', 'limit_called_off', 'queue_called_off']);
/** A conversation the bot did not start: it wrote to it or stopped it (reading is not told — it would flood the line) */
const CONV_KINDS = new Set(['conversation_message', 'conversation_stopped',
  // (the bot stands at the end of the chain of continuations in this conversation of its own — named by `ref`)
  'limit_stopped',
  // (gone on after the limit — a conversation of its own, or a worker: the line does not say which, the tree does)
  'limit_over', 'engine_switched']);
/** The proposal lines of a held entry, should an adapter write them too: its own lines tell it */
const PROPOSAL_KINDS = new Set(['proposal_added', 'proposal_accepted', 'proposal_rejected']);
/** A text change the diary names is told once, from its history entry; a change by the sleep is told by the `sleep` line
 *  (it has the numbers); the history's own entries come in too — with the diary off they are all there is. An entry
 *  written with the owner's consent is told by its `write_released` line, not again as a change of the text. */
export function chronicle(lines: DiaryLine[], history: HistEntry[]): ChronEvent[] {
  const byKey = new Map(history.map(e => [e.key, e]));
  const told = new Set<number>();
  const released = new Set<number>();
  const held = new Set<string>();
  for (const l of lines) {
    if (l.kind === 'write_released') { const key = num(l.data.ts); if (key != null) released.add(key); }
    if ((l.kind === 'write_held' || l.kind === 'write_released' || l.kind === 'write_dropped') && typeof l.data.id === 'string') held.add(l.data.id);
  }
  const out: ChronEvent[] = [];
  for (const l of lines) {
    if (!l.kind || !(CHRON_KINDS as readonly string[]).includes(l.kind)) continue;
    if (l.kind === 'text_changed') {
      const key = num(l.data.ts) ?? (l.ref ? Number(l.ref) : null);
      if (key != null) told.add(key);
      if (l.data.by === 'sleep' || (key != null && released.has(key))) continue;
      const e = key != null ? byKey.get(key) ?? null : null;
      out.push({ ts: l.ts, kind: 'text', worker: null, data: l.data, entry: e, file: e?.file ?? textKey(l.data.file), by: e?.by ?? author(l.data.by), op: e?.op ?? str(l.data.op) ?? '' });
      continue;
    }
    if (PROPOSAL_KINDS.has(l.kind) && typeof l.data.id === 'string' && held.has(l.data.id)) continue;
    if (l.kind === 'write_released') { const key = num(l.data.ts); if (key != null) told.add(key); }
    out.push({ ts: l.ts, kind: l.kind, worker: WORKER_KINDS.has(l.kind) ? l.ref : null, data: l.data, entry: null, conv: CONV_KINDS.has(l.kind) ? l.ref : null, ...(l.kind === 'write_held' && typeof l.data.text === 'string' ? { text: l.data.text } : {}) });
  }
  const sleepLines = lines.some(l => l.kind === 'sleep');
  for (const h of history) if (!told.has(h.key) && !(h.by === 'sleep' && sleepLines)) out.push({ ts: h.ts, kind: 'text', worker: null, data: {}, entry: h, file: h.file, by: h.by, op: h.op });
  return out;
}

// ---- the calls (OWN = /agents/api: the service, which passes them to the workspace's agentd)
const B = (id: string) => `/bots/${encodeURIComponent(id)}`;
export interface SleepAnswer extends SleepCounts { result: BotSleepResult; proposals: number; reason: string | null; cost_usd: number | null; line: string }
export const botCtx = {
  /** `thread` — the conversation open next to the common chat whose context is asked for (its session's id); without it
   *  the answer is about the common chat. The service answers 404 in its own words when the bot has no such conversation
   *  open (closed meanwhile, on this device or another). */
  context: async (id: string, thread?: string | null) => readContext(await own<ContextAnswer>('GET', `${B(id)}/context${thread ? `?thread=${encodeURIComponent(thread)}` : ''}`)),
  /** the owner's edit of a text; the answer's `text` is the text as saved */
  putText: async (id: string, key: TextKey, text: string) => { const r = await own<Raw>('PUT', `${B(id)}/texts/${key}`, { text }); return { text: str(r?.text) ?? text, chars: num(r?.chars), limit: num(r?.limit) }; },
  history: async (id: string, file: TextKey, limit = 20, before?: HistEntry) => {
    const r = await own<Raw>('GET', `${B(id)}/history?file=${file}&limit=${limit}${before ? `&before=${before.key}` : ''}`);
    return { entries: arr(r?.entries).map(histEntry), more: r?.more === true };
  },
  /** one entry with the text before and after it (null — that version was not kept) */
  version: async (id: string, e: HistEntry) => { const r = await own<Raw>('GET', `${B(id)}/history/${e.key}`); return { before: str(r?.before), after: str(r?.after) }; },
  /** "bring this version back" — the text after the entry; `before` — the text before it (the "undo" of a
  line) */
  restore: (id: string, e: HistEntry, to: 'after' | 'before' = 'after') => own<Raw>('POST', `${B(id)}/history/${e.key}/restore`, { to }),
  diaryDays: async (id: string) => { const r = await own<Raw>('GET', `${B(id)}/diary`); return arr(r?.days).map(x => ({ day: str(x.day) ?? '', lines: int(x.lines) })); },
  diaryDay: async (id: string, day: string) => { const r = await own<Raw>('GET', `${B(id)}/diary?day=${encodeURIComponent(day)}`); return arr(r?.lines).map(x => diaryLine(x, day)); },
  decide: (id: string, pid: string, accept: boolean) => own<Raw>('POST', `${B(id)}/proposals/${encodeURIComponent(pid)}/${accept ? 'accept' : 'reject'}`),
  /** "Sort out now": one call of a model, up to a few minutes; a refusal comes back as words (an error) */
  sleepNow: async (id: string): Promise<SleepAnswer> => { const r = await own<Raw>('POST', `${B(id)}/sleep`); return { result: (RESULTS.includes(r?.result) ? r.result : 'applied') as BotSleepResult, proposals: int(r?.proposals), reason: str(r?.reason), cost_usd: num(r?.cost_usd), line: str(r?.line) ?? '', ...counts(r ?? {}) }; },
  sleepDecide: (id: string, accept: boolean) => own<Raw>('POST', `${B(id)}/sleep/${accept ? 'accept' : 'reject'}`),
};
