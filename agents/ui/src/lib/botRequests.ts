// A bot's requests to the host and their traces in its conversations: the owner's switches of what the bot may ask for, the lines
// of the feed a request leaves (`system/bot_request`, `asked` and its `outcome`), the system's events about them, the first turn of
// a conversation the bot opened, the ledger of the requests. Everything the workspace wrote is its word: the bot's texts are plain
// text in one line, a conversation's id is a link only when the app has it among the bot's conversations, a word the app does not
// know is said in general words — never as a worker's event or as the owner's word.
import { plainId, type Bot, type BotThread, type SessionEvent } from './api';
import { t } from './i18n';
import { lineText } from './botItems';
import { data } from './state.svelte';

/** The owner's switches of a bot's requests: "notify you", "set jobs for itself", "open chats" */
export type ReqSwitch = 'notify' | 'jobs' | 'threads';
export const SWITCHES: readonly ReqSwitch[] = ['notify', 'jobs', 'threads'];
/** The switches the bot's record has, each a yes or a no: an older service has `notify` alone, a later one adds `jobs`, a still
 * later one `threads` (it has no word of its own in `features` — the record says it). A switch the record lacks is not offered */
export function switchesOf(b: Pick<Bot, 'requests_allowed'> | null | undefined): Partial<Record<ReqSwitch, boolean>> {
  const r = b?.requests_allowed; const out: Partial<Record<ReqSwitch, boolean>> = {};
  if (!r || typeof r !== 'object' || Array.isArray(r)) return out;
  for (const k of SWITCHES) { const v = (r as Record<string, unknown>)[k]; if (typeof v === 'boolean') out[k] = v; }
  return out;
}
/** the switch a refusal of the service names (`field`: `requests_allowed.<switch>`); null — the whole group (`requests_allowed`) */
export function switchOfField(field: unknown): ReqSwitch | null {
  const k = typeof field === 'string' && field.startsWith('requests_allowed.') ? field.slice('requests_allowed.'.length) : '';
  return (SWITCHES as readonly string[]).includes(k) ? (k as ReqSwitch) : null;
}

// ---- the lines of a request in the feed of the conversation that asked (`system/bot_request`, agentd botrequests.rs `line`): `asked` —
// what was asked, the bot's text in short — and `outcome` — the host's word. One line a request: the outcome completes the line of its
// `asked`; the pair is told by (epoch, number) and by order — the nearest outcome after its asked (a workspace back from a copy gives a
// number again: another request). An `asked` with no outcome for a day is taken back (agentd: a request without an outcome for a day
// is `expired`); an outcome whose `asked` the feed does not have is a line of its own.
/** the kinds of request the app has words for; any other is said in general words */
const KINDS: ReadonlySet<string> = new Set(['notify', 'job_set', 'job_cancel', 'thread_open']);
export const kindOf = (v: unknown): string | null => (typeof v === 'string' && KINDS.has(v) ? v : null);
export const DAY_MS = 86_400_000;
export type ReqData = Record<string, unknown>;
/** One request of a feed: its `asked` line (null — an outcome whose `asked` is not in the feed), when it was asked (ms), its outcome (null — none yet) */
export type ReqPair = { asked: ReqData | null; at: number; outcome: ReqData | null };
export function pairRequests(events: readonly SessionEvent[]): { lines: Map<number, ReqPair>; absorbed: Set<number> } {
  const lines = new Map<number, ReqPair>(); const absorbed = new Set<number>(); const open = new Map<string, number>();
  for (const e of events) {
    if (e.kind !== 'system' || e.subtype !== 'bot_request') continue;
    const d = (e.data && typeof e.data === 'object' ? e.data : {}) as ReqData; const key = `${String(d.epoch ?? '')}:${String(d.request ?? '')}`;
    const at = typeof e.ts === 'number' && Number.isFinite(e.ts) ? e.ts : 0;
    if (d.op === 'asked') { lines.set(e.seq, { asked: d, at, outcome: null }); open.set(key, e.seq); }
    else if (d.op === 'outcome') {
      const s = open.get(key); const p = s != null ? lines.get(s) : undefined;
      if (p) { p.outcome = d; open.delete(key); absorbed.add(e.seq); } else lines.set(e.seq, { asked: null, at, outcome: d });
    }
  }
  return { lines, absorbed };
}
/** what the bot asked for, in the app's words: "Asked to notify you", "Asked to set a job"…; a kind the app does not know — "Asked the host for something else" */
export const askWords = (kind: unknown): string => { const k = kindOf(kind); return t(k ? `rq.ask.${k}` : 'rq.ask.other'); };
/** the icon of a kind */
export const reqIcon = (kind: unknown): string => { const k = kindOf(kind); return k === 'notify' ? 'bell' : k === 'job_set' || k === 'job_cancel' ? 'calendar' : k === 'thread_open' ? 'chat' : 'bot'; };
const REASONS: ReadonlySet<string> = new Set(['off', 'limit', 'unknown_kind', 'invalid', 'expired', 'no_route', 'too_often', 'bad_schedule', 'bad_time', 'past', 'too_far', 'too_long', 'no_job', 'not_yours', 'notify_off', 'no_channel', 'adapter', 'failed']);
const LIMITS: ReadonlySet<string> = new Set(['bot_day', 'workspace_day', 'workspace_hour', 'bot_jobs', 'workspace_jobs', 'threads', 'bot_threads']);
/** Why the host refused: the limit it met by its word; a reason or a limit the app does not know — in general words */
export function refusalWords(reason: unknown, limit: unknown): string {
  if (reason === 'bad_schedule' && limit === 'never') return t('rq.why.never');
  if (reason === 'limit') return typeof limit === 'string' && LIMITS.has(limit) ? t(`rq.lim.${limit}`) : t('rq.why.limit');
  // (to a service that counts an app open as a way, `no_route` is no way at all — but a row does not say which service decided it, one from before its
  // update too: the words say nothing of what was open — "nobody to deliver it to"; a service from before — its words of before, true of every row it
  // decided)
  if (reason === 'no_route' && data.requestEvents()) return t('rq.why.no_routeAny');
  return typeof reason === 'string' && REASONS.has(reason) ? t(`rq.why.${reason}`) : t('rq.why.other');
}
/** a time of the owner's clock as the host writes it (`YYYY-MM-DD HH:MM`, agents botjobs.rs `local`), and the name of the owner's zone */
const localTime = (v: unknown): string => (typeof v === 'string' && /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/.test(v) ? v : '');
const zoneOf = (v: unknown): string => (typeof v === 'string' && /^[A-Za-z][A-Za-z0-9_+\-/]{0,63}$/.test(v) ? v : '');
/** the first run of a job the host set, on the owner's clock, with the zone: "2026-12-19 09:00 (Europe/Moscow)"; '' — none said */
export const nextWords = (next: unknown, zone: unknown): string => { const n = localTime(next); const z = zoneOf(zone); return n ? (z ? `${n} (${z})` : n) : ''; };
export type Said = { words: string; tone: 'ok' | 'warn' | 'muted' | ''; state: string };
/** What came of a request: the host's word by its state and kind; none yet — "waiting for the host", or, a day after it was asked,
"withdrawn" */
export function outcomeSaid(p: ReqPair, now = Date.now()): Said {
  const o = p.outcome; const kind = kindOf((p.asked ?? o)?.kind);
  if (!o) return p.at > 0 && now - p.at > DAY_MS ? { words: t('rq.st.gone'), tone: 'muted', state: 'gone' } : { words: t('rq.st.pending'), tone: '', state: 'pending' };
  if (o.state === 'done') {
    // (the host restarted in the middle of it: it may not be done, `unsure`)
    if (o.unsure === true) return { words: t('rq.st.unsure'), tone: 'warn', state: 'unsure' };
    if (kind === 'job_set') { const next = nextWords(o.next, o.zone); return { words: o.enabled === false ? t('rq.st.jobOff') : next ? t('rq.st.jobNext', { next }) : t('rq.st.jobSet'), tone: 'ok', state: 'done' }; }
    if (kind === 'job_cancel') return { words: t(o.gone === true ? 'rq.st.jobGone' : 'rq.st.jobCancelled'), tone: 'ok', state: 'done' };
    return { words: t(kind === 'notify' ? 'rq.st.sent' : kind === 'thread_open' ? 'rq.st.opened' : 'rq.st.done'), tone: 'ok', state: 'done' };
  }
  if (o.state === 'refused') return { words: t('rq.st.refused', { why: refusalWords(o.reason, o.limit) }), tone: 'warn', state: 'refused' };
  if (o.state === 'expired') return { words: t('rq.st.expired'), tone: 'muted', state: 'expired' };
  return { words: t('rq.st.other'), tone: '', state: 'other' };
}
/** The conversation the host opened for the bot (`thread` of the outcome): a plain id, and its title as the outcome gives it (one line) */
export function openedOf(o: ReqData | null | undefined): { id: string; title: string } | null {
  const id = o?.thread; return plainId(id) ? { id, title: lineText(o?.title, 80) } : null;
}
const MOVED: ReadonlySet<string> = new Set(['closed', 'wait', 'workers', 'not_here', 'gone']);
/** What came of the task the bot asked to move to the conversation it opened (`moved`): it moved, or why it stayed; '' — none asked */
export function movedWords(m: unknown): string {
  if (m === 'done') return t('rq.moved.done');
  return typeof m === 'string' && m ? t('rq.moved.stayed', { why: MOVED.has(m) ? t(`rq.moved.${m}`) : t('rq.moved.other') }) : '';
}
// ---- a conversation the bot opened itself: its first turn while it has not reached the engine (`first`, `first_why` of the record)
const FIRST_WHY: ReadonlySet<string> = new Set(['off', 'paused', 'stop_all', 'budget', 'spending', 'workspace', 'settings', 'account', 'adapter', 'refused', 'tries', 'closed', 'lost', 'expired']);
/** "first turn: in the queue", "first turn waits: the bot is paused", "… expired", "… did not get through"; null — it reached the engine (`delivered`),
 *  or the conversation is not the bot's own (one the owner opened, a record of before). A reason the app does not know is said as it is */
export function firstWords(th: Pick<BotThread, 'by' | 'first' | 'first_why'> | null | undefined): string | null {
  if (!th || th.by !== 'bot' || !th.first || th.first === 'delivered') return null;
  const w = th.first_why; const why = w ? (FIRST_WHY.has(w) ? t(`rq.fw.${w}`) : w) : '';
  switch (th.first) {
    case 'pending': return t('rq.first.pending');
    case 'queued': return t('rq.first.queued');
    case 'waiting': return why ? t('rq.first.waiting', { why }) : t('rq.first.waitingBare');
    case 'expired': return t('rq.first.expired');
    case 'failed': { const f = w === 'unknown' ? t('rq.ff.unknown') : w === 'removed' || w === 'dismissed' ? t('rq.ff.removed') : why; return f ? t('rq.first.failed', { why: f }) : t('rq.first.failedBare'); }
    default: return t('rq.first.other', { state: th.first });
  }
}
/** the tone of the state of a first turn: waiting — a warning; expired or failed — bad */
export const firstTone = (first: unknown): string => (first === 'waiting' ? 'warn' : first === 'expired' || first === 'failed' ? 'bad' : '');

// ---- the system's events about the requests and what came of them (`bot_event` of a message the engine reads, in the feed and in the
// queue): each its own line — never a worker's event, never the owner's word
/** `request_outcome` (a refusal, or a deed the host is not sure of, wakes the conversation): "The host's answer to the request
 * 'notify you': refused — …" */
export function outcomeEventWords(be: ReqData): { words: string; tone: Said['tone']; state: string } {
  const s = outcomeSaid({ asked: null, at: 0, outcome: be }); const k = kindOf(be.kind);
  return { words: k ? t('rq.ev.outcome', { what: t(`rq.kn.${k}`), said: s.words }) : t('rq.ev.outcomeOther', { said: s.words }), tone: s.tone, state: s.state };
}
/** `job`: a job the bot set itself is due — "The job 'Summary' is due" */
export const jobEventWords = (be: ReqData): string => { const n = lineText(be.name, 80); return n ? t('rq.ev.job', { name: n }) : t('rq.ev.jobBare'); };
/** the system's events this part tells; any other the app does not know is "An event of the system" */
export const OWN_EVENTS: ReadonlySet<string> = new Set(['request_outcome', 'job', 'opened']);

// ---- the ledger of a bot's requests (`GET /agents/api/bots/{id}/requests`, agents botrequests.rs `Row::public`): the last ones, newest first
/** a request of the ledger: what was asked (its kind, its text or the job's or the conversation's name — one line), what came of it, when; a call
 *  sent — where it went (`via`, the words the app knows in their order; none — a service from before, or nowhere said) */
export type LedgerRow = { key: string; request: number; kind: string; text: string; said: Said; at: number | null; via: string[] };
/** where a call can go: into the app open at the moment it was decided, by push, to a channel of the conversation */
const VIA = ['app', 'push', 'channel'];
/** how many the block of "Work" shows */
export const LEDGER_SHOWN = 20;
export function ledgerOf(raw: unknown): LedgerRow[] {
  const list = raw && typeof raw === 'object' && Array.isArray((raw as { requests?: unknown }).requests) ? (raw as { requests: unknown[] }).requests : [];
  const out: LedgerRow[] = [];
  for (const x of list) {
    if (!x || typeof x !== 'object' || Array.isArray(x)) continue;
    const r = x as ReqData; const n = r.request;
    if (typeof n !== 'number' || !Number.isSafeInteger(n) || n < 0) continue;
    const host = r.host && typeof r.host === 'object' && !Array.isArray(r.host) ? (r.host as ReqData) : {};
    const at = [r.decided_at, r.asked_at].find((v): v is number => typeof v === 'number' && Number.isFinite(v) && v > 0) ?? null;
    // (the host's word as a line's outcome: the state, why, and for a job its first run, for a conversation its name) …but a request to open a
    // conversation decided `done` is open only once the host says it opened it — the conversation in `host`, or the deed done (`acted_at`): till
    // then the core is making the session, and the open may yet be refused (the hub tells of the decision and of the end of the open, agents
    // botrequests.rs `handle`, `opening`)
    const opening = kindOf(r.kind) === 'thread_open' && r.state === 'done' && r.interrupted !== true && r.unsure !== true && !plainId(host.thread) && !(typeof r.acted_at === 'number' && r.acted_at > 0);
    const said: Said = opening ? { words: t('rq.st.opening'), tone: '', state: 'opening' } : outcomeSaid({ asked: null, at: 0, outcome: { kind: r.kind, state: r.state, reason: r.reason, limit: r.limit, unsure: r.interrupted === true || r.unsure === true, next: host.next, zone: host.zone, gone: host.gone, enabled: host.enabled } });
    const text = lineText(r.text, 300) || lineText(r.name, 80) || lineText(host.title, 80) || lineText(r.title, 80);
    // (a call sent, not one the host is unsure of: where it went)
    const via = said.state === 'done' && kindOf(r.kind) === 'notify' && Array.isArray(r.via) ? VIA.filter(v => (r.via as unknown[]).includes(v)) : [];
    out.push({ key: `${String(r.epoch ?? '')}:${n}:${String(r.asked_at ?? '')}`, request: n, kind: typeof r.kind === 'string' ? r.kind : '', text, said, at, via });
    if (out.length >= LEDGER_SHOWN) break;
  }
  return out;
}

// ---- the host's limits of the requests as it counts them now (`limits` of `GET …/requests`, counted by the functions that decide — a refusal
// `limit` and the number here agree): the notifications of the bot and of its workspace in the last day, the conversations opened by its requests
// in the last day and those open now, the workspace's requests in the last hour. The numbers are the host's; the app counts none
/** a counter: how many of `max` are used now */
export type LimitCount = { max: number; used: number };
/** (`thread_open.threads` — all the conversations open next to the common chat, the owner's too, of 8: the first limit an open is refused by) */
export type Limits = { notify: { bot_day: LimitCount | null; workspace_day: LimitCount | null }; thread_open: { threads: LimitCount | null; bot_open: LimitCount | null; bot_day: LimitCount | null; workspace_day: LimitCount | null }; workspace_hour: LimitCount | null };
const countOf = (v: unknown): LimitCount | null => {
  const c = v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
  return typeof c.max === 'number' && Number.isSafeInteger(c.max) && c.max > 0 && typeof c.used === 'number' && Number.isSafeInteger(c.used) && c.used >= 0 ? { max: c.max, used: c.used } : null;
};
const groupOf = (v: unknown): Record<string, unknown> => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
/** What a read of the ledger says of the limits; a counter out of shape is left out; none at all (no `limits`: a service from before, or its count
 *  failed) — null */
export function limitsOf(raw: unknown): Limits | null {
  const l = groupOf(raw).limits; if (!l || typeof l !== 'object' || Array.isArray(l)) return null;
  const o = l as Record<string, unknown>; const n = groupOf(o.notify); const th = groupOf(o.thread_open);
  const out: Limits = { notify: { bot_day: countOf(n.bot_day), workspace_day: countOf(n.workspace_day) }, thread_open: { threads: countOf(th.threads), bot_open: countOf(th.bot_open), bot_day: countOf(th.bot_day), workspace_day: countOf(th.workspace_day) }, workspace_hour: countOf(o.workspace_hour) };
  const any = [out.notify.bot_day, out.notify.workspace_day, out.thread_open.threads, out.thread_open.bot_open, out.thread_open.bot_day, out.thread_open.workspace_day, out.workspace_hour].some(Boolean);
  return any ? out : null;
}
/** a counter said: its words, and its tone — `near` its limit (a fifth of it left at most, one at least: "nearly used up" — in words, not by the colour
 *  alone), `full` at it ("used up") */
export type LimitPart = { key: string; words: string; tone: '' | 'near' | 'full' };
/** a sentence of the limits: its head, and its groups of counters (", " within a group, "; " between) */
export type LimitSentence = { head: string; groups: LimitPart[][] };
function limitPart(key: string, c: LimitCount | null, word: string): LimitPart | null {
  if (!c) return null;
  const full = c.used >= c.max; const near = !full && c.max - c.used <= Math.max(1, Math.floor(c.max / 5)); const w = t(word, { used: c.used, max: c.max });
  return { key, words: full ? `${w} — ${t('rq.lm.full')}` : near ? `${w} — ${t('rq.lm.near')}` : w, tone: full ? 'full' : near ? 'near' : '' };
}
/** The limits in words: "Over the last day: notifications 3 of 10, of the workspace 12 of 30; chats opened 1 of 4, of the workspace 2 of 12.
 *  Chats the bot opened, open now 1 of 6, open chats in all 3 of 8. Over the last hour requests of the workspace 5 of 60." — the sentences
 *  that have a counter; a sentence with no head of its own begins with a capital whatever counter comes first */
export function limitsSaid(l: Limits): LimitSentence[] {
  const groups = (list: (LimitPart | null)[][]) => list.map(g => g.filter((p): p is LimitPart => !!p)).filter(g => g.length);
  const out: LimitSentence[] = [
    { head: t('rq.lm.day'), groups: groups([[limitPart('notify.bot_day', l.notify.bot_day, 'rq.lm.notify'), limitPart('notify.workspace_day', l.notify.workspace_day, 'rq.lm.ws')], [limitPart('thread_open.bot_day', l.thread_open.bot_day, 'rq.lm.opened'), limitPart('thread_open.workspace_day', l.thread_open.workspace_day, 'rq.lm.ws')]]) },
    // (open now: the conversations the bot opened, and all of them next to the common chat — the owner's too)
    { head: '', groups: groups([[limitPart('thread_open.bot_open', l.thread_open.bot_open, 'rq.lm.open'), limitPart('thread_open.threads', l.thread_open.threads, 'rq.lm.threads')]]) },
    { head: '', groups: groups([[limitPart('workspace_hour', l.workspace_hour, 'rq.lm.hour')]]) },
  ];
  for (const s of out) { const p = s.groups[0]?.[0]; if (!s.head && p) p.words = p.words.charAt(0).toLocaleUpperCase() + p.words.slice(1); }
  return out.filter(s => s.groups.length);
}

/** The bot's tools of the requests (agentd botrequests.rs `TOOLS`): a call that went draws nothing — the request's line says what it asked
 *  and what came of it —, one refused before anything was written is a line of its own; `list_jobs` is a look */
export const REQ_TOOLS: ReadonlySet<string> = new Set(['notify_owner', 'schedule_job', 'cancel_job', 'list_jobs', 'open_conversation']);
