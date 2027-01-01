// What holds a bot and its conversations, in the owner's words: the pause of the usage limit of a sign-in — a conversation or a
// worker of a bot waits for the reset and goes on by itself (`waits_for: "limit"`, `limit_until`; the notes of the feed, the
// queue's continuations, the events of a worker) —, the owner's "Pause" and "Stop everything" (the bot's record: `paused`,
// `paused_at`, `paused_by`; `waits_for: "pause"`; the answers of the routes), the wait of a bot's settings after its adapter's
// start (`waits_for: "settings"`), the owner's end of a wait. Everything here is the workspace's or the service's word: read within
// bounds, said in the app's own words, never markup; a field of no known shape says nothing — the way of before.
import { plainId, type Bot, type QueuedItem, type SessionEvent, type SessionInfo } from './api';
import { bounded } from './bounds';
import { t, tn, fmt } from './i18n';
import { when, whenWords } from './state.svelte';
import { oneLine } from './botWorkers';
import { botTool, toolJson } from './bots';
import { spendNote, lateDid, accountNote, limitMoveNote } from './botLimits';

/** The continuations in a row the adapter makes before the bot stands (agentd botlimit.rs `CHAIN_MAX`: "after 5") */
export const CHAIN_MAX = 5;

// ---- the owner's pause
/** The pause of a bot: by "Pause" (`owner`) or "Stop everything" (`stop_all`), and since when (seconds; null — not said); `holds:
 *  false` — the running workspace's agent is an older one: the pause does not hold there (state.svelte.ts `botStatus`) */
export interface Pause { by: 'owner' | 'stop_all'; at: number | null; holds?: boolean }
/** The owner's pause as the bot's record has it: `paused: true` (anything else — not paused); `paused_by` of no known word reads as
 *  the owner's "Pause", `paused_at` that cannot be true — no time */
export function pauseOf(b: Pick<Bot, 'paused' | 'paused_at' | 'paused_by'> | null | undefined): Pause | null {
  if (b?.paused !== true) return null;
  return { by: b.paused_by === 'stop_all' ? 'stop_all' : 'owner', at: bounded(b.paused_at, 'time') };
}
/** "Paused since 14:05" / "Everything stopped at 14:05 — paused"; `line` — the words of a line of the list, in lower
case */
export function pauseWords(p: Pause, line = false): string {
  const base = `pz.${line ? 'line' : 'state'}.`;
  if (!p.at) return t(base + (p.by === 'stop_all' ? 'stopBare' : 'bare'));
  return whenWords(base + (p.by === 'stop_all' ? 'stop' : 'owner'), p.at);
}

// ---- what holds a conversation (its record: `waits_for`, `limit_until`)
/** When the usage limit of its account lets a bot's conversation or worker go on (its record's `limit_until`, ms → seconds);
 *  null — none, or not a time that can be true */
export const limitUntil = (s: Pick<SessionInfo, 'limit_until'> | null | undefined): number | null => bounded(s?.limit_until, 'time');
/** … and until when it holds the queue of a chat that is no bot's (`queue_until`) */
export const queueUntil = (s: Pick<SessionInfo, 'queue_until'> | null | undefined): number | null => bounded(s?.queue_until, 'time');
/** What holds a conversation by its record: the owner's pause (`stop` — "Stop everything", by the bot's record), the wait of its
 *  settings after the adapter's start, the core's spending stop (`spend`, said by the bot's verdict — botLimits.ts), the usage limit —
 *  with `until` when the limit holds whatever the word is: the owner's message waits for that reset too. A slot and a budget are said
 *  the way of before; null — none */
export type Held = { kind: 'limit' | 'pause' | 'settings' | 'spend' | 'off' | 'day'; stop: boolean; until: number | null;
  /** (`offHold`) `off` — a worker whose going on is called off, held by the core's spending stop or the wait of its settings: their word
   *  first, "it does not go on by itself" beside it; `pause` — one called off at the bot's pause: the lifting does not start it, the
   *  owner's word goes past the pause and does */
  also?: 'off' | 'pause' };
/** A worker whose going on by itself is called off, by its record (`continues: false` — the bot's `stop_worker`, "Stop everything", the
 *  owner's stop or narrowing): it does not go on by itself, at the limit's reset either, until a message comes into its queue. Never one
 *  at work — an older adapter could leave the word on one —, and only a worker */
export const offOf = (s: SessionInfo | null | undefined): boolean => !!s && s.bot?.kind === 'worker' && s.continues === false && !(s.status === 'working' || s.status === 'starting' || s.status === 'waiting');
/** The midnight the bot's day budget puts a worker's going on off until, by its record (`waits_for: "day_budget"`, `wait_until` — ms →
 *  seconds; the workspace's midnight); null — none, or not a time that can be true */
export const dayUntil = (s: Pick<SessionInfo, 'waits_for' | 'wait_until'> | null | undefined): number | null => (s?.waits_for === 'day_budget' ? bounded(s.wait_until, 'time') : null);
/** "stopped — goes on when it is written to"; "…; the usage limit of the sign-in holds until 16:00" only next to the limit's time
 *  (`until`): its going on may be called off with no limit at all (what waited for the owner's pause alone) */
export const offWords = (until: number | null): string => (until ? whenWords('pz.wk.offLimit', until) : t('pz.wk.off'));
/** What goes first for a worker whose going on is called off (`offOf`) — one rule for all its places: its facts on "Work" and in the
 *  strip of its conversation, its line under the bot, the line of state and the words under the composer of its conversation, the cards
 *  of its queue. `off` — no hold, the usage limit, the owner's pause (and the day budget, which the adapter never gives beside it):
 *  "stopped — goes on when it is written to", the pause never named as what it waits for — at the lifting it does not go by itself;
 *  `spend` — the core's spending stop (`host_limit`), `settings` — the wait of its settings: the hold's word first, "it does not go on
 *  by itself" beside it where there is room, never "goes on when it is written to". Null — its going on is not called off */
export type OffHold = 'off' | 'spend' | 'settings';
export const offHold = (s: SessionInfo | null | undefined): OffHold | null => (!s || !offOf(s) ? null : s.waits_for === 'host_limit' ? 'spend' : s.waits_for === 'settings' ? 'settings' : 'off');
/** The words of a worker called off in its facts, on its line and in the line of state of its conversation, by `offHold`: "stopped —
 *  goes on when it is written to" (with the limit's time when `until`), or the hold's word first — "the spending limit of the
 *  platform — it does not go on by itself", "waits for its settings — it does not go on by itself" */
export const offHoldWords = (oh: OffHold, until: number | null): string => (oh === 'off' ? offWords(until) : t('pz.wk.offHeld', { held: t(oh === 'spend' ? 'bots.th.st.waiting_host_limit' : 'bots.th.st.waiting_settings') }));
/** The label of a card of the queue of a worker called off (`heldOf` with kind `off`, or `also: 'off'`): nothing of its queue goes by itself
 *  — a message into it would have dropped the word — "does not go by itself — the worker is stopped", after the word of a hold that holds
 *  the owner's word too; null — not called off */
export function offQueueWord(h: Held | null): string | null {
  if (h?.kind === 'off') return t('pz.q.off');
  return h?.also === 'off' ? t('pz.q.offHeld', { held: t(h.kind === 'spend' ? 'bots.th.st.waiting_host_limit' : 'bots.th.st.waiting_settings') }) : null;
}
/** "goes on at 00:00 — the bot’s day budget" by the record's time, as this device's clock has it (the workspace's midnight may be another
 *  hour here), with the date when it is not today; no time that can be true — "waits for the bot’s day budget" */
export const dayWord = (s: Pick<SessionInfo, 'waits_for' | 'wait_until'> | null | undefined): string => { const at = dayUntil(s); return at ? whenWords('pz.wk.dayBot', at) : t('bots.th.st.waiting_day'); };
/** the first letter of a line a capital one: the words of a worker's line said as a sentence under the composer */
const cap = (s: string): string => s.charAt(0).toLocaleUpperCase() + s.slice(1);
export function heldOf(s: SessionInfo | null | undefined, bot: Pick<Bot, 'paused' | 'paused_at' | 'paused_by'> | null | undefined): Held | null {
  if (!s) return null;
  const w = s.waits_for; const until = w === 'slot' ? null : limitUntil(s);
  // (a worker whose going on is called off — by one rule for all its places, `offHold`: with no hold, the limit or the owner's pause it
  // goes first — the pause does not start it at its lifting —; the core's spending stop and the wait of the settings go first, with it
  // beside them)
  const oh = offHold(s);
  if (oh === 'off') return { kind: 'off', stop: false, until, ...(w === 'pause' ? { also: 'pause' as const } : {}) };
  const also = oh ? { also: 'off' as const } : {};
  if (w === 'pause') return { kind: 'pause', stop: pauseOf(bot)?.by === 'stop_all', until };
  if (w === 'settings') return { kind: 'settings', stop: false, until, ...also };
  if (w === 'host_limit') return { kind: 'spend', stop: false, until, ...also };
  // (the bot's day budget puts a worker's going on off until a midnight — `until` is that time, not a limit's)
  if (w === 'day_budget') return { kind: 'day', stop: false, until: dayUntil(s) };
  if (w === 'limit' || (until != null && w !== 'slot' && w !== 'budget')) return { kind: 'limit', stop: false, until };
  return null;
}
/** The words under the composer: "Goes at 14:00 — the usage limit of the sign-in", "The usage limit of the sign-in holds — write to it or
 *  change the sign-in", "The bot is paused — your message goes through" (after "Stop everything": "…a new message goes through, the ones
 *  queued before wait"), and the limit's time with a pause or the wait of the settings — the owner's message waits for it. A worker called
 *  off — "Stopped — goes on when it is written to" (and until when the limit holds) —, one the day budget puts off — "Goes on at 00:00 — the
 *  bot's day budget". One called off at the bot's pause — it does not go at the lifting, the owner's word goes past the pause and starts it;
 *  one called off under the core's stop or the wait of its settings — their words, then "The worker is stopped — it does not go on by
 *  itself". `spend` — the words of the core's stop by its verdict (botLimits.ts `spendComposerWords`) */
export function composerWords(h: Held, spend?: string): string {
  if (h.kind === 'off') return h.also === 'pause' ? (h.until ? whenWords('pz.c.offPausedLimit', h.until) : t('pz.c.offPaused')) : cap(offWords(h.until));
  if (h.kind === 'day') return cap(h.until ? whenWords('pz.wk.dayBot', h.until) : t('bots.th.st.waiting_day'));
  // (the core's stop is said by its verdict; without it, what is true either way)
  const words = h.kind === 'spend' ? spend ?? t('hl.c.held') : h.kind === 'limit' ? (h.until ? whenWords('pz.c.limit', h.until) : t('pz.c.limitHolds'))
    : h.until ? whenWords(h.kind === 'pause' ? 'pz.c.pausedLimit' : 'pz.c.settingsLimit', h.until) : t(h.kind === 'settings' ? 'pz.c.settings' : h.stop ? 'pz.c.stopped' : 'pz.c.paused');
  return h.also === 'off' ? t('pz.c.offHeld', { held: words }) : words;
}
/** The line of state of a held conversation or worker — the list's words: "paused until 14:00 (sign-in limit)", "paused", "waits for
 *  settings", "the platform’s spending limit"; a worker called off — the words of its facts with no time (`offHoldWords`) */
export function stateWords(h: Held): string {
  if (h.kind === 'limit') return limitWord(h.until);
  if (h.kind === 'off') return offWords(null);
  if (h.kind === 'day') return h.until ? whenWords('pz.wk.dayBot', h.until) : t('bots.th.st.waiting_day');
  if (h.also === 'off') return offHoldWords(h.kind === 'spend' ? 'spend' : 'settings', null);
  return t(h.kind === 'pause' ? 'bots.th.st.paused' : h.kind === 'spend' ? 'bots.th.st.waiting_host_limit' : 'bots.th.st.waiting_settings');
}
/** The word of a conversation the limit holds in a list — "paused until 14:00 (sign-in limit)", the chain ended — "the limit
holds" */
export const limitWord = (until: number | null): string => (until ? t('pz.th.limitUntil', { until: when(until) }) : t('bots.th.st.waiting_limit'));

// ---- the queue (continuations: a message the owner scheduled)
/** What a queued item is beyond what it carries: the request the limit cut, once more (`retry:<seq>`); the system's word to go on
 *  (`limit:<seq>` with `bot_event.type: "limit_over"`); a message the owner scheduled, from the host's inbox */
export type QueueKind = 'retry' | 'goOn' | 'scheduled' | null;
export function queueKind(q: Pick<QueuedItem, 'qid' | 'bot_event' | 'inbox'>): QueueKind {
  if (typeof q.qid === 'string' && q.qid.startsWith('retry:')) return 'retry';
  if (q.bot_event?.type === 'limit_over') return 'goOn';
  const i = q.inbox as unknown;
  return i === 'scheduled' || (!!i && typeof i === 'object' && (i as { kind?: unknown }).kind === 'scheduled') ? 'scheduled' : null;
}
/** the number of a continuation in its chain (`n` of `limit_over` — the diary's line, the event in the feed and the queue — and of the feed's
 *  note): 1 to `CHAIN_MAX`, else none — "continuation 77 of 5" is never said, the words go without the number (`limit_over.n` out of 1…5 —
 *  no number) */
export const chainNo = (v: unknown): number | null => (typeof v === 'number' && Number.isInteger(v) && v >= 1 && v <= CHAIN_MAX ? v : null);
/** The line of the system's word to go on (`limit_over`), in the feed and in the queue */
export function goOnWords(be: { n?: unknown } | null | undefined): string {
  const n = chainNo(be?.n);
  return n ? t('pz.ev.goOn', { n, max: CHAIN_MAX }) : t('pz.ev.goOnBare');
}

// ---- the feed: the platform's notes, by their fields (`system/agent_note`, `data`)
/** A note of the feed the app has words for: the cut of a turn and the pause (`limit`), another conversation's mark, the continuation,
 *  the end of the chain; the pause put, "Stop everything", the pause lifted; the core's spending stop put and lifted, a new sign-in
 *  taken. `kind` — for the line's mark */
export interface NoteView { kind: 'cut' | 'other' | 'continued' | 'stood' | 'paused' | 'stop' | 'unpaused' | 'spend' | 'spendOver' | 'account' | 'limitKept' | 'limitStay'; text: string;
  /** the note's own words say more than its fields (the core's of a move at a limit: when the limit resets) — the line's title */
  core?: true }
/** a count of the note (`interrupted`, `unconfirmed`, `workers`): a safe count, else 0 */
const count = (v: unknown): number => bounded(v, 'count') ?? 0;
/** "1 turn interrupted, 1 interruption of a turn not confirmed, 1 worker stopped" — or "nothing was running". `waited` of the diary's
 *  line `stopped_all`: the workers whose queue waited for the owner's pause alone and goes by itself no more — a part of its own, "1
 *  worker does not go on by itself after the pause is lifted"; no field — as before */
export function didWords(d: { interrupted?: unknown; unconfirmed?: unknown; workers?: unknown; waited?: unknown }): string {
  const parts = ([[d.interrupted, 'pz.did.turns'], [d.unconfirmed, 'pz.did.unconfirmed'], [d.workers, 'pz.did.workers'], [d.waited, 'pz.did.waited']] as const).map(([v, k]) => [count(v), k] as const).filter(([n]) => n > 0).map(([n, k]) => tn(k, n));
  return parts.length ? parts.join(', ') : t('pz.did.nothing');
}
/** The words of a note by its fields; null — a note of another kind or of no known shape: its own text, as before. `worker` — the note
 *  is in a worker's feed (the end of a chain says "The worker stopped"); `afterStop` — a note of the pause lifted that names no pause
 *  (`by`: an older adapter) follows a note of "Stop everything" in its feed (`stopLifts`); `bot` — the feed is a bot's conversation's
 *  or its worker's (it repeats a request its limit cut by itself: botLimits.ts `limitMoveNote`) */
export function noteOf(data: unknown, worker = false, afterStop = false, bot = worker): NoteView | null {
  const d = data && typeof data === 'object' && !Array.isArray(data) ? (data as Record<string, unknown>) : null;
  if (!d) return null;
  // (the core's notes of a move at a sign-in's limit, `kind` beside the words — a move, a move that moved nothing, a conversation
  // that stays; one of no known shape is its own text — not "Sign-in changed", which its `account` alone would make of it)
  if (d.kind === 'limit_move' || d.kind === 'limit_stay') return limitMoveNote(d, bot);
  // (the core's spending stop put, held by another limit now, lifted, a day old: a new sign-in taken — botLimits.ts)
  const spend = spendNote(d); if (spend) return spend;
  const acc = accountNote(d); if (acc) return { kind: 'account', text: acc };
  if (d.limit === 'continued') { const n = chainNo(d.n); return { kind: 'continued', text: n ? t('pz.n.continued', { n, max: CHAIN_MAX }) : t('pz.n.continuedBare') }; }
  if (d.waits_for === 'limit') {
    if (d.stopped === true) return { kind: 'stood', text: t(worker ? 'pz.n.stoodWorker' : 'pz.n.stood', { max: CHAIN_MAX }) };
    // (a cut names how it goes on and its number in the chain; another conversation's mark — neither)
    const cut = 'continues' in d || 'n' in d; const win = oneLine(d.window, 40);
    // (under the core's spending stop a cut promises no time: it goes on once the stop lets go — `until` is the reset of the account's
    // limit, not when it goes on)
    if (cut && d.held === 'host_limit') return { kind: 'cut', text: t(d.continues === 'retry' ? 'hl.n.cutRetry' : d.continues === 'continue' ? 'hl.n.cutGoOn' : 'hl.n.cut', { win: win ? ` (${win})` : '' }) };
    const until = bounded(d.until, 'time');
    if (!until) return null;
    if (cut) {
      const k = d.continues === 'retry' ? 'pz.n.cutRetry' : d.continues === 'continue' ? 'pz.n.cutGoOn' : 'pz.n.cut';
      return { kind: 'cut', text: whenWith(k, until, { win: win ? ` (${win})` : '' }) };
    }
    return { kind: 'other', text: whenWords('pz.n.other', until) };
  }
  if (d.paused === true) {
    // ("Stop everything" that reached the workspace with its settings: what it did then)
    if (d.by === 'stop_all' && d.late === true) return { kind: 'stop', text: t('pz.n.stopLate', { did: lateDid(d) }) };
    if (d.by === 'stop_all' && ('interrupted' in d || 'workers' in d)) return { kind: 'stop', text: t('pz.n.stop', { did: didWords(d) }) };
    return { kind: 'paused', text: t(d.by === 'stop_all' ? 'pz.n.pausedStop' : 'pz.n.paused') };
  }
  // the pause lifted: the workers "Stop everything" stopped stand (`by: "stop_all"`, or the note of the stop before it); the
  // spending limit of the host holds the bot at that moment (`held: "host_limit"`) — it starts no turn by itself all the same
  if (d.paused === false) {
    const base = t(d.held === 'host_limit' ? 'pz.n.unpausedHeld' : 'pz.n.unpaused');
    return { kind: 'unpaused', text: d.by === 'stop_all' || (d.by == null && afterStop) ? `${base} ${t('pz.stand')}` : base };
  }
  return null;
}
/** Of a feed: the notes of the pause lifted that name no pause (`by`) and whose last note of the pause put before them is
 *  "Stop everything"'s — by their `seq` */
export function stopLifts(events: readonly SessionEvent[]): Set<number> {
  const out = new Set<number>(); let stop = false;
  for (const e of events) {
    const d = e.kind === 'system' && e.subtype === 'agent_note' && e.data && typeof e.data === 'object' ? (e.data as Record<string, unknown>) : null;
    if (!d) continue;
    if (d.paused === true) stop = d.by === 'stop_all';
    else if (d.paused === false) { if (stop && d.by == null) out.add(e.seq); stop = false; }
  }
  return out;
}
/** `whenWords` (state.svelte.ts) with more places in the key: today — `{at}`, another day — the `…Day` key with `{date}`, `{time}` */
function whenWith(key: string, ts: number, more: Record<string, unknown>): string {
  const d = new Date(ts * 1000); const time = fmt.time(d);
  return d.toDateString() === new Date().toDateString() ? t(key, { ...more, at: time }) : t(`${key}Day`, { ...more, date: fmt.date(d, { day: 'numeric', month: 'short' }), time });
}

// ---- a worker held by the limit or the pause: the event `worker_limit`, the reasons of `worker_failed`, its facts
/** What comes of a worker at its limit by the fields of `worker_limit` (`continues_at`, `stood`, `day_budget`): "goes on at 14:00
 *  (sign-in limit)", "stands: the limit still holds after 5 continuations", "goes on at midnight — the day budget"; null — an event
 *  without them (an adapter from before): the words of before */
export function goesOnWords(be: { continues_at?: unknown; stood?: unknown; day_budget?: unknown; held?: unknown } | null | undefined): string | null {
  if (be?.stood === true) return t('pz.wk.stood', { max: CHAIN_MAX });
  // (under the core's spending stop no time is promised — `continues_at: null`, `held: "host_limit"`)
  if (be?.held === 'host_limit') return t('hl.wk.goesOn');
  const at = bounded(be?.continues_at, 'time');
  if (!at) return null;
  return be?.day_budget === true ? dayWords(at) : whenWords('pz.wk.continues', at);
}
/** "goes on at midnight — the day budget": the time a midnight of this device, else said */
export function dayWords(at: number): string {
  const d = new Date(at * 1000);
  return d.getHours() === 0 && d.getMinutes() === 0 && at - Date.now() / 1000 < 86400 ? t('pz.wk.day') : whenWords('pz.wk.dayAt', at);
}
/** The line of an event `worker_limit` after the worker's name, by the fields of its continuation; null — an
event without them */
export function workerLimitWords(be: { continues_at?: unknown; stood?: unknown; day_budget?: unknown; pool?: unknown; held?: unknown } | null | undefined): string | null {
  if (be?.day_budget === true && be.held !== 'host_limit') return goesOnWords(be);
  const w = goesOnWords(be); if (!w) return null;
  const at = bounded(be?.continues_at, 'time');
  if (be?.stood !== true && be?.pool === true && at) return whenWords('pz.wk.movingOr', at);
  return t('pz.wk.hit', { what: w });
}
/** The reasons of `worker_failed` the app has words for (the budget of its task and its copy gone at the reset, the owner's
 *  "Stop everything", the limit of the workers at once and its copy taken after the pause); another — null */
export const FAILED_WHY: ReadonlySet<string> = new Set(['budget', 'copy_gone', 'stopped_by_owner', 'max_workers', 'copy_in_use']);
export const failedWords = (reason: unknown): string | null => (typeof reason === 'string' && FAILED_WHY.has(reason) ? t(`pz.wf.${reason}`) : null);

/** What the bot was told of a worker's going on, and when (seconds): it goes on at `until` (`continues` — and with the bot's message
 *  that waits in its queue, `until` the reset, or none: the pause); it stands at the end of its chain (`stood`); the day budget puts
 *  it off until `until` (`day`); the bot's `stop_worker` called it off (`called_off`); "Stop everything" stopped it (`stopped`) —
 *  from the bot's feed (the events and the answers of its tools) and from its diary */
export interface WorkerSaid { worker: string; at: number; kind: 'continues' | 'stood' | 'day' | 'called_off' | 'stopped' | 'spend'; until: number | null }
const said = (worker: unknown, at: number, v: { continues_at?: unknown; stood?: unknown; day_budget?: unknown; reason?: unknown; queued?: unknown; held?: unknown } | null | undefined, called: '' | 'stop' | 'message' = ''): WorkerSaid | null => {
  if (!plainId(worker) || !v) return null;
  if (called === 'stop') return 'continues_at' in v && v.continues_at === null ? { worker, at, kind: 'called_off', until: null } : null;
  // (the bot wrote to it while the limit or the pause holds it: the message waits in its queue, and it goes on with it — a
  // continuation the bot called off is set again: `message_worker` → `{queued: true, continues_at}`)
  if (called === 'message') return v.queued === true ? { worker, at, kind: 'continues', until: bounded(v.continues_at, 'time') } : null;
  if (v.reason === 'stopped_by_owner') return { worker, at, kind: 'stopped', until: null };
  if (v.stood === true) return { worker, at, kind: 'stood', until: null };
  // (at its limit under the core's spending stop — it goes on once the stop lets go, at no time one can name)
  if (v.held === 'host_limit') return { worker, at, kind: 'spend', until: null };
  const until = bounded(v.continues_at, 'time');
  return until ? { worker, at, kind: v.day_budget === true ? 'day' : 'continues', until } : null;
};
/** Of a bot's feed: the latest word about each worker's going on — the events `worker_limit` and `worker_failed` (stopped by "Stop
 *  everything"), the answers of `stop_worker` that called its continuation off (`continues_at: null`) and of `message_worker`
 *  whose message waits in its queue (`queued: true`) */
export function workersTold(events: readonly SessionEvent[]): WorkerSaid[] {
  const out = new Map<string, WorkerSaid>(); const calls = new Map<string, { worker: unknown; tool: 'stop' | 'message' }>();
  const put = (s: WorkerSaid | null) => { if (s && s.at >= (out.get(s.worker)?.at ?? 0)) out.set(s.worker, s); };
  for (const e of events) {
    const at = bounded(e.ts, 'time') ?? 0;
    if (e.kind === 'user' && e.bot_event && (e.bot_event.type === 'worker_limit' || e.bot_event.type === 'worker_failed')) { put(said(e.bot_event.worker, at, e.bot_event)); continue; }
    const blocks: any[] = Array.isArray(e.content) ? e.content : [];
    if (e.kind === 'assistant') { for (const b of blocks) { const tool = b?.type === 'tool_use' && typeof b.id === 'string' ? botTool(b.name) : null; if (tool === 'stop_worker' || tool === 'message_worker') calls.set(b.id, { worker: b.input?.worker, tool: tool === 'stop_worker' ? 'stop' : 'message' }); } continue; }
    if (e.kind !== 'tool_result') continue;
    for (const b of blocks) {
      if (b?.type !== 'tool_result' || b.is_error || !calls.has(b.tool_use_id)) continue;
      const o = toolJson(typeof b.content === 'string' ? b.content : Array.isArray(b.content) ? b.content.filter((x: any) => x?.type === 'text').map((x: any) => String(x.text ?? '')).join('') : '');
      const c = calls.get(b.tool_use_id)!; put(said(o?.worker ?? c.worker, at, o, c.tool));
    }
  }
  return [...out.values()];
}
/** Of the bot's diary (the context's tail): the lines `worker_limit` with the fields of the continuation and
`worker_failed` of "Stop everything" */
export function workersDiary(lines: readonly { ts: number; kind: string | null; ref: string | null; data: Record<string, any> }[]): WorkerSaid[] {
  return lines.filter(l => l.kind === 'worker_limit' || l.kind === 'worker_failed').map(l => said(l.ref, l.ts, l.data)).filter((x): x is WorkerSaid => !!x);
}
/** What a worker's facts say of its going on (the same words as the event's). "Stop everything" stopped it first — it does not come up by
 *  itself, the pause lifted or not. The owner's pause (`pause`, by the bot's record) — only to one something of which waits for its lifting
 *  (its queue, its continuation after the limit) or that is in a turn; one done with nothing waiting is not said to wait for it, and the
 *  continuations there were at the moment of "Stop everything" are called off. Then its record — the limit holds it with a time ("goes on
 *  at 14:00 (sign-in limit)"), or the chain ended (no time: "stands: the limit still holds after 5 continuations") —; what the bot was told
 *  of it, when its record does not say: the bot's `stop_worker` called its continuation off while the limit still holds it ("stopped — goes
 *  on when the bot writes to it"), the day budget puts it off ("goes on at midnight — the day budget"). What the bot was told counts only
 *  while the worker has done nothing since: its record's last activity, a minute's margin (temporary — until its record says it itself).
 *  `pause` — the bot's (`pauseOf`). Null — nothing of it. Where its record says it itself: `continues: false` of one not at work — "stopped
 *  — goes on when it is written to" (`off`; with the limit's time — "…; the usage limit of the sign-in holds until 16:00"), `waits_for:
 *  "day_budget"` — "goes on at 00:00 — the bot’s day budget" by `wait_until` (`day`). `own` — the workspace's adapter is one whose records
 *  say so (botAdapter.ts `recordSays`): what the bot was told of a continuation called off or put off by the day budget is not looked at
 *  then — the record drops its word at once when a message comes into the worker's queue, the bot's feed keeps the answer of `stop_worker`
 *  for ever */
export function workerHoldWords(w: SessionInfo, told: WorkerSaid | null | undefined, nowS = Date.now() / 1000, pause: Pause | null = null, own = false): { kind: string; text: string } | null {
  const busy = w.status === 'working' || w.status === 'starting' || w.status === 'waiting';
  const mark = bounded(w.limit_hit?.at, 'time') ?? 0;
  const until = limitUntil(w);
  const heard = told && !(own && (told.kind === 'called_off' || told.kind === 'day')) ? told : null;
  const said = heard && heard.at >= (w.updated_at || 0) - 60 ? heard : null;
  // (one rule for all its places — botPause.ts `offHold`: its record says it goes on by itself no more — before the bot's pause and the
  // rest; the core's stop and the wait of the settings first, beside it)
  const oh = offHold(w);
  const off = oh ? { kind: oh === 'off' ? 'off' : oh === 'spend' ? 'offSpend' : 'offSettings', text: offHoldWords(oh, until) } : null;
  const stopped = { kind: 'stopped', text: t('pz.wf.stopped_by_owner') };
  if (!busy && said?.kind === 'stopped') return stopped;
  if (off) return off;
  // (the bot's `stop_worker` after the mark of its limit; a later word of the bot to it — `message_worker` — sets it going again)
  const calledOff = said?.kind === 'called_off' && said.at >= mark;
  if (w.waits_for === 'pause') {
    // in a turn: it ends it, and its bot hears of it once the pause is lifted
    if (busy) return { kind: 'pausedTurn', text: t('pz.wk.pausedTurn') };
    // what of it waits for the lifting: its queue, its continuation — by its record's time, or as the bot was told (the day budget,
    // the reset, the bot's message to it) — since when it is set
    const queued = Array.isArray(w.queued) && w.queued.length > 0;
    const goesOn = (until != null && !calledOff) || said?.kind === 'day' || said?.kind === 'continues';
    const since = said?.kind === 'day' || said?.kind === 'continues' ? said.at : until != null && !calledOff ? mark : 0;
    // ("Stop everything" called the continuations of the workers off at its moment: one set before it goes on no more — not
    // with what waits in its queue either: its bot's message starts it, and that goes first)
    if (goesOn && pause?.by === 'stop_all' && pause.at != null && since > 0 && since <= pause.at) return stopped;
    if (queued || goesOn) return { kind: 'paused', text: t('pz.wk.paused') };
    // (nothing of it waits: the pause holds nothing of it — what else is known of it is said)
  }
  if (!busy && w.waits_for === 'day_budget') return { kind: 'day', text: dayWord(w) };
  // the core's spending stop (`waits_for: "host_limit"` — the stop holds its queue): in a turn it ends it; what of it waits — its queue,
  // its continuation after the limit (its mark, or as the bot was told) — waits for the stop; one done with nothing waiting is not said
  // to wait
  if (w.waits_for === 'host_limit') {
    if (busy) return { kind: 'spendTurn', text: t('hl.wk.turn') };
    const queued = Array.isArray(w.queued) && w.queued.length > 0;
    if (queued || (until != null && !calledOff) || (mark > 0 && !calledOff) || said?.kind === 'spend' || said?.kind === 'continues' || said?.kind === 'day') return { kind: 'spend', text: t('hl.wk.held') };
  }
  if (w.waits_for === 'limit' || until != null || (w.waits_for === 'pause' && mark > 0)) {
    if (calledOff) return { kind: 'called_off', text: t('pz.wk.calledOff') };
    return until ? { kind: 'continues', text: whenWords('pz.wk.continues', until) } : { kind: 'stood', text: t('pz.wk.stood', { max: CHAIN_MAX }) };
  }
  if (busy || !said) return null;
  if (said.kind === 'day' && said.until && said.until > nowS) return { kind: 'day', text: dayWords(said.until) };
  return null;
}

// ---- the answers of the routes
/** What "Stop everything" stopped, as the workspace said (`stopped` of the answer): the counts of its lists and numbers,
 *  within bounds; null — it did not say (the workspace is stopped, or its agent did not answer: `error`) */
export interface Stopped { interrupted: number; asked: number; unsent: number; terminal: number; workers: number;
  /** the workers whose queue waited for the owner's pause alone and goes by itself no more — apart from the continuations after the
   *  limit called off; 0 — none, or an answer that does not say */
  waited: number }
export function stoppedOf(v: unknown): Stopped | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const n = (x: unknown) => (Array.isArray(x) ? Math.min(x.filter(plainId).length, 64) : 0);
  return { interrupted: n(o.interrupted), asked: n(o.asked), unsent: n(o.unsent), terminal: n(o.terminal), workers: n(o.workers), waited: Math.min(bounded(o.waited, 'count') ?? 0, 64) };
}
/** "Everything is stopped: turns interrupted 1, not confirmed 1, not sent 1, workers stopped 2. The bot is paused." */
export function stoppedWords(s: Stopped): string {
  const parts = ([['interrupted', 'pz.r.turns'], ['asked', 'pz.r.asked'], ['unsent', 'pz.r.unsent'], ['workers', 'pz.r.workers'], ['terminal', 'pz.r.terminal']] as const).filter(([k]) => s[k] > 0).map(([k, key]) => t(key, { n: s[k] }));
  // ("N workers do not go on by themselves after the pause is lifted" — `waited`, apart from the rest)
  if (s.waited > 0) parts.push(tn('pz.did.waited', s.waited));
  return t('pz.r.stopped', { what: parts.length ? parts.join(', ') : t('pz.r.nothing') });
}
/** A refusal of a route of the pause or of the end of a wait: the side that is from before in the app's words (`why`), else the
 *  service's own words. `adapter` — the words of the agent that does not know the route (`pz.r.adapter`, `pz.x.adapter`) */
export function refusalWords(e: unknown, adapter = 'pz.r.adapter'): string {
  const why = (e as { why?: unknown } | null)?.why;
  if (why === 'adapter') return t(adapter);
  if (why === 'core') return t('pz.r.core');
  return oneLine(e instanceof Error ? e.message : String(e ?? ''), 300);
}
/** What came of the owner's end of a wait (`ended`, `wake` of the answer): over already; the wake taken out of the queue, being
 *  taken, none yet */
export function endedWords(r: { ended?: unknown; wake?: unknown } | null | undefined): string {
  if (r?.ended === false) return t('pz.x.gone');
  return t(r?.wake === 'removed' ? 'pz.x.removed' : r?.wake === 'handed' ? 'pz.x.handed' : 'pz.x.none');
}
