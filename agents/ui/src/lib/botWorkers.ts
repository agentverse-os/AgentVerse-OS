// A bot's workers on any engine. The engines a bot gives work to are its record's `worker_engines` (the first the default; a
// record of a service from before has none — Claude Code alone); what a worker can be on an engine is the workspace's catalog:
// `worker` of each engine — for the owner's "ask" (`default`) and "on their own" (`auto`) the permission mode it starts in
// (null: it does not start), the checks between it and the workspace, whether only a bot with hands starts it; whether the
// core keeps a pool of accounts for the engine. An adapter from before sends no `worker`: its workers run on Claude Code,
// whatever the record says. A worker's record says its engine, its model, its permission mode, its way in (`bot.entry`), the
// limit it hit (`limit_hit`) and its turns without a price (`unpriced_turns`). All of it is the workspace's word: read within
// bounds here, said as text, never markup.
import type { Bot, Engine, SessionInfo } from './api';
import { bounded } from './bounds';

/** The engines a worker may run on (agents bots.rs `WORKER_ENGINES`; DeepSeek Harness — its workers, no bot) */
export const WORKER_ENGINES: readonly string[] = ['claude', 'codex', 'pi', 'omp', 'antigravity', 'dsh'];
/** What stands between a worker and the workspace on its engine (agentd bots.rs `Checks`): the engine asks the owner; Claude
 *  Code's auto mode checks each action; Codex's sandbox — on its own inside its directory, off the network, it asks to go
 *  beyond; nothing at all; it cannot work so (it cannot ask) */
export type Checks = 'asks' | 'auto_mode' | 'sandbox' | 'none' | 'cannot';
const CHECKS: readonly string[] = ['asks', 'auto_mode', 'sandbox', 'none', 'cannot'];
/** The owner's choice for the workers in the catalog's words: "ask" — `default`, "on their own" —
`auto` */
export type Choice = 'default' | 'auto';
export const choiceOf = (m: 'ask' | 'auto' | string | null | undefined): Choice => (m === 'auto' ? 'auto' : 'default');
/** One row of the table: the permission mode a worker starts in (null — it does not start), its checks, whether only a bot
 *  with hands starts it; `rank` — how many checks it has among the modes, when the catalog says */
export interface ModeRow { permission_mode: string | null; checks: Checks; full_only: boolean; rank?: number }
/** `ranks` — how many checks a permission mode the table has no row for has, by its name, when the catalog says (`plan`,
 *  `acceptEdits`, `dontAsk`…) */
export interface EngineWorker { modes: Partial<Record<Choice, ModeRow>>; pool: boolean; ranks?: Record<string, number> }

type Raw = Record<string, any>;
/** a permission mode as an engine names it: a short word (`default`, `auto`, `bypassPermissions`…), else none */
export const modeWord = (v: unknown): string | null => (typeof v === 'string' && /^[A-Za-z][A-Za-z_-]{0,39}$/.test(v) ? v : null);
/** The characters no view of a text shows (botItems.ts has the same set): a line could read as something else */
const INVISIBLE = /[\u200B-\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF\u180E\u061C\u00AD\u034F\u2028\u2029\u{E0000}-\u{E007F}\u{E0100}-\u{E01EF}]/gu;
/** a text of the workspace in one line: no controls, no invisible characters, its runs of blanks one space, at most `max`
 *  characters (an ellipsis where it was cut) */
export function oneLine(v: unknown, max: number): string {
  if (typeof v !== 'string') return '';
  const chars = [...v.replace(INVISIBLE, '').replace(/[\u0000-\u001F\u007F-\u009F]/g, ' ').replace(/\s+/g, ' ').trim()];
  return chars.length > max ? `${chars.slice(0, max - 1).join('')}…` : chars.join('');
}

/** `worker` of an engine of the catalog, read leniently: the rows of the two choices that read (a row of no known shape is
 *  left out — not guessed), the pool. Null — no worker runs on the engine (`worker: null`), an adapter from before (no
 *  `worker`), or a value of no known shape */
export function engineWorker(e: Engine | null | undefined): EngineWorker | null {
  const w = e?.worker as Raw | null | undefined;
  if (!w || typeof w !== 'object' || Array.isArray(w)) return null;
  const m = w.modes && typeof w.modes === 'object' && !Array.isArray(w.modes) ? (w.modes as Raw) : {};
  const modes: Partial<Record<Choice, ModeRow>> = {};
  for (const c of ['default', 'auto'] as const) {
    const r = m[c];
    if (!r || typeof r !== 'object' || !CHECKS.includes(r.checks)) continue;
    const pm = r.permission_mode === null ? null : modeWord(r.permission_mode);
    if (pm === null && r.permission_mode !== null) continue;
    const rank = rankWord(r.rank);
    modes[c] = { permission_mode: pm, checks: r.checks, full_only: r.full_only === true, ...(rank != null ? { rank } : {}) };
  }
  // (the ranks of the modes by their names — a short word each, a small whole number, a few of them)
  const ranks: Record<string, number> = {};
  const rw = w.ranks && typeof w.ranks === 'object' && !Array.isArray(w.ranks) ? Object.entries(w.ranks as Raw).slice(0, 32) : [];
  for (const [k, v] of rw) { const n = rankWord(v); if (modeWord(k) && n != null) ranks[k] = n; }
  return Object.keys(modes).length ? { modes, pool: w.pool === true, ...(Object.keys(ranks).length ? { ranks } : {}) } : null;
}
/** a rank of the checks the catalog names: a whole number from 0 to 99, else none */
const rankWord = (v: unknown): number | null => (typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 99 ? v : null);
/** The adapter of the workspace knows the workers on other engines: its catalog carries `worker` (an engine no worker runs on
 *  carries `null`). None does — an adapter from before: its workers run on Claude Code only. A list that is empty is no
 *  catalog read (`null`: not known) */
export function knowsWorkers(list: Engine[] | null | undefined): boolean | null {
  if (!list?.length) return null;
  return list.some(e => e.worker !== undefined);
}
const mirrorRow = (permission_mode: string | null, checks: Checks): ModeRow => ({ permission_mode, checks, full_only: checks === 'none' });
/** What "ask / on their own" is on each engine — the mirror of `WORKER_MODES` in agentd/src/bots.rs (and of its `has_pool`, as
 *  `poolOf` mirrors it): change them together. The words of a worker's rights do not wait for the workspace's catalog: while it is
 *  not read (a stopped workspace, an agent that does not answer) the form and the facts say what this table says; a catalog that is
 *  read is the word over it (`workerOf`). `full_only` — the checks `none`, as `engine_worker` gives it */
export const WORKER_MODES: Readonly<Record<string, EngineWorker>> = {
  claude: { modes: { default: mirrorRow('default', 'asks'), auto: mirrorRow('auto', 'auto_mode') }, pool: true },
  codex: { modes: { default: mirrorRow('default', 'sandbox'), auto: mirrorRow('bypassPermissions', 'none') }, pool: true },
  antigravity: { modes: { default: mirrorRow(null, 'cannot'), auto: mirrorRow('auto', 'none') }, pool: true },
  pi: { modes: { default: mirrorRow('default', 'none'), auto: mirrorRow('default', 'none') }, pool: false },
  omp: { modes: { default: mirrorRow('default', 'asks'), auto: mirrorRow('default', 'asks') }, pool: false },
  // (it always runs read-only and asks for each edit, each command that changes anything and the network — under "on their
  // own" too)
  dsh: { modes: { default: mirrorRow('default', 'asks'), auto: mirrorRow('default', 'asks') }, pool: false },
};
/** What a worker can be on an engine: the catalog's `worker` when the catalog is read and its adapter knows the workers, else
 *  the mirror of the adapter's table (`WORKER_MODES`); null — the catalog says no worker runs there, or none of the six */
export function workerOf(catalog: Engine[] | null | undefined, engine: string): EngineWorker | null {
  if (knowsWorkers(catalog) === true) return engineWorker(catalog!.find(e => e.id === engine));
  return WORKER_MODES[engine] ?? null;
}
/** A permission mode the table has no row for, that means no checks on any engine: what the facts say of it, and its place
 *  among the modes for a narrowing (agentd bots.rs `guard` — the floor) */
export const NO_CHECKS_MODE = 'bypassPermissions';

// ---- a narrowing: what saving the bot's settings does to the workers that run
/** How many checks stand behind a row (agentd bots.rs `guard`): none, or a worker that cannot work so — 0; Claude Code's auto
 *  mode — 1; asking the owner, a sandbox — 3; the catalog's own rank first */
const CHECKS_RANK: Record<Checks, number> = { none: 0, cannot: 0, auto_mode: 1, asks: 3, sandbox: 3 };
const rowRank = (r: ModeRow): number => r.rank ?? CHECKS_RANK[r.checks];
/** How many checks stand behind a worker in permission mode `mode` on its engine: its row's — a mode of the table —; one the
 *  catalog ranks by its name; none at all for bypassPermissions; null — not known (a mode set by hand that the catalog does
 *  not rank: the adapter ranks it by its name, the app cannot tell). A catalog that ranks the names ranks them all: a name it
 *  does not list is 0 (agentd bots.rs `guard`: any other name — rank 0) */
export function rankOf(w: EngineWorker | null, mode: string): number | null {
  for (const c of ['default', 'auto'] as const) { const r = w?.modes[c]; if (r && r.permission_mode === mode) return rowRank(r); }
  const named = w?.ranks?.[mode];
  return named != null ? named : w?.ranks || mode === NO_CHECKS_MODE ? 0 : null;
}
/** How saving the settings narrows a worker that runs, by the rule the adapter stops one by when the settings are written
 *  (agentd bots.rs `narrow`, `worker_now`, `looser`, `guard`): its engine is no longer among the bot's (`engine`); the owner's
 *  choice there starts none (`cannot`: Antigravity, which cannot ask); it would act without any checks and the bot is a
 *  dispatcher (`unchecked`); it runs in a mode with fewer checks than the choice gives (`looser`); `maybe` — its mode is set
 *  by hand and not ranked: it may be stopped. Null — it goes on. `set` — the settings as they will be saved */
export type Narrowing = 'engine' | 'cannot' | 'unchecked' | 'looser' | 'maybe';
export interface NarrowSet { mode: 'dispatcher' | 'full'; choice: Choice; engines: readonly string[] }
export function narrowingOf(catalog: Engine[] | null | undefined, set: NarrowSet, w: SessionInfo): Narrowing | null {
  if (!set.engines.includes(w.agent)) return 'engine';
  const ew = workerOf(catalog, w.agent); const row = ew?.modes[set.choice];
  if (!row) return 'engine';
  if (row.permission_mode === null || row.checks === 'cannot') return 'cannot';
  if (row.full_only && set.mode === 'dispatcher') return 'unchecked';
  // (a record without a mode is in `default`, as the adapter reads it; a mode of no known shape is not ranked)
  const mode = w.permission_mode == null ? 'default' : modeWord(w.permission_mode);
  const have = mode == null ? null : rankOf(ew, mode);
  return have == null ? 'maybe' : have < rowRank(row) ? 'looser' : null;
}
/** A worker whose engine cannot load its conversation back (pi, Oh My Pi — ACP without `loadSession`): stopped, it loses it.
 *  Not DeepSeek Harness: it resumes its session (agentd bots.rs `resumes_whole`) */
export const losesConversation = (engine: string): boolean => engine === 'pi' || engine === 'omp';
/** The engines of the workers a record names: its list, ids of the six each once (the service's rule; anything else the app
 *  does not show as a choice); a record of a service from before — Claude Code alone (shown, not written) */
export function enginesOf(b: Pick<Bot, 'worker_engines'> | null | undefined): string[] {
  const l = b?.worker_engines;
  if (!Array.isArray(l)) return ['claude'];
  return [...new Set(l.filter((x): x is string => typeof x === 'string' && WORKER_ENGINES.includes(x)))];
}
/** The engines a worker of a bot whose workers take any installed engine (`worker_any`) runs on — the service's word "effective"
 *  (agents bots.rs `settings_body`): the catalog's that carry a worker and are not `installed: false`, in its order */
export function installedWorkers(list: Engine[] | null | undefined): string[] {
  return (list ?? []).filter(e => e.installed !== false && engineWorker(e)).map(e => e.id);
}
/** …in the order the service writes them for the adapter (`settings_body`): the owner's first when it is one of them, else the bot's
 *  own engine when it is, then the others in the catalog's order — the first is what a worker gets when the bot names none */
export function anyEngines(installed: readonly string[], first: string | undefined, agent: string): string[] {
  const head = first && installed.includes(first) ? first : installed.includes(agent) ? agent : installed[0];
  return head ? [head, ...installed.filter(x => x !== head)] : [];
}
/** Whether a worker starts on an engine for this bot: `ok`; `cannot` — the owner's choice there starts none (Antigravity
 *  while the choice is to ask); `dispatcher` — only a bot with hands starts it, and the bot is a dispatcher; `unknown` — the
 *  catalog has no row for the choice */
export type Starts = 'ok' | 'cannot' | 'dispatcher' | 'unknown';
export function startsOn(w: EngineWorker | null, choice: Choice, mode: 'dispatcher' | 'full'): Starts {
  const r = w?.modes[choice];
  if (!r) return 'unknown';
  if (r.permission_mode === null || r.checks === 'cannot') return 'cannot';
  return r.full_only && mode === 'dispatcher' ? 'dispatcher' : 'ok';
}
/** The row a worker in permission mode `mode` runs by on its engine: the owner's choice now first, then the other one (it
 *  began under it) — agentd bots.rs `worker_mode_running`; null — a mode the table has no row for (the owner set it by hand) */
export function rowOf(w: EngineWorker | null, mode: string | null, choice: Choice): ModeRow | null {
  if (!w) return null;
  const m = mode ?? 'default'; const now = w.modes[choice]; const other = w.modes[choice === 'auto' ? 'default' : 'auto'];
  return now?.permission_mode === m ? now : other?.permission_mode === m ? other : null;
}

/** A worker's way in (`bot.entry`): the bot's conversation's, on its engine; the workspace's own (the project's gate); another
 *  account (the core moved it to one of the pool, or the owner gave it one) */
export type Entry = 'chat' | 'workspace' | 'account';
export const entryOf = (s: SessionInfo | null | undefined): Entry | null => { const e = s?.bot?.entry; return e === 'chat' || e === 'workspace' || e === 'account' ? e : null; };
/** How long after its mark the core may still be moving a worker of an engine with a pool to a free account: the adapter's
 *  `LIMIT_MOVE_SECS` (the core looks every 10 s, finds an account, stops the conversation and starts it again) */
export const LIMIT_MOVE_SECS = 90;
/** A mark of a limit as long as the platform keeps it: a week without a reset time (agentd session.rs `limit_hit_expired`) */
const LIMIT_KEPT_SECS = 7 * 86_400;
/** How far ahead of this device's clock a mark is still a fresh one: the clocks of a workspace and of a phone differ by
 *  seconds; a mark further ahead is "from the future" and moves nothing */
export const LIMIT_SKEW_SECS = 60;
/** How long a page waits at most before it looks at a limit again: a reset more than a day off, a mark kept a week */
const LIMIT_LOOK_SECS = 3600;
/** when a limit resets: RFC 3339 (the event, Claude Code's mark), or a number (seconds or milliseconds) — within what can be
 *  true (bounds.ts); else null */
export function resetsOf(v: unknown): number | null {
  if (typeof v === 'number') return bounded(v, 'time');
  if (typeof v !== 'string' || v.length > 40 || !/^\d{4}-\d\d-\d\dT\d\d:\d\d/.test(v)) return null;
  const t = Date.parse(v);
  return Number.isFinite(t) ? bounded(t, 'time') : null;
}
/** The limit a worker hit, as the owner reads it: `moving` — the first 90 s after its mark, on an engine whose account pool
 *  the core keeps, it may be moving to a free account (a mark more than a minute "from the future" moves nothing; one a few
 *  seconds ahead is a workspace's clock ahead of the device's); then it stands — `until` its reset, when the mark says. A
 *  mark whose reset is past, or older than the platform keeps one, is no limit any more. `now` — the clock of the moment it
 *  is counted, seconds (never a time kept from before) */
export interface Limit { moving: boolean; until: number | null }
export function limitOf(s: SessionInfo | null | undefined, pool: boolean, now: number): Limit | null {
  const h = s?.limit_hit;
  if (!h || typeof h !== 'object' || Array.isArray(h)) return null;
  const at = bounded(h.at, 'time'); const until = resetsOf(h.resets_at);
  if (until != null ? until <= now : at != null && now - at >= LIMIT_KEPT_SECS) return null;
  return { moving: pool && at != null && at <= now + LIMIT_SKEW_SECS && now - at < LIMIT_MOVE_SECS, until };
}
/** When what is said of a limit changes next, seconds from `now`: the end of the time of a move, its reset, the end of the
 *  week a mark without one is kept — an hour away at most (a page open longer looks again); null — never. `at` — the time of
 *  its mark */
export function limitNext(l: Limit, at: number | null, now: number): number | null {
  const next = l.moving && at != null ? at + LIMIT_MOVE_SECS : l.until ?? (at != null ? at + LIMIT_KEPT_SECS : null);
  return next == null ? null : Math.min(Math.max(0, next - now), LIMIT_LOOK_SECS);
}
/** When what is said of the limits of a list of workers changes next, seconds from `now` (the soonest of `limitNext`, an hour
 *  away at most); null — never. Only the workers the app says anything of (`factsOn`) */
export function limitsNext(list: readonly SessionInfo[], catalog: Engine[] | null | undefined, now: number): number | null {
  let soon: number | null = null;
  for (const w of list) {
    if (!factsOn(catalog, w)) continue;
    const l = limitOf(w, poolOf(workerOf(catalog, w.agent), w.agent), now); const next = l ? limitNext(l, bounded(w.limit_hit?.at, 'time'), now) : null;
    if (next != null && (soon == null || next < soon)) soon = next;
  }
  return soon;
}
/** The model a worker's record names: one line, at most 100 characters (agentd `MODEL_MAX`); null — none yet (a worker on
 *  another engine before its first turn: the engine or the gate picks one) */
export const modelOf = (s: SessionInfo | null | undefined): string | null => oneLine(s?.model, 100) || null;
/** Its turns without a price (a safe count; 0 — none) */
export const unpricedOf = (s: SessionInfo | null | undefined): number => bounded(s?.unpriced_turns, 'count') ?? 0;
/** Whether the app says what a worker runs on (its engine, model, mode, way in, limit): the adapter knows the workers on other
 *  engines (its catalog carries `worker`), or — the catalog not read (a stopped workspace) — the record carries what only such
 *  an adapter writes (`bot.entry`, `unpriced_turns`). An adapter from before: nothing new is drawn */
export function factsOn(catalog: Engine[] | null | undefined, w: SessionInfo): boolean {
  const k = knowsWorkers(catalog);
  return k === true || (k === null && (entryOf(w) != null || typeof w.unpriced_turns === 'number'));
}
/** Whether a worker's engine keeps an account pool: the catalog's word, else the core's own table (agentd bots.rs `has_pool`,
 *  cloudd failover.rs `provider_of_agent`) */
export const poolOf = (w: EngineWorker | null, engine: string): boolean => (w ? w.pool : engine === 'claude' || engine === 'codex' || engine === 'antigravity');

// ---- the feed: the events of a worker
/** A start its engine refused, in a `worker_failed` event (agentd bots.rs `start_failed`: "the worker did not start: its engine
 *  refused — <the engine's words>", the words one line of at most 300): the words, '' — none; null — not a refused start. The
 *  event says so by its field (`reason: "refused"`); without it — an older adapter — only a summary of one line, the words
 *  after the adapter's phrase 300 at most, is one: the worker's own last words (`exited`, a turn that failed) may begin with
 *  the phrase too, and are not taken for the engine's. Another reason (`narrowed`) is none */
const REFUSED = /^the worker did not start: its engine refused(?: — ([\s\S]*))?$/;
export function refusalOf(reason: unknown, summary: string): string | null {
  const s = summary.trim(); const m = REFUSED.exec(s); const words = m?.[1] ?? '';
  if (reason === 'refused') return m ? oneLine(words, 300) : '';
  if (reason != null) return null;
  return m && !s.includes('\n') && [...words].length <= 300 ? oneLine(words, 300) : null;
}
/** The engine a tool's answer names (`start_worker` → `engine`): one of the six, else none */
export const engineNamed = (v: unknown): string | null => (typeof v === 'string' && WORKER_ENGINES.includes(v) ? v : null);
