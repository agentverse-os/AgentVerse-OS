// A bot's waits and the budget of its conversations in the owner's words. A conversation waits for its wake (its record's
// `wait_until` — gone while the wake waits in its queue: the queue shows it then) or, once what it spent without the owner's
// word has reached the bot's budget of a conversation, for the owner's message (`waits_for: "budget"`); a task waits for what
// its wait names (`wait` of the copy: a time, workers, the bot's note); the feed tells a wait set and over (`system/bot_item`
// `wait_set`, `wait_over` — on a task, or without one), and the wake itself is the system's event (`bot_event.type:
// "wait_over"`). The words are the app's; what the bot wrote — its note, a title — is text, never markup.
import { plainId, type QueuedItem, type SessionInfo } from './api';
import { when, money } from './state.svelte';
import { t, tn } from './i18n';
import { stateKey, wakeAt, type ThreadState } from './botThreads';
import { bounded } from './bounds';
import { limitWord, limitUntil, dayWord } from './botPause';

/** the time now, in seconds (by this device's clock: the times of the waits are the workspace's, close enough for words) */
export const now = () => Math.floor(Date.now() / 1000);
/** a time of the API (ms) in seconds; null — none, or not a time that can be true (bounds.ts) */
export const secOf = (v: unknown): number | null => bounded(v, 'time');
/** how long a wait is, in the forms of the numbers: minutes up to two hours, then hours or days */
export function span(m: number): string {
  if (m < 120) return tn('wait.min', m);
  if (m % 1440 === 0) return tn('wait.day', m / 1440);
  if (m % 60 === 0) return tn('wait.hour', m / 60);
  return `${tn('wait.hour', Math.floor(m / 60))} ${tn('wait.min', m % 60)}`;
}
/** The word of a conversation's state (botThreads.ts), with the time of its wake when its record names it: "waiting ↻ until 15:40"
 *  (another day — with the date). `own` — the time the adapter's context gives (`threads[].wait_until`, seconds): it goes first,
 *  the record of the tree is the panel's when the context has none. One the usage limit holds — "paused until 14:00 (sign-in
 *  limit)" by `ownLimit` (`threads[].limit_until`) or its record's `limit_until`; the chain ended — "the limit holds" */
export function threadWord(st: ThreadState, s?: SessionInfo | null, own?: number | null, ownLimit?: number | null): string | null {
  const rec = wakeAt(s);
  const at = st === 'waiting_wake' ? (own ?? rec) : null;
  if (at) return t('wait.th.wakeAt', { until: when(at) });
  if (st === 'waiting_limit') return limitWord(ownLimit ?? limitUntil(s));
  // (the day budget puts it off until `wait_until` — "goes on at 00:00 — the bot’s day budget")
  if (st === 'waiting_day') return dayWord(s);
  const k = stateKey(st);
  return k ? t(k) : null;
}
/** the workers a wait names, by the names `name` gives (the tree's; the first eight characters of an id it does not have) */
const whoOf = (ids: string[], name: (id: string) => string) => tn('wait.who', ids.length, { names: ids.map(id => t('wait.q', { name: name(id) })).join(', ') });
/** The words of a wait set (a line `wait_set`, an event of "Progress"): what it waits for — its workers or its time, "the
 *  worker 'ledger-keyset' or 20 minutes" —, and until when. `base` — the key of the form with workers; `…Time` — its time
 *  alone, `…None` — neither is named (a line of no known shape). Returns the key and its parameters. */
export function setWords(base: string, d: Record<string, unknown>, name: (id: string) => string, convName: (id: string) => string | null = () => null): [string, Record<string, unknown>] {
  const m = typeof d.minutes === 'number' && Number.isInteger(d.minutes) && d.minutes > 0 && d.minutes <= 10080 ? d.minutes : null;
  const ids = (Array.isArray(d.workers) ? d.workers : []).filter(plainId).slice(0, 16);
  const at = secOf(d.until);
  const until = at ? t('wait.until', { at: when(at) }) : '';
  const time = m ? span(m) : '';
  // (the end of a turn of other conversations — by the app's names of them)
  const convs = convsWords(d.conversations, convName);
  const who = [ids.length ? whoOf(ids, name) : '', convs].filter(Boolean).reduce((a, b) => (a ? t('wait.or', { who: a, time: b }) : b), '');
  if (who) return [base, { what: time ? t('wait.or', { who, time }) : who, until }];
  return time ? [`${base}Time`, { what: time, until }] : [`${base}None`, { until }];
}
/** "the end of a turn in the conversation 'Database migration'" — the conversations a wait names: plain ids only (the line of the feed is not checked
 *  by the service), four at most, by the app's names of them; one the app does not have — "a conversation out of the list". '' — none */
export function convsWords(list: unknown, convName: (id: string) => string | null): string {
  const ids = [...new Set((Array.isArray(list) ? list : []).filter(plainId))].slice(0, 4);
  if (!ids.length) return '';
  const names = ids.map(id => { const n = convName(id); return n ? t('wait.q', { name: n }) : t('rq.wait.unknown'); }).join(', ');
  return t(ids.length > 1 ? 'rq.wait.convs' : 'rq.wait.conv', { names });
}
/** the reasons a wait ends (`reason` of `wait_over`) the app has words for */
const REASONS: ReadonlySet<string> = new Set(['time', 'worker', 'workers', 'replaced', 'conversation_closed', 'bot_deleted', 'lost', 'moved',
  // (the owner ended it)
  'owner']);
/** Why a wait ended (`wait_over`): its time; the worker it named reported (`worker` — whose event); none of them was at work
 *  for a minute; a new wait; the conversation closed; the bot deleted; gone from the bot's records; it moved with its task,
 *  and its workers report to the conversation before. Null — a reason of a later adapter: only that it is over is said. */
export function whyWords(reason: unknown, worker: unknown, name: (id: string) => string, conv?: { id: unknown; ended: unknown; name: (id: string) => string | null }): string | null {
  // (the turn of a conversation it waited for ended — which and how, when the line says it)
  if (reason === 'conversation') return convOverWords(conv?.id, conv?.ended, conv?.name ?? (() => null));
  if (reason === 'worker') return plainId(worker) ? t('wait.why.worker', { name: t('wait.q', { name: name(worker) }) }) : t('wait.why.workerSome');
  return typeof reason === 'string' && REASONS.has(reason) ? t(`wait.why.${reason}`) : null;
}
/** The wake (the system's event `wait_over`, in the feed and in the queue): what ended the wait — its time, the workers
 *  silent for a minute, the workers left in the conversation it moved from —, and its task by number when it is on one */
export function wakeWords(be: { reason?: unknown; item?: unknown; conversation?: unknown; ended?: unknown } | null | undefined, convName: (id: string) => string | null = () => null): string {
  const r = be?.reason; const why = r === 'time' || r === 'workers' || r === 'moved' ? t(`wait.wakeWhy.${r}`) : r === 'conversation' ? convOverWords(be?.conversation, be?.ended, convName) : '';
  const n = typeof be?.item === 'number' && Number.isSafeInteger(be.item) && be.item > 0 ? be.item : null;
  if (n) return t(why ? 'wait.wakeItem' : 'wait.wakeItemBare', { no: t('item.no', { n }), why });
  return why ? t('wait.over', { why }) : t('wait.overBare');
}
/** The turn of a conversation the bot waited for ended (`reason: "conversation"`) — how (`ended`: well, with an error, cut off, the
 *  conversation gone or hidden from the bot); its name is the app's own (the tree's, never a line's), none known — "conversation" */
export function convOverWords(conv: unknown, ended: unknown, name: (id: string) => string | null): string {
  const n = plainId(conv) ? name(conv) : null;
  const how = typeof ended === 'string' && ['done', 'error', 'interrupted', 'gone'].includes(ended) ? ended : 'other';
  return n ? t(`rq.conv.${how}`, { name: n }) : t(`rq.conv.${how}Bare`);
}
/** What of a queue the budget of its conversation holds (agentd botwaits.rs `free`): the bot's events but the one before a
 *  compaction, another bot's messages — the owner's own go past them */
export const heldByBudget = (q: Pick<QueuedItem, 'bot_event' | 'from_bot'>): boolean => (!!q.bot_event && q.bot_event.type !== 'context_near_full') || !!q.from_bot;
/** the turns no price was found for, said after a sum in the forms of the number — "(1 turn without a price not counted)":
 *  they are not in it */
export const unpricedWords = (n: number): string => (n > 0 ? tn('wait.budget.unpriced', n) : '');
/** What a conversation spent without the owner's word against its budget — "without your word: $0.12 of $2.00" (the
 *  app's one format of a sum, `money`) */
export const spentWords = (b: { spent_usd: number; budget_usd: number; unpriced_turns: number }): string => t('wait.budget.spent', { spent: money(b.spent_usd), budget: money(b.budget_usd), unpriced: unpricedWords(b.unpriced_turns) });
