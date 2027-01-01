// The owner's answer to a question of a bot (`POST …/answer`). One question is answered from two places — the card of its
// task and "Inbox" — and what the owner has under way on it is the same in both: the words typed for "your own answer", an
// answer being sent (the buttons are off until it comes back, a second press sends nothing), what the service said to the
// last one, and the answer to send again. An answer is a request of its own (`request_id`): a new one for each answer, the
// very same when the same answer goes again after the last did not come back — the connection broke, or the service says
// the workspace's answer was lost on the way (5xx): it may have been taken, and the workspace gives back the first one's
// outcome instead of a second answer. A refusal the service is sure of (400, 402, 404, 409) ends the request: what is sent
// next is a new answer. The words typed remember the question they were typed for: the bot may ask anew while the owner
// types, and the words of the question before never go to the new one unless the owner says they fit it; a question gone
// while they were typed (answered elsewhere, the task closed) leaves them to be seen, not sent.
import { itemsApi, askKey, requestId, readClosed, type AnswerBody, type Closed, type ItemAsk } from './botItems';
import { data, msg } from './state.svelte';
import { entryOf, isOpen, answerWords, type InboxEntry } from './botInbox';
import { oneLine } from './botWorkers';
import { stopWhy } from './botLimits';
import { t } from './i18n';

/** What the owner has under way on the question of a task (by `bot:n`, so that it outlives a question asked anew) */
export interface AskPending {
  /** the words of "your own answer", the question they were typed for (null — nothing typed), and whether its field is
  open */
  text: string; textFor: number | null; own: boolean;
  /** an answer is on its way */
  busy: boolean;
  /** what the service said to the last answer (its words), its status (null — no answer came), and the question that
   *  answer was to: the words stand at that question only — another one asked since is not what they are about */
  error: string; status: number | null; errorFor: number | null;
  /** the answer to send again with the same request_id: it did not come back */
  retry: { sig: string; body: AnswerBody } | null;
  /** the last answer was recorded and waits for a living conversation of the bot: said at the task until it has one */
  waits: boolean;
}
const NONE: AskPending = Object.freeze({ text: '', textFor: null, own: false, busy: false, error: '', status: null, errorFor: null, retry: null, waits: false });
const states = $state<Record<string, AskPending>>({});
const at = (bot: string, n: number) => `${bot}:${n}`;
/** What is under way on a task's question; nothing yet — the empty state (read in markup: it creates nothing) */
export const pendingOf = (bot: string, n: number): AskPending => states[at(bot, n)] ?? NONE;
/** A change of it, from a handler */
export function setPending(bot: string, n: number, patch: Partial<AskPending>) { const k = at(bot, n); states[k] = { ...(states[k] ?? NONE), ...patch }; }
/** The owner types for the question `ask`: words begun from nothing are this question's; words begun for another one stay
 *  that one's, however long the owner goes on typing — only his own word moves them (`textFits`); a field left blank is
 *  nobody's */
export function typeText(bot: string, n: number, ask: number, text: string) {
  const cur = pendingOf(bot, n); const was = cur.text.trim() ? cur.textFor : null;
  setPending(bot, n, { text, textFor: text.trim() ? was ?? ask : null });
}
/** The owner says the words typed for the question before fit the question asked now */
export const textFits = (bot: string, n: number, ask: number) => setPending(bot, n, { textFor: ask });
/** The words that were not sent, put away */
export const dropText = (bot: string, n: number) => setPending(bot, n, { text: '', textFor: null, own: false });
/** The words typed for a question other than `ask`: they stand under it only with a word that they were typed for another */
export const staleText = (p: AskPending, ask: number) => !!p.text.trim() && p.textFor != null && p.textFor !== ask;
/** The question a press answers: whose, which task, which question, and the store's epoch it was shown from */
export interface AskTarget { bot: string; n: number; ask: ItemAsk; epoch: string | null }
export type AnswerOutcome = { ok: true; r: Closed } | { ok: false; status: number | null; words: string };
/** Send an answer: an option by its place or the owner's own words. Null — another answer of this task is on its way, and
 *  nothing is sent. After a 200 the question is the owner's no more in "Inbox" either (`data.askAnswered`). */
export async function sendAnswer(to: AskTarget, choice: { option: number } | { text: string }): Promise<AnswerOutcome | null> {
  const cur = pendingOf(to.bot, to.n);
  // words typed for another question do not go to this one on their own
  if (cur.busy || ('text' in choice && staleText(cur, to.ask.id))) return null;
  const sig = 'option' in choice ? `${to.ask.id}:o:${choice.option}` : `${to.ask.id}:t:${choice.text}`;
  const body: AnswerBody = { ask: to.ask.id, ...choice, request_id: cur.retry?.sig === sig ? cur.retry.body.request_id : requestId(), ...(to.epoch ? { epoch: to.epoch } : {}) };
  setPending(to.bot, to.n, { busy: true, error: '', status: null, errorFor: null });
  try {
    const r = await itemsApi.answer(to.bot, to.n, body);
    // (the record of the host's inbox the answer is goes into the bot's records at once — one that waits says where it goes; with it
    // `waits_for: "chat"` is the app of before's word, not this one's)
    const ib = entryOf(r.inbox); if (ib) data.noteInbox(ib);
    // answered: the words typed for it — or for the question before it — are of no question now
    setPending(to.bot, to.n, { busy: false, error: '', status: null, retry: null, text: '', textFor: null, own: false, waits: !ib && r.waitsFor === 'chat' });
    data.askAnswered(askKey(to.bot, to.epoch, to.n, to.ask.id));
    return { ok: true, r };
  } catch (e) {
    // (402 by a spending limit of the core says which by its word — `code`, `reason`: botLimits.ts `stopWhy`)
    const status = (e as { status?: number }).status ?? null; const words = stopWhy(e) ?? msg(e);
    // recorded and not delivered while the workspace runs (503 with the record and the item as the copy has it) — it goes by itself,
    // nothing to send again: an answer that went, said by its record
    const raw = (e as { body?: Record<string, unknown> }).body; const ib = status === 503 ? entryOf(raw?.inbox) : null;
    if (ib && raw) {
      data.noteInbox(ib);
      setPending(to.bot, to.n, { busy: false, error: '', status: null, retry: null, text: '', textFor: null, own: false, waits: false });
      data.askAnswered(askKey(to.bot, to.epoch, to.n, to.ask.id));
      return { ok: true, r: { ...readClosed(raw, to.n), changed: true, waitsFor: null } };
    }
    setPending(to.bot, to.n, { busy: false, error: words, status, errorFor: to.ask.id, retry: status == null || status >= 500 ? { sig, body } : null });
    return { ok: false, status, words };
  }
}
/** The answer to question `ask` of task `n` that waits in the host's inbox, or was not delivered: the bot's record of kind `answer` —
 *  the copy of the tasks does not change until the adapter says so, and the question stays on the card; null — none, or a service
 *  without the inbox */
export function answerOf(bot: string, n: number, ask: number): InboxEntry | null {
  if (!data.hasInbox()) return null;
  return data.botInbox[bot]?.entries.find(e => e.kind === 'answer' && e.item === n && e.ask === ask && (isOpen(e) || e.state === 'failed')) ?? null;
}
/** The owner's answers of task `n` in the host's inbox that no question on its card speaks for: those that wait or were not
 *  delivered and are not of the question the card shows now (`ask` — its id; null — the card shows none: answered elsewhere,
 *  asked anew, the task closed) — the question's own record stands under the question (`answerOf`). The oldest first; none at a
 *  service without the inbox */
export function strayAnswers(bot: string, n: number, ask: number | null): InboxEntry[] {
  if (!data.hasInbox()) return [];
  return (data.botInbox[bot]?.entries ?? []).filter(e => e.kind === 'answer' && e.item === n && (ask == null || e.ask !== ask) && (isOpen(e) || e.state === 'failed')).slice(0, 5);
}
/** 'The answer is recorded: "Yes" — it goes when the workspace is started' — by an answer's record */
export const recordedText = (e: InboxEntry): string => t('ib.ask.recorded', { label: oneLine(e.text, 80) || '…', when: answerWords(e, data.wakeOf(e.workspace), data.wakes()) });
/** What a toast says of an answer that went: one recorded and not yet with the bot — its record's words; null — the toast of before */
export function recordedWords(r: Closed): string | null {
  const e = entryOf(r.inbox);
  return e && (isOpen(e) || e.state === 'failed') ? recordedText(e) : null;
}
/** The same answer once more, with its request_id (the button "Retry" of a request that did not come back) */
export function sendAgain(to: AskTarget): Promise<AnswerOutcome | null> {
  const r = pendingOf(to.bot, to.n).retry;
  if (!r || r.body.ask !== to.ask.id) return Promise.resolve(null);
  return sendAnswer(to, 'option' in r.body ? { option: r.body.option } : { text: r.body.text });
}
/** A refusal that says the question shown is not the one the workspace has now — another question, none any more, the task
 *  closed, another store (409), or no such task (404): the card and "Inbox" read it again */
export const staleRefusal = (status: number | null) => status === 409 || status === 404;
/** Where a workspace is for what goes to it — an answer, a wake — by its status as the tree has it: `up` — it runs and its
 *  agentd answers; `unreachable` — it runs and its agentd does not answer; `starting` — started from here and not yet
 *  running or failed, or the tree says so; `stopping`, `failed`; `stopped` — anything else (no word too). The question and
 *  the wait of a task say the same of it */
export type WsPhase = 'up' | 'unreachable' | 'starting' | 'stopping' | 'failed' | 'stopped';
export function wsPhase(ws: string, status: string | null, reachable: boolean | null): WsPhase {
  // (everything is read before the conditions: Svelte 5.57 keeps what a derived value's last run read)
  const starting = data.startingOf(ws);
  if (status === 'running') return reachable === false ? 'unreachable' : 'up';
  return starting || status === 'starting' || status === 'pending' ? 'starting' : status === 'stopping' ? 'stopping' : status === 'failed' ? 'failed' : 'stopped';
}
