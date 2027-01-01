// The host's inbox and the wake of a stopped workspace, in the owner's words. What the owner sends a bot's conversation — a message,
// the answer to its question, a message scheduled for later — is recorded by the service first and delivered when the workspace takes
// it; what did not go is a card "not delivered". A workspace stopped is woken for the owner's word (`wake`). Every field here is the
// service's word (and through it the workspace's
// — `error`, `text`): read within bounds, said in the app's own words, never markup; a record of no known shape is left out, a word
// of no known meaning says nothing.
import { agents, plainId } from './api';
import { bounded } from './bounds';
import { t, tn } from './i18n';
import { data, whenWords } from './state.svelte';
import { oneLine } from './botWorkers';
import { stopWhy } from './botLimits';

export type InboxKind = 'message' | 'answer' | 'scheduled';
export type InboxState = 'waiting' | 'delivering' | 'queued' | 'delivered' | 'failed' | 'removed';
const KINDS: readonly string[] = ['message', 'answer', 'scheduled'];
const STATES: readonly string[] = ['waiting', 'delivering', 'queued', 'delivered', 'failed', 'removed'];
/** What a record shows of its words at most (the service's preview is 2000 characters), and of the words of its error (300) */
export const TEXT_MAX = 2000;
export const ERROR_MAX = 300;
/** …and of the title of its conversation and of its item (the service's `CHAT_TITLE_MAX`) */
export const TITLE_MAX = 120;
/** A record of the inbox as the app reads it. Times — seconds (`bounded`); `n` — its number, which is its number of delivery too
 *  (`qid` `in:<n>` of its message in the conversation's journal); `text` — its words (up to `TEXT_MAX`, `cut` — longer), `images`
 *  — how many pictures; an answer's `item`, `ask`, `option`; `retryOf` — the record it sends again ("Retry", or a record made anew
 *  under a new number, `renumbered`); `scheduled` — the scheduled message it was; `legacy` — it went the way of before. `chatTitle` —
 *  the title of its conversation as the bot has it now (kept with the record while its workspace stands; none of the common chat —
 *  `common` is its word —, of a conversation opened before the titles were kept at a stopped workspace, at a service from before);
 *  `itemTitle` — an answer's: the title of its item. Both a line of text, '' — none. */
export interface InboxEntry {
  n: number; bot: string; workspace: string; chat: string; kind: InboxKind; state: InboxState; why: string | null; error: string; tries: number;
  nextAt: number | null; text: string; cut: boolean; images: number; /** the names of the files that went with it */ files: string[]; requestId: string | null; retryOf: number | null; scheduled: string | null;
  legacy: boolean; createdAt: number | null; doneAt: number | null; item: number | null; ask: number | null; option: number | null; common: boolean;
  chatTitle: string; itemTitle: string;
}
/** a record's number, an item's, a question's: a safe integer above zero */
const num = (v: unknown): number | null => (typeof v === 'number' && Number.isSafeInteger(v) && v > 0 ? v : null);
/** a word of the API (`why`): a short one of small Latin letters, else none */
const word = (v: unknown): string | null => (typeof v === 'string' && /^[a-z_]{1,20}$/.test(v) ? v : null);
/** a small count (tries, pictures, an option's place): 0…99, else 0 */
const small = (v: unknown): number => (typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 99 ? v : 0);
/** The words of a record: a text within `TEXT_MAX`, control characters other than a line's end made spaces */
function textOf(v: unknown): string {
  if (typeof v !== 'string') return '';
  const c = [...v.replace(/[\u0000-\u0009\u000B-\u001F\u007F-\u009F\u200B-\u200F\u2028-\u202E\u2066-\u2069\uFEFF]/g, ' ')];
  return (c.length > TEXT_MAX ? c.slice(0, TEXT_MAX) : c).join('');
}
/** A record as the service's `public` gives it; null — no known shape (no number, kind, state or bot) */
export function entryOf(v: unknown): InboxEntry | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const n = num(o.n);
  if (!n || typeof o.kind !== 'string' || !KINDS.includes(o.kind) || typeof o.state !== 'string' || !STATES.includes(o.state) || !plainId(o.bot)) return null;
  const text = textOf(o.text);
  return {
    n, bot: o.bot, workspace: plainId(o.workspace) ? o.workspace : '', chat: plainId(o.chat) ? o.chat : '', kind: o.kind as InboxKind, state: o.state as InboxState,
    why: word(o.why), error: oneLine(o.error, ERROR_MAX), tries: small(o.tries), nextAt: o.state === 'waiting' ? bounded(o.next_at, 'time') : null,
    text, cut: o.cut === true || (typeof o.text === 'string' && [...o.text].length > TEXT_MAX), images: small(o.images), files: (Array.isArray(o.files) ? o.files.slice(0, 20) : []).map(f => oneLine(f, TITLE_MAX)).filter(Boolean), requestId: plainId(o.request_id) ? o.request_id : null,
    retryOf: num(o.retry_of), scheduled: plainId(o.scheduled) ? o.scheduled : null, legacy: o.legacy === true, createdAt: bounded(o.created_at, 'time'), doneAt: bounded(o.done_at, 'time'),
    item: num(o.item), ask: num(o.ask), option: typeof o.option === 'number' && Number.isInteger(o.option) && o.option >= 0 && o.option <= 99 ? o.option : null, common: o.common === true,
    chatTitle: oneLine(o.chat_title, TITLE_MAX), itemTitle: o.kind === 'answer' ? oneLine(o.item_title, TITLE_MAX) : '',
  };
}
/** "N in the queue · M not delivered": `waiting` — waiting and being delivered, `queued` — the adapter has them, `failed` — not
delivered */
export interface InboxCounts { waiting: number; queued: number; failed: number }
export interface InboxList { entries: InboxEntry[]; counts: InboxCounts }
/** at most so many records of one bot are read from one answer (the service gives up to 50 that wait, 100 not delivered, 200 closed) */
const LIST_MAX = 400;
/** `GET /bots/{id}/inbox`: the records within bounds, each number once, and the counts — the service's, when they read, else counted */
export function listOf(v: unknown): InboxList | null {
  if (!v || typeof v !== 'object' || !Array.isArray((v as { entries?: unknown }).entries)) return null;
  const seen = new Set<number>(); const entries: InboxEntry[] = [];
  for (const x of ((v as { entries: unknown[] }).entries).slice(0, LIST_MAX)) { const e = entryOf(x); if (e && !seen.has(e.n)) { seen.add(e.n); entries.push(e); } }
  const c = (v as { counts?: Record<string, unknown> }).counts; const own = countsOf(entries);
  const n = (k: keyof InboxCounts) => { const x = bounded(c?.[k], 'count'); return x != null && x <= 100_000 ? x : own[k]; };
  return { entries, counts: c && typeof c === 'object' ? { waiting: n('waiting'), queued: n('queued'), failed: n('failed') } : own };
}
/** The counts of some records (one conversation's) */
export function countsOf(list: readonly InboxEntry[]): InboxCounts {
  let waiting = 0, queued = 0, failed = 0;
  for (const e of list) { if (e.state === 'waiting' || e.state === 'delivering') waiting++; else if (e.state === 'queued') queued++; else if (e.state === 'failed') failed++; }
  return { waiting, queued, failed };
}
/** N of "queued N": the records that wait and those the adapter has */
export const queuedOf = (c: InboxCounts | null | undefined): number => (c ? c.waiting + c.queued : 0);
/** "queued 2 · not delivered 1" — each part only when there is something to count; '' — nothing */
export function countsWords(c: InboxCounts | null | undefined): string {
  if (!c) return '';
  const q = queuedOf(c);
  return [q ? t('ib.cQueued', { n: q }) : '', c.failed ? t('ib.cFailed', { n: c.failed }) : ''].filter(Boolean).join(' · ');
}
/** A record still open — it waits, is being delivered, the adapter has it — or a card "not delivered" */
export const isOpen = (e: InboxEntry): boolean => e.state === 'waiting' || e.state === 'delivering' || e.state === 'queued';

// ---- "Inbox": the group `undelivered`
/** A card "not delivered" of "Inbox": the record, its key (`inbox:<n>`), the bot's name and picture, whether its workspace runs */
export interface UndeliveredCard { entry: InboxEntry; key: string; name: string; avatar: string; running: boolean }
export function undeliveredOf(v: unknown): UndeliveredCard[] {
  if (!Array.isArray(v)) return [];
  const out: UndeliveredCard[] = []; const seen = new Set<number>();
  for (const x of v.slice(0, 500)) {
    const e = entryOf(x); if (!e || e.state !== 'failed' || seen.has(e.n)) continue;
    const o = x as Record<string, unknown>;
    seen.add(e.n);
    out.push({ entry: e, key: `inbox:${e.n}`, name: oneLine(o.name, 80), avatar: typeof o.avatar === 'string' && o.avatar.length <= 300 ? o.avatar : '', running: o.running === true });
  }
  return out;
}

// ---- the wake of a stopped workspace
/** `wake` of a project (the hub's snapshot, `GET /workspaces`, the switch's answers, the frame `workspace_wake`): the switch, a wake
 *  under way (`waking`, since when, for how many records) or held by a limit (`held`: `day` — `perDay` in a day, free again at
 *  `until`; `memory` — the server is short of it; `budget` — the core's daily spending limit; `core` — the core does not answer),
 *  the wakes of the last day, the last stop the service saw, and how the last wake ended (`late` — it ran later than waited for) */
export interface Wake {
  on: boolean; state: 'waking' | 'held' | 'idle'; held: 'day' | 'memory' | 'budget' | 'core' | null; until: number | null; since: number | null;
  records: number | null; today: number | null; perDay: number | null; stoppedAt: number | null;
  last: { at: number | null; how: 'ready' | 'owner' | 'failed'; error: string; late: boolean } | null;
}
export function wakeOf(v: unknown): Wake | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (typeof o.on !== 'boolean') return null;
  const state = o.state === 'waking' || o.state === 'held' ? o.state : 'idle';
  const held = state === 'held' && typeof o.held === 'string' && ['day', 'memory', 'budget', 'core'].includes(o.held) ? (o.held as Wake['held']) : null;
  const cnt = (x: unknown, max: number) => { const c = bounded(x, 'count'); return c != null && c <= max ? c : null; };
  const l = o.last as Record<string, unknown> | null | undefined;
  const last = l && typeof l === 'object' && (l.how === 'ready' || l.how === 'owner' || l.how === 'failed') ? { at: bounded(l.at, 'time'), how: l.how as 'ready' | 'owner' | 'failed', error: oneLine(l.error, ERROR_MAX), late: l.late === true } : null;
  return { on: o.on, state, held, until: held === 'day' ? bounded(o.until, 'time') : null, since: bounded(o.since, 'time'), records: cnt(o.records, 100_000), today: cnt(o.today, 1000), perDay: cnt(o.per_day, 1000) || null, stoppedAt: bounded(o.stopped_at, 'time'), last };
}
/** "the wake is put off: 12 times in a day, the next one at 14:05", "…the server is short of memory" — `prefix` the
 *  dictionary's namespace (`wake.` — a line of the workspace, `ib.c.` — under the composer, `ib.ask.n.` — under a bot's
 *  question) */
function heldWords(w: Wake, prefix: string, params: Record<string, unknown> = {}): string {
  if (w.held === 'day') { const n = w.perDay ?? 12; return w.until ? whenWords(`${prefix}heldDay`, w.until, { ...params, n }) : t(`${prefix}heldDayBare`, { ...params, n }); }
  return t(`${prefix}held${w.held === 'memory' ? 'Memory' : w.held === 'budget' ? 'Budget' : 'Core'}`, params);
}
/** The wake of a workspace in a line: under way, held by a limit, the last one failed or ran late, the owner stopped it while it
 *  started; '' — nothing to say (idle, and the last one went) */
export function wakeWords(w: Wake | null | undefined): string {
  if (!w) return '';
  if (w.state === 'waking') return t('wake.waking');
  if (w.state === 'held' && w.held) return heldWords(w, 'wake.');
  if (w.last?.how === 'failed') return t('wake.failed', { why: w.last.error || t('wake.noWhy') });
  if (w.last?.how === 'ready' && w.last.late) return t('wake.late');
  if (w.last?.how === 'owner') return t('wake.ownerStopped');
  return '';
}
/** What becomes of the owner's word to a bot while its workspace does not take one — a message (`what`: `message`, said under the
 *  composer of the bot's conversation) or the answer to the bot's question (`answer`, under the question, `ws` named) —, one function
 *  for both places: whether the host wakes the workspace — "The workspace is stopped — I will start it and pass the message on" or
 *  "…wake on a message is off — it goes once you start it" —, that it is starting (for the message or by the owner), what holds the
 *  wake — the day's count of wakes with its time, the server's memory, the core: the word is recorded and waits; the core's spending
 *  limit (`budget`): a new word is not recorded at all while it holds (the service's 402 — the very check that holds the wake), what
 *  was recorded before waits —; a workspace whose agent does not answer, a service without the wake (the inbox alone): the word waits
 *  for the start. `stopAll` — the bot is paused by "Stop everything": what was written before waits, a new word wakes the workspace */
export function downWords(o: { running: boolean; reachable: boolean | null; starting: boolean; wake: Wake | null; wakes: boolean; stopAll: boolean; ws?: string }, what: 'message' | 'answer' = 'message'): string {
  const p = what === 'answer' ? 'ib.ask.n.' : 'ib.c.'; const par = { ws: o.ws ?? '' };
  if (o.running && o.reachable === false) return t(`${p}unreachable`, par);
  if (o.starting) return t(`${p}${o.wake?.state === 'waking' ? 'waking' : 'starting'}`, par);
  if (!o.wakes || !o.wake) return t(`${p}noWake`, par);
  const w = o.wake;
  if (w.state === 'waking') return t(`${p}waking`, par);
  if (w.state === 'held' && w.held) return heldWords(w, p, par);
  if (!w.on) return t(`${p}wakeOff`, par);
  if (o.stopAll) return t(`${p}stopAll`, par);
  if (w.last?.how === 'failed') return t(`${p}wakeAgain`, { ...par, why: w.last.error || t('wake.noWhy') });
  return t(`${p}wake`, par);
}

// ---- a record in words
/** The state of a record in a short phrase: "waits for the workspace", "waits for the next attempt", "waits for the one before",
 * "being sent", "in the chat’s queue", "delivered" (of the way of before — "sent the old way"), "not delivered", "removed" */
export function stateWord(e: InboxEntry): string {
  if (e.state === 'waiting') return t(e.why === 'behind' ? 'ib.st.behind' : e.why === 'retry' ? 'ib.st.retry' : 'ib.st.waiting');
  if (e.state === 'delivered') return t(e.legacy ? 'ib.st.legacy' : 'ib.st.delivered');
  return t(`ib.st.${e.state}`);
}
/** the words of `why` of a record that waits */
const WAIT_WHY: ReadonlySet<string> = new Set(['files', 'settings', 'budget', 'ask', 'starting', 'waking', 'wake_memory', 'wake_budget', 'wake_core', 'wake_off', 'account', 'engine']);
/** …of one not delivered */
const FAIL_WHY: ReadonlySet<string> = new Set(['expired', 'tries', 'refused', 'unknown', 'closed', 'legacy', 'gone', 'start']);
/** Why a record waits or was not delivered, in the app's words; '' — its word says nothing more than its state. `wake` — of its
 *  workspace (the day's limit of wakes says when the next one is), `wakes` — the service knows the wake (a record of a stopped
 *  workspace is `stopped` only when it was made before the stop) */
export function whyWords(e: InboxEntry, wake: Wake | null, wakes: boolean): string {
  const why = e.why;
  if (!why) return '';
  if (e.state === 'failed') return FAIL_WHY.has(why) ? t(`ib.fail.${why}`) : '';
  if (e.state !== 'waiting') return '';
  if (why === 'stopped') return t(wakes ? 'ib.why.stoppedWake' : 'ib.why.stopped');
  if (why === 'retry') return e.nextAt ? whenWords('ib.why.retryAt', e.nextAt) : t('ib.why.retry');
  if (why === 'wake_day') { const n = wake?.perDay ?? 12; return wake?.until ? whenWords('ib.why.wakeDay', wake.until, { n }) : t('ib.why.wakeDayBare', { n }); }
  if (why === 'wake_paused') return t(e.kind === 'scheduled' ? 'ib.why.wakePausedSched' : 'ib.why.wakePausedStop');
  return WAIT_WHY.has(why) ? t(`ib.why.${why}`) : '';
}
/** A record's number as its card and the words about it say it — its last four digits, "№ 0151": the service counts the records
 *  from the milliseconds of its table's first moment, and thirteen digits take half a line of a phone and say nothing to the owner
 * . The whole number stands in the title of where the short one is said (`whole`) */
export const shortNo = (n: number): string => { const s = String(n); return s.length > 4 ? s.slice(-4) : s; };
const noOf = (n: number, whole: boolean): string => whole ? String(n) : shortNo(n);
/** What a record is: a message, the answer to a question of a task — the task by its title, "answer on the task '…'" (`item_title`;
 *  its number beside it in a title), else by its number —, a scheduled message (with when it went to the inbox), with its number —
 *  and the one it was made instead of; `whole` — with the numbers whole (a title) */
export function kindWords(e: InboxEntry, whole = false): string {
  const answer = e.itemTitle ? (whole && e.item ? t('ib.kind.answerTitledNo', { n: e.item, title: e.itemTitle }) : t('ib.kind.answerTitled', { title: e.itemTitle })) : e.item ? t('ib.kind.answerOf', { n: e.item }) : t('ib.kind.answer');
  const what = e.kind === 'answer' ? answer : e.kind === 'scheduled' ? (e.createdAt ? whenWords('ib.kind.scheduledAt', e.createdAt) : t('ib.kind.scheduled')) : t('ib.kind.message');
  return [what, t('ib.no', { n: noOf(e.n, whole) }), e.retryOf ? t('ib.instead', { n: noOf(e.retryOf, whole) }) : ''].filter(Boolean).join(' · ');
}
/** The conversation a record is of, in the owner's words (`chat_title`, `common`): the bot's common chat — by the service's word,
 *  and by the bot's record (an answer's record has no such word) —; the title the service gives — as the bot has it now, and the
 *  one kept with the record while its workspace stands, where the tree knows no conversation —; a service from before: as the tree
 *  has it, else its id cut short. '' — the record names no conversation (an answer whose item has none known) */
export function convWords(e: InboxEntry): string {
  if (e.common || (!!e.chat && data.bot(e.bot)?.chat_session === e.chat)) return t('bots.chat');
  if (e.chatTitle) return e.chatTitle;
  if (!e.chat) return '';
  const s = data.project(e.workspace)?.sessions.find(x => x.id === e.chat);
  return s?.label || s?.title || t('ib.conv', { id: e.chat.slice(0, 8) });
}
/** The words of a record in one line for a name a screen reader says and a title: its text, or the number of its pictures */
export function shortText(e: InboxEntry, max = 60): string {
  const s = oneLine(e.text, max);
  return s || (e.images ? tn('ib.images', e.images) : t('ib.no', { n: shortNo(e.n) }));
}
/** The state of a record with why, in one line: "waits for the workspace — waits for a start: wake on a message is off" (the wake of its workspace from the
tree) */
export function stateLine(e: InboxEntry): string {
  const why = whyWords(e, data.wakeOf(e.workspace), data.wakes());
  return why ? `${stateWord(e)} — ${why}` : stateWord(e);
}
/** "Retry" and "Remove" of a record: the answer — the record that is now (the new one of a retry) — goes into the bot's records at
 *  once (the card it closed leaves them); a second press of "Retry" — 409 "already repeated" with the new record — is said by its
 *  number; any other refusal — in the service's words. What came of it, in the app's words (`title` — the same words with the
 *  record's number whole, where they name one) */
export async function inboxAct(e: InboxEntry, action: 'retry' | 'dismiss'): Promise<{ text: string; bad: boolean; title?: string }> {
  try {
    const r = entryOf(await agents.botInboxAct(e.bot, e.n, action));
    if (action === 'retry') {
      if (r) data.noteInbox(r, e.n); else void data.loadBotInbox(e.bot);
      if (!r) return { text: t('ib.retriedBare'), bad: false };
      const state = stateLine(r); return { text: t('ib.retried', { n: shortNo(r.n), state }), title: t('ib.retried', { n: r.n, state }), bad: false };
    }
    if (r) data.noteInbox(r); else void data.loadBotInbox(e.bot);
    // (by what the card was before the press: one the adapter had may still go from the conversation's queue once the workspace runs;
    // one that waited or was not delivered is gone for good. The removed record's `error` is no sign of either — the service keeps the
    // words it had)
    return { text: t(e.state === 'queued' ? 'ib.dismissedQueued' : 'ib.dismissed'), bad: false };
  } catch (err) {
    const x = err as { status?: number; body?: Record<string, unknown> };
    const again = action === 'retry' && x.status === 409 ? entryOf(x.body?.inbox) : null;
    void data.loadBotInbox(e.bot);
    if (again) { data.noteInbox(again, e.n); return { text: t('ib.already', { n: shortNo(again.n) }), title: t('ib.already', { n: again.n }), bad: false }; }
    // (402 by a spending limit of the core — "Retry" is a new record — says which by its word: botLimits.ts `stopWhy`)
    return { text: t('ib.actRefused', { why: stopWhy(err) ?? oneLine(err instanceof Error ? err.message : String(err), ERROR_MAX) }), bad: true };
  }
}
/** "This message was recorded before (no. 0151, delivered at 14:05) — it is not recorded a second time. To send it again, press 'Send' once
 *  more.": a message sent under a request_id the bot's inbox had already, its record closed since — delivered (when), not delivered (why),
 *  removed (`again`); `whole` — with the number whole (a title) */
export function againWords(e: InboxEntry, whole = false): string {
  const state = e.state === 'delivered' && e.doneAt ? whenWords('ib.againDeliveredAt', e.doneAt) : stateLine(e);
  return t('ib.again', { n: noOf(e.n, whole), state, send: t('agents.send') });
}
/** The owner's answer to a question of a task that is in the host's inbox and not with the bot, as its task's card says it: one that
 * waits — "Your answer 'Yes, go ahead' waits for delivery — it goes once …", one not delivered — "Your answer '…' is not delivered:
 * … — retry it or remove it in Inbox" */
export function itemAnswerWords(e: InboxEntry, wake: Wake | null, wakes: boolean): string {
  const label = oneLine(e.text, 80) || '…';
  if (e.state === 'failed') return t('ib.item.failed', { label, why: whyWords(e, wake, wakes) || stateWord(e) });
  return t('ib.item.waits', { label, when: answerWords(e, wake, wakes) });
}
/** Where an answer recorded and not delivered goes, by its record: "The answer is recorded — it goes once the workspace is
 *  started" and the like; one delivered — "The answer was passed on to the bot" */
export function answerWords(e: InboxEntry, wake: Wake | null, wakes: boolean): string {
  if (e.state === 'delivered' || e.state === 'removed') return t('ib.ask.delivered');
  if (e.state === 'failed') return t('ib.ask.failed', { why: whyWords(e, wake, wakes) || stateWord(e) });
  if (e.state !== 'waiting') return t('ib.ask.going');
  const why = e.why ?? '';
  const key = why === 'stopped' ? (wakes ? 'stoppedWake' : 'stopped') : why === 'waking' ? 'waking' : why.startsWith('wake_') && why !== 'wake_off' && why !== 'wake_paused' ? 'held'
    : why === 'wake_off' ? 'off' : why === 'behind' ? 'behind' : why === 'budget' ? 'budget' : why === 'account' || why === 'engine' ? why : ['retry', 'starting', 'ask', 'settings'].includes(why) ? 'agent' : 'any';
  return key === 'held' ? t('ib.ask.held', { why: whyWords(e, wake, wakes) }) : t(`ib.ask.${key}`);
}
