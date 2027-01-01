// The core's spending stop and the bot's new sign-in, in the owner's words. The stop: a day limit of the core's spending is used up —
// the core takes no message of the owner's (402 to a prompt, a queued message, an edit, "allow and retry"; the service to an answer),
// and the bot starts no turn by itself (`waits_for: "host_limit"` of its conversations and workers: what it starts waits in their
// queues); why and what is left — the bot's record at the service (`host_limit`, the frame `bots`): the workspace's file has no `left`.
// The new sign-in: an edit of the bot's `account` moves its open conversations too — the edit's answer and then the bot's record say
// how far (`account_switch`), a conversation in a turn says when it moves (`account_next`), its feed says that it moved (`account:
// {from, to}`). Every field here is the service's or the workspace's word: read within bounds, said in the app's own words, never
// markup; a field of no known shape says nothing — the way of before.
import { plainId, type QueuedItem, type SessionInfo } from './api';
import { bounded } from './bounds';
import { t, tn } from './i18n';
import { data, money, whenWords } from './state.svelte';
import { oneLine } from './botWorkers';

// ---- the core's spending stop
/** The limit a verdict is about: the workspace's own day limit, or the platform's (the core names it `total`, the workspace's file
 *  `platform`); null — none (`none`: no stop limit applies), or a word not known */
export type SpendReason = 'workspace' | 'platform' | null;
export const reasonOf = (r: unknown): SpendReason => (r === 'workspace' ? 'workspace' : r === 'total' || r === 'platform' ? 'platform' : null);
/** The service's verdict on the spending of the bot's workspace (`host_limit` of the bot's record at the service): `stop` — the core stops
 *  the new turns of the workspace, and the bot's own wait; `left` — what was left under the nearest stop limit at `at` ($; a stop with
 *  something left is the margin of its lifting — the core takes the owner's word again, the bot's own moves still wait until a tenth of
 *  the day is free); `at` — when the service asked the core (seconds) */
export interface Spend { stop: boolean; reason: SpendReason; left: number | null; at: number | null }
/** `host_limit` of a bot's record: null — none (the service does not know a verdict, or is from before), or of no known shape */
export function spendOf(b: { host_limit?: unknown } | null | undefined): Spend | null {
  const v = b?.host_limit;
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (typeof o.stop !== 'boolean') return null;
  return { stop: o.stop, reason: reasonOf(o.reason), left: bounded(o.left, 'usd'), at: bounded(o.at, 'time') };
}
/** The stop takes the owner's word too: nothing is left under the limit, or what is left is not said */
export const exhausted = (s: Spend | null | undefined): boolean => !!s?.stop && !(s.left != null && s.left > 0);
/** " (the daily limit of this workspace)" — or nothing */
export const ofWords = (r: SpendReason): string => (r ? ` (${t(`hl.of.${r}`)})` : '');
/** "as of 14:05", "as of 15 Dec 14:05" */
const asOf = (at: number): string => whenWords('hl.asOf', at);
/** " ($0.40 left as of 14:05)" — or nothing */
const leftWords = (s: Spend): string => (s.left != null && s.left > 0 ? (s.at ? t('hl.leftAt', { sum: money(s.left), asOf: asOf(s.at) }) : t('hl.left', { sum: money(s.left) })) : '');
/** What the composer of a conversation says while the core's stop holds it (`waits_for: "host_limit"`): used up — no message is taken,
 *  and the bot starts nothing by itself; the margin of the lifting — the owner's word goes (behind a continuation after a limit that
 *  waits in the queue it waits for the stop too, `behind`; under the usage limit of its account with a time, `until`, it waits for that
 *  reset); the stop lifted at the service and not yet in the workspace. No verdict known — what is true either way */
export function spendComposerWords(s: Spend | null, until: number | null, behind: boolean): string {
  if (!s) return t('hl.c.held');
  if (exhausted(s)) return t('hl.c.out', { of: ofWords(s.reason) });
  if (!s.stop) return t('hl.c.lifting');
  if (behind) return t('hl.c.behind', { left: leftWords(s) });
  if (until) return whenWords('hl.c.limit', until);
  return t('hl.c.margin', { left: leftWords(s) });
}
/** A continuation after a limit in a queue: the request the limit cut once more (`retry:<seq>`), the system's word to go on (`limit:<seq>`) */
export const continuation = (q: Pick<QueuedItem, 'qid'>): boolean => typeof q.qid === 'string' && (q.qid.startsWith('retry:') || q.qid.startsWith('limit:'));
/** What a queued item waits for while the core's stop holds the conversation (agentd botlimit.rs `reach`, botspend.rs `passes`): the bot's
 *  own (its events, other bots' messages, the continuations) — for the stop; from the first continuation on, the owner's word too —
 *  behind it; the owner's word before it goes past the stop: at the reset of its account's limit when that holds the queue with a time
 *  (`until`), else at once (null). The owner's message he scheduled is his word */
export function spendQueueWord(q: QueuedItem, list: readonly QueuedItem[], until: number | null): string | null {
  const own = !!q.bot_event || !!q.from_bot || continuation(q);
  const first = list.findIndex(continuation); const at = list.findIndex(x => x.id === q.id);
  if (own) return t('hl.q.held');
  if (first >= 0 && at > first) return t('hl.q.behind');
  return until ? whenWords('pz.q.limitAt', until) : null;
}
/** The panel's words of the verdict ("Work", under the day's spend): used up; the margin of the lifting, with what is left; no stop —
 *  what is left under the nearest stop limit; no stop limit — nothing ('') */
export function spendPanelWords(s: Spend): string {
  if (exhausted(s)) return t('hl.w.out', { of: ofWords(s.reason) });
  if (s.stop) return s.at && s.left != null ? t('hl.w.margin', { sum: money(s.left), asOf: asOf(s.at) }) : t('hl.c.margin', { left: '' });
  return s.left != null && s.at && s.reason ? t('hl.w.left', { of: ofWords(s.reason), sum: money(s.left), asOf: asOf(s.at) }) : '';
}
/** The note of the feed of the stop (agentd botspend.rs `follow`), by its fields: put — by which limit; held by another limit now
 *  (`reason_was`); lifted, or a day old and not confirmed (`stale`). Null — not such a note */
export function spendNote(d: Record<string, unknown>): { kind: 'spend' | 'spendOver'; text: string } | null {
  if (d.host_limit === true) {
    const r = reasonOf(d.reason);
    if (typeof d.reason_was === 'string') return { kind: 'spend', text: t('hl.n.now', { what: r ? t(`hl.of.${r}`) : t('hl.n.another') }) };
    return { kind: 'spend', text: t('hl.n.put', { of: ofWords(r) }) };
  }
  if (d.host_limit === false) return { kind: 'spendOver', text: t(d.stale === true ? 'hl.n.stale' : 'hl.n.over') };
  return null;
}
/** A line of "Chronicle" of the stop (`host_limit`, `host_limit_over` of the diary) */
export function spendChron(kind: string, d: Record<string, unknown>): string {
  if (kind === 'host_limit_over') return t(d.stale === true ? 'hl.ch.stale' : 'hl.ch.over');
  const r = reasonOf(d.reason);
  return typeof d.reason_was === 'string' ? t('hl.ch.now', { what: r ? t(`hl.of.${r}`) : t('hl.n.another') }) : t('hl.ch.put', { of: ofWords(r) });
}
/** "Stop everything" that reached the workspace with its settings (`late: true`): what the workspace did then
 *  — the turns being interrupted, the workers stopped, the continuations after the limit called off; "nothing was running" */
export function lateDid(d: Record<string, unknown>): string {
  const n = (v: unknown) => bounded(v, 'count') ?? 0;
  const parts = ([[d.unconfirmed, 'pz.late.turns'], [d.workers, 'pz.did.workers'], [d.continuations, 'pz.late.cont'], [d.waited, 'pz.did.waited']] as const).map(([v, k]) => [n(v), k] as const).filter(([x]) => x > 0).map(([x, k]) => tn(k, x));
  return parts.length ? parts.join(', ') : t('pz.did.nothing');
}
/** Why a request was refused by a spending limit of the core, by the refusal's own word (402 of the core — a prompt, a queued message, an
 *  edit, "allow and retry" — and of the service — a message to the inbox, an answer, "Retry" — carries `code: "spending_stop"` beside
 *  `error`): which limit by `reason` — "the spending limit of this workspace is used up" (`workspace`), "the overall spending limit is
 *  used up" (`total`) —, the core's words beside it (`error` of the refusal: a line; none — the limit alone, not "HTTP 402"); no
 *  `reason` (another 402 of the service) — the words alone. Null — not such a refusal: 402 without the word (a core and a service from
 *  before) is said as before */
export function stopWhy(e: unknown): string | null {
  const x = e as { status?: unknown; body?: unknown } | null;
  const b = x?.body && typeof x.body === 'object' && !Array.isArray(x.body) ? (x.body as Record<string, unknown>) : null;
  if (x?.status !== 402 || b?.code !== 'spending_stop') return null;
  const words = oneLine(b.error, 300);
  const by = b.reason === 'workspace' ? t('hl.r.workspace') : b.reason === 'total' ? t('hl.r.total') : '';
  return by ? (words ? t('hl.r.by', { by, words }) : by) : words || t('hl.r.why');
}
/** A refusal of the core's or the service's limits (402) in the app's words: what was not taken, and why — by the refusal's word
 *  (`stopWhy`), else the core's words (a line) */
export function spendRefusal(e: unknown, key: 'hl.r.message' | 'hl.r.edit' | 'hl.r.allow'): string | null {
  if ((e as { status?: unknown } | null)?.status !== 402) return null;
  return t(key, { why: stopWhy(e) ?? (oneLine(e instanceof Error ? e.message : '', 300) || t('hl.r.why')) });
}

// ---- the bot's new sign-in for its open conversations
/** A sign-in as the bot's record has it (`account_switch.from`, `to`): an account's id, `gate`, `` — the pool; in the owner's words —
 *  the account's label from the accounts (`GET /accounts`), quoted; an id not there — the id */
export function signWords(word: unknown): string {
  if (word === '') return t('bots.f.signPool');
  if (word === 'gate' || word === null) return t('bots.f.signGate');
  if (!plainId(word)) return '—';
  const a = data.accounts.find(x => x.id === word);
  return t('sw.q', { label: a ? oneLine(a.label, 80) || word : word });
}
/** What came of a bot's new sign-in for its open conversations (`account_switch` of the edit's answer and of the bot's record at the
 *  service), within bounds; null — none, or of no known shape */
export interface Switch {
  from: string; to: string; conversations: number; switched: number; afterTurn: number; afterTerminal: number; afterExit: number;
  workers: { switched: number; afterTurn: number; afterTerminal: number; afterExit: number }; failed: number; pending: number;
  waits: 'workspace' | 'adapter' | 'core' | null; note: string; at: number | null;
  /** the conversations not moved, one by one (`failed_chats`); null — the service names none (one from before: the count `failed`
   *  and its words `note` say it) */
  failedChats: Unswitched[] | null;
}
/** A conversation the new sign-in did not move (`account_switch.failed_chats[]`): its id; its title as the bot has it — or `common`, the
 *  bot's common chat —; why in a word: `unreached` (the workspace or its adapter did not answer) and `core` (the core did not answer,
 *  or failed) — tried again at the next look; `engine` — the conversation is on another engine than the bot's, `refused` — refused by
 *  meaning: not tried again; null — a word not known; `error` — the service's words of it */
export interface Unswitched { chat: string; title: string; common: boolean; why: 'unreached' | 'core' | 'engine' | 'refused' | null; error: string }
const UNSWITCHED: readonly string[] = ['unreached', 'core', 'engine', 'refused'];
/** at most so many conversations not moved are named (a bot has its chat and a few conversations next to it) */
const UNSWITCHED_MAX = 20;
function unswitchedOf(v: unknown): Unswitched[] | null {
  if (!Array.isArray(v)) return null;
  const out: Unswitched[] = []; const seen = new Set<string>();
  for (const x of v.slice(0, UNSWITCHED_MAX)) {
    const o = x && typeof x === 'object' && !Array.isArray(x) ? (x as Record<string, unknown>) : null;
    if (!o || !plainId(o.chat) || seen.has(o.chat)) continue;
    seen.add(o.chat);
    out.push({ chat: o.chat, title: oneLine(o.title, 120), common: o.common === true, why: typeof o.why === 'string' && UNSWITCHED.includes(o.why) ? (o.why as Unswitched['why']) : null, error: oneLine(o.error, 300) });
  }
  return out.length ? out : null;
}
/** A conversation not moved by its name: "the main chat", its title, else its id cut short */
export const unswitchedName = (u: Unswitched): string => (u.common ? t('sw.f.common') : u.title ? t('sw.q', { label: u.title }) : t('sw.f.id', { id: u.chat.slice(0, 8) }));
/** …and why, in the app's words: "I will try again", "the chat is on another engine", "refused"; '' — a word not known (the
 *  service's own words stand beside it) */
export const unswitchedWhy = (u: Unswitched): string => (u.why ? t(`sw.f.${u.why}`) : '');
/** the most of a count the app believes (a bot has a chat and at most a few conversations; a worker list is cut at 64 per conversation) */
const COUNT_MAX = 10_000;
const cnt = (v: unknown): number => { const c = bounded(v, 'count'); return c != null && c <= COUNT_MAX ? c : 0; };
const word = (v: unknown): v is string => typeof v === 'string' && (v === '' || v === 'gate' || plainId(v));
export function switchOf(v: unknown): Switch | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (!word(o.from) || !word(o.to) || bounded(o.conversations, 'count') == null) return null;
  const w = (o.workers && typeof o.workers === 'object' && !Array.isArray(o.workers) ? o.workers : {}) as Record<string, unknown>;
  return {
    from: o.from, to: o.to, conversations: cnt(o.conversations), switched: cnt(o.switched), afterTurn: cnt(o.after_turn), afterTerminal: cnt(o.after_terminal), afterExit: cnt(o.after_exit),
    workers: { switched: cnt(w.switched), afterTurn: cnt(w.after_turn), afterTerminal: cnt(w.after_terminal), afterExit: cnt(w.after_exit) },
    failed: cnt(o.failed), pending: cnt(o.pending), waits: o.waits === 'workspace' || o.waits === 'adapter' || o.waits === 'core' ? o.waits : null,
    note: oneLine(o.note, 600), at: bounded(o.at, 'time'), failedChats: unswitchedOf(o.failed_chats),
  };
}
/** The switch is not over yet: conversations are being moved, wait for the end of a turn, the terminal, their process, failed (tried again
 *  at the next look, or refused), or the workspace, its agent or the core are waited for */
export const switchOwed = (s: Switch): boolean => s.pending + s.afterTurn + s.afterTerminal + s.afterExit + s.failed > 0 || s.waits != null;
/** The switch in the owner's words, by its fields (the service's `note` is said apart, when its words say what the fields cannot — why some
 *  were not moved): "Chats moved to the new sign-in: 1 of 2; moving: 1; …", what is waited for, no open conversations */
export function switchWords(s: Switch): string {
  const owed = Math.max(0, s.conversations - s.switched);
  if (s.waits) return t(s.waits === 'workspace' ? 'sw.waitsWs' : s.waits === 'adapter' ? 'sw.waitsAdapter' : 'sw.waitsCore', { n: owed });
  if (!s.conversations) return t('sw.none');
  const parts = [t('sw.moved', { n: s.switched, all: s.conversations })];
  if (s.pending) parts.push(t('sw.pending', { n: s.pending }));
  if (s.afterTurn) parts.push(t('sw.afterTurn', { n: s.afterTurn }));
  if (s.afterTerminal) parts.push(t('sw.afterTerminal', { n: s.afterTerminal }));
  if (s.afterExit) parts.push(t('sw.afterExit', { n: s.afterExit }));
  const w = s.workers;
  if (w.switched + w.afterTurn + w.afterTerminal + w.afterExit > 0) {
    const ws = [t('sw.w.now', { n: w.switched })];
    if (w.afterTurn) ws.push(t('sw.w.turn', { n: w.afterTurn }));
    if (w.afterTerminal) ws.push(t('sw.w.terminal', { n: w.afterTerminal }));
    if (w.afterExit) ws.push(t('sw.w.exit', { n: w.afterExit }));
    parts.push(t('sw.workers', { what: ws.join(', ') }));
  }
  if (s.failed) parts.push(t('sw.failed', { n: s.failed }));
  return `${parts.join('; ')}.`;
}
/** "Change of sign-in at 14:05: 'Work Claude' → 'Personal Claude'" */
export const switchTitle = (s: Switch): string => (s.at ? whenWords('sw.titleAt', s.at, { from: signWords(s.from), to: signWords(s.to) }) : t('sw.title', { from: signWords(s.from), to: signWords(s.to) }));
/** The latest of two words of the same switch — the edit's answer and the bot's record (by `at`; the record's when they are of one moment) */
export const latest = (a: Switch | null, b: Switch | null): Switch | null => (!a ? b : !b ? a : (a.at ?? 0) > (b.at ?? 0) ? a : b);
/** `account_next` of a conversation's record (the hub lets only this shape through, agents hub.rs): the sign-in its record takes, and
 *  when — after its turn (or with the next message between turns), after the owner's terminal is closed, when its process ends; null — none */
export interface AccountNext { account: string | null; at: number | null; why: 'turn' | 'terminal' | 'exit' }
export function accountNextOf(s: Pick<SessionInfo, 'account_next'> | null | undefined): AccountNext | null {
  const v = s?.account_next; const o = v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
  if (!o || (o.account !== null && !plainId(o.account)) || (o.why !== 'turn' && o.why !== 'terminal' && o.why !== 'exit')) return null;
  return { account: o.account as string | null, at: bounded(o.at, 'time'), why: o.why };
}
/** "The sign-in changes after the turn — to 'Personal Claude'" */
export const accountNextWords = (n: AccountNext): string => t(`sw.next.${n.why}`, { to: signWords(n.account) });
/** why a conversation stays on its sign-in at its limit (`limit_stay`), by the core's word */
const STAY_WHY: readonly string[] = ['budget', 'handouts', 'not_in_pool', 'no_free', 'gate'];
/** The core's notes of a move at a sign-in's limit, by their fields (the core's failover.rs `move_data`, `not_moved_data` and the note of a
 *  conversation that stays — `data.kind` beside `message`):
 *  - `limit_move`, `moved: true`, `account: {from, to}` (an account's id; null — the project's gate), `window`, `retried`, `held` —
 *    "Sign-in changed because of its limit (five_hour): 'Work Claude' → 'Personal Claude'." and what became of the request the limit cut:
 *    it goes again (`retried`); it does not yet — the core's spending limit holds (`held: "host_limit"`), the limits could not be read
 *    (`unread`): a bot's conversation or worker repeats it by itself once that lets go (`bot`), any other conversation's request is the
 *    owner's to repeat;
 *  - `limit_move`, `moved: false`, `why` — the move that moved nothing: "No move was needed: you had changed the sign-in already"
 *  (`owner`), "…the chat has no mark of the limit any more" (`no_mark`);
 *  - `limit_stay`, `why`, `account`, `window` — "The chat stays on the sign-in '…': …" by `why`. The accounts by their labels, as the new
 *  sign-in has them (`signWords`). Null — not such a note, or of no known shape: its own text, as before. The fields carry no time of the
 *  limit's reset — the core's words do: they are the line's title (`core`) */
export function limitMoveNote(d: Record<string, unknown>, bot: boolean): { kind: 'account' | 'limitKept' | 'limitStay'; text: string; core: true } | null {
  if (d.kind !== 'limit_move' && d.kind !== 'limit_stay') return null;
  const ok = (x: unknown) => x === null || plainId(x);
  const w = oneLine(d.window, 40); const win = w ? ` (${w})` : '';
  if (d.kind === 'limit_stay') {
    if (typeof d.why !== 'string' || !STAY_WHY.includes(d.why) || !('account' in d) || !ok(d.account)) return null;
    return { kind: 'limitStay', text: t(`lm.stay.${d.why}`, { win, on: signWords(d.account) }), core: true };
  }
  const a = d.account && typeof d.account === 'object' && !Array.isArray(d.account) ? (d.account as Record<string, unknown>) : null;
  if (!a || !('from' in a) || !('to' in a) || !ok(a.from) || !ok(a.to)) return null;
  const p = { win, from: signWords(a.from), to: signWords(a.to) };
  if (d.moved === false) return d.why === 'owner' || d.why === 'no_mark' || d.why === 'engine' ? { kind: 'limitKept', text: t(`lm.kept.${d.why}`, p), core: true } : null;
  if (d.moved !== true) return null;
  const cut = d.retried === true ? t('lm.retried') : d.held === 'host_limit' ? t(bot ? 'lm.heldSpendBot' : 'lm.heldSpend') : d.held === 'unread' ? t(bot ? 'lm.heldUnreadBot' : 'lm.heldUnread') : d.retried === false ? t('lm.notRetried') : '';
  return { kind: 'account', text: [t('lm.moved', p), cut].filter(Boolean).join(' '), core: true };
}
/** The line of the feed of a conversation that took its new sign-in (agentd botaccount.rs `apply`: `account: {from, to}`, an account's id
 *  or null — the project's gate): "Sign-in changed: 'Work Claude' → 'Personal Claude'". Null — not such a note */
export function accountNote(d: Record<string, unknown>): string | null {
  const a = d.account && typeof d.account === 'object' && !Array.isArray(d.account) ? (d.account as Record<string, unknown>) : null;
  if (!a || !('from' in a) || !('to' in a)) return null;
  const ok = (x: unknown) => x === null || plainId(x);
  return ok(a.from) && ok(a.to) ? t('sw.n.line', { from: signWords(a.from), to: signWords(a.to) }) : null;
}
