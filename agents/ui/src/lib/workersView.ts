// A bot's workers as its places show them: the line "Workers" over the field of the bot's chat (WorkersDock.svelte), the block of "Work"
// (BotWorkers.svelte) and the list under the bot (sections/Bots.svelte) say one thing of a worker — its state, whether it is still in
// play, what it is at — by one rule. Nothing new is read for it: the tree of the workspace, the inbox and where the bot's workers stand
// are read already.
import type { Bot, Engine, SessionInfo } from './api';
import { data, whenWords, activity } from './state.svelte';
import { t } from './i18n';
import { workerState, type WorkerState } from './botPanel';
import { factsOn, limitOf, poolOf, workerOf } from './botWorkers';
import { workerHoldWords, pauseOf } from './botPause';
import { recordSays } from './botAdapter';
import { pendingLine } from './pending';
import { stepOf } from './botProgress';

/** A worker's state on its line: the panel's four, and two of one that is not at work and is not over either. `limit` — the adapter stopped
 *  it at its limit (its queue waits): "stands at its limit", not "stopped" with the mark of one that ended its turn; an adapter from
 *  before — as it was (`factsOn`). `held` — something else holds it and it goes on by itself once that lets go: the bot's pause, the bot's
 *  day budget, the core's spending stop, a limit its record names the end of */
export type RowState = WorkerState | 'limit' | 'held';
/** what holds a worker that is not at work, in the words of its facts (botPause.ts `workerHoldWords`) */
export type Hold = { kind: string; text: string };
/** the holds a worker goes on from by itself, and the ones that say it does not (its going on called off, stopped by the owner) */
const GOES_ON: ReadonlySet<string> = new Set(['paused', 'day', 'spend', 'continues']);
const CALLED_OFF: ReadonlySet<string> = new Set(['off', 'offSpend', 'offSettings', 'called_off', 'stopped']);
/** What holds a worker and what is said of it — by the one rule of its facts (WorkerFacts.svelte): its record first, then what its bot was
 *  told, the bot's pause, whether the workspace's adapter says it in the record. `now` — seconds */
export function holdOf(b: Bot, w: SessionInfo, now: number): Hold | null {
  const told = data.workersSaid[b.id]?.[w.id] ?? null; const pz = data.knows('bot_pause') === true ? pauseOf(b) : null;
  const own = recordSays(data.project(b.workspace));
  return workerHoldWords(w, told, now, pz, own);
}
/** A worker's line: its state and what holds it. One at work, waiting for the owner or fallen is what it is; one that is not at work is at
 *  its limit, held, or stopped. `now` — seconds */
export function rowOf(b: Bot, w: SessionInfo, catalog: Engine[] | null | undefined, now: number): { st: RowState; hold: Hold | null } {
  const base = workerState(w);
  if (base !== 'stopped') return { st: base, hold: null };
  const hold = holdOf(b, w, now);
  if (factsOn(catalog, w) && limitOf(w, poolOf(workerOf(catalog, w.agent), w.agent), now)) return { st: 'limit', hold };
  return { st: hold && GOES_ON.has(hold.kind) ? 'held' : 'stopped', hold };
}
/** Still in play — "Now" of "Work", and a place on the line over the field: at work, waiting for the owner, held by what lets it go on
 *  by itself, or standing at its limit unless its going on is called off. The rest are over: done, stopped, fallen */
export const inPlay = (st: RowState, hold: Hold | null): boolean => st === 'working' || st === 'waiting' || st === 'held' || (st === 'limit' && !(hold && CALLED_OFF.has(hold.kind)));
/** The order of the line over the field, of its counts and of "Now": what waits for the owner, what fell, what stands at its limit,
 *  what is held, what works — what needs the owner comes first */
const RANK: Record<RowState, number> = { waiting: 0, failed: 1, limit: 2, held: 3, working: 4, stopped: 5 };
export const byRank = (a: RowState, b: RowState): number => RANK[a] - RANK[b];

/** The workers of one of the bot's chats: the ones that chat started. The main chat has, besides, the ones whose chat is no chat of the
 *  bot any more (it was closed, or the main chat was begun anew, or an adapter from before names none): they have no other field to
 *  stand over. Newest first, as the tree has them */
export function chatWorkers(b: Bot, chat: string): SessionInfo[] {
  const tree = data.botTree(b);
  const c = tree.convs.find(x => x.id === chat);
  // (the two parts are each newest first: put together, they are sorted anew)
  return !c ? [] : c.common ? [...c.workers, ...tree.orphans].sort((x, y) => activity(y) - activity(x)) : c.workers;
}

/** What a worker does, in one line: waiting for the owner's decision — the request of "Inbox" about its chat, "waits for you: Edit ·
 *  path" or the question; else where it stands — the step of its plan in its words, no plan — its last line. Its own words: one line, an
 *  ellipsis. Nothing known — null, and the place says nothing or the word of its state */
export function workerDoes(b: Bot, w: SessionInfo): { kind: 'ask' | 'step' | 'last'; text: string; title: string } | null {
  const ask = data.inbox?.waiting.find(x => x.project === b.workspace && x.session.id === w.id)?.pending?.[0];
  const line = ask ? pendingLine(ask) : '';
  if (line) { const text = t('bf.does.ask', { what: line }); return { kind: 'ask', text, title: text }; }
  const p = data.progressOf(b.id, w.id); if (!p) return null;
  const step = p.plan ? stepOf(p.plan) : null;
  if (step) return { kind: 'step', text: step.text, title: t(step.word === 'now' ? 'wp.now' : 'wp.next', { title: step.text }) };
  return p.last ? { kind: 'last', text: p.last, title: t('wp.last', { title: p.last }) } : null;
}

/** The words of a worker that stands at its limit, for its line: the platform moves it to another sign-in, "limit until 14:00", or the
 *  bare word when its reset is not said. `now` — seconds */
export function limitLine(w: SessionInfo, catalog: Engine[] | null | undefined, now: number): string {
  const l = limitOf(w, poolOf(workerOf(catalog, w.agent), w.agent), now);
  return !l ? '' : l.moving ? t('wk.limit.moving') : l.until != null ? whenWords('wk.limit.until', l.until) : t('wk.limit.bare');
}
