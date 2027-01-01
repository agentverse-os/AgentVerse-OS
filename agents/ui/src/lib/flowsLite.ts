// Workflows — what of them the main chunk has. First the wire, in this one place: the types, the routes and the codes of the service (a change of the API is
// an edit here). Then what "Inbox", a push and a chat need without the page: the group `flows`, the address, the mark of a step's chat, the words of a step
// that waits or fell and of a refusal, the sending of an answer. The page — the list, the canvas, the strip — is a chunk of its own (flow/FlowPage.svelte with
// i18n/lazy/flows.ts); `loadFlowPage` brings it.
//
// This module imports neither state.svelte.ts nor anything that does: the state reads the address and the inbox through it while it is itself being made.
import type { Component, Snippet } from 'svelte';
import { own, plainId, OfflineError } from './api';
import { t, locale } from './i18n';
import type { Graph } from './flow/graph';
export type { Graph, Step, Arrow, Exit } from './flow/graph';

// ---------- the types
export type How = 'manual' | 'schedule' | 'webhook' | 'event';
/** `queued` — a web request in line: the runs before it are not over */
export type RunState = 'queued' | 'working' | 'waiting' | 'paused' | 'failed' | 'done' | 'stopped' | 'skipped';
export type StepState = 'queued' | 'working' | 'waiting' | 'paused' | 'done' | 'failed' | 'stopped' | 'skipped';
export interface StepRef { id: string; name: string; kind: string }
/** `holds` — `start`: nothing starts it, `self`: only the hand does, '': only said. `step`, `name`, `kind` — of the step it is at, for the list has no scheme to take them from; all three '' —
 *  of the whole workflow. */
export interface Problem { step: string; name: string; kind: string; code: string; holds: 'start' | 'self' | '' }
/** What a start by an event waited for: `on` — `commit`, `file`, `chat`, `trouble`, `feed` —, and by it `branch`, `commit`, `author`, `subject` · `folder`, `names` · `chat`, `title` · `title`, `line` · `kind`, `subject`, `message`; `more` — so many others it stands for. */
export interface Heard_ { on: string; more?: number; [key: string]: unknown }
/** …and what the card of the start says of it: when it last started a run, by what; the last event, and why it has not (yet): `running`, `waiting`, `often`, `own`, `skipped`, `full`; what keeps the looks from seeing anything */
export interface Heard { started_at: number | null; run: number; by: Heard_ | null; at: number | null; what: Heard_ | null; why: string; next_at: number | null; look: string }
/** Moments are unix seconds of the service's clock, lengths of time seconds, money dollars. */
export interface Run {
  n: number; rev: number; how: How; /** (a service of before has none) */ what?: Heard_ | null; state: RunState; why: string; error: string; step: StepRef | null; open: boolean;
  started_at: number; since: number; worked_s: number; cost_usd: number; approx: boolean; unpriced: boolean;
}
export interface FlowRow {
  id: string; workspace: string; dir: string; name: string; rev: number;
  start: { how: How; cron: string; on?: string; gap?: number; heard?: Heard | null };
  /** its web address, made by the service with the first start by one; `signed` — a request needs the signature of its body */
  hook?: { token: string; signed: boolean } | null;
  enabled: boolean; next_at: number | null; limit_run_usd: number; limit_day_usd: number;
  problems: Problem[]; runs: number; last: Run | null; updated_at: number;
}
export interface Flow extends FlowRow { graph: Graph | null }
/** `ask`, `auto` — a word of `wk.checks.*`: what "ask" and "autonomous" mean at this engine */
export interface FlowsList { flows: FlowRow[]; rights: Record<string, { ask: string; auto: string }>; now: number; timezone: string | null; utc_offsets: [number, number][] }
export interface Money { of: 'run' | 'day'; spent_usd: number; limit_usd: number; add_usd: number }
export interface RunStep {
  id: string; state: StepState; why: string; error: string; attempt: number; since: number; next_at: number | null; worked_s: number;
  cost_usd: number; approx: boolean; unpriced: boolean; exit: '' | 'yes' | 'no'; chat: string; preview: string; can: string[]; money: Money | null;
  /** The circles: the round it was in, of the smallest one it runs in, and of all of them, `2.1` — the biggest first —; it was in one before the present one, and its
   *  turn has not come yet; in how many rounds it was; the rounds that are used up, while it waits for the owner's word on them. A service of before has none of
   *  these. */
  round?: number; lap?: string; old?: boolean; laps?: number; rounds?: Rounds | null;
}
/** `of`: the number of its circle, or the steps all circles of a run may take together (`steps` — so many by now); `add` — what one press adds */
export interface Rounds { round: number; max: number; of: 'rounds' | 'steps'; steps: number; add: number }
/** Where a circle of a run stands: the arrow back that makes it, its round, whether it waits there for the owner, whether its last round is over */
export interface Circle { from: string; to: string; exit: string; round: number; max: number; waits: boolean; over: boolean }
export interface RunOpen { run: Run; graph: Graph | null; steps: RunStep[]; circles?: Circle[] }
export interface CutText { text: string; cut: number }
/** `before` — the same step in the rounds before, the newest first */
export interface StepOpen { step: RunStep; received: (CutText & { from: StepRef })[]; remark: string; answer: CutText; before?: RunStep[] }
/** A card of the group `flows` of "Inbox"; `key` is new for every question. */
export interface FlowCard {
  key: string; project: string; flow: string; name: string; run: number; step: StepRef; state: string; why: string; error: string;
  question: string; preview: string; whole: boolean; since: number; can: string[]; money: Money | null; rounds: Rounds | null;
}
export interface NewFlow { name: string; workspace: string; dir: string; graph: Graph; limit_run_usd?: number; limit_day_usd?: number }
export interface SaveFlow { rev: number; name?: string; dir?: string; graph?: Graph; enabled?: boolean; limit_run_usd?: number; limit_day_usd?: number }
export interface Answer { do: string; since: number; text?: string; usd?: number }

/** The sizes the service keeps to (characters are code points there; `maxlength` counts UTF-16 units and is never looser). */
export const SIZE = { name: 80, dir: 200, cron: 120, task: 20_000, question: 2_000, words: 20, word: 200, text: 4_000, usd: 100_000, branch: 200, names: 120, event: 60, contains: 200 } as const;
/** The codes of the service this build has words for. What it does not know is said by the service's own words, never dropped. */
export const CODES = {
  /** of a scheme: `fl.p.<code>` */
  problem: ['workspace_gone', 'unreadable', 'empty', 'schedule', 'never', 'unreached', 'newer', 'task', 'engine', 'engine_missing', 'cannot_ask', 'account', 'login', 'price', 'question', 'words', 'no_agent', 'agent_taken', 'nothing', 'channel', 'channel_gone', 'channel_off', 'no_device', 'no_way', 'idle', 'bot', 'bot_gone', 'event', 'chat_gone', 'unchecked'],
  /** a step waits: `fl.w.…` */
  waits: ['ask', 'unclear', 'money', 'permission', 'rounds', 'question'],
  /** …a condition whose question came to nothing: `fl.w.<why>` */
  undecided: ['lost', 'terminal', 'workspace_gone', 'workspace_stopped', 'workspace_away', 'spending', 'cut', 'time', 'died', 'engine_down', 'not_given', 'bot_gone', 'bot_old'],
  /** a step goes on later: `fl.u.<why>` */
  later: ['network', 'limit', 'cut', 'workspace_stopped', 'workspace_away', 'spending', 'bot_busy', 'bot_paused', 'bot_money', 'bot_limit', 'bot_slot'],
  /** a step failed: `fl.e.<why>`, and four that are problems of the scheme: `fl.p.<why>` */
  failed: ['said', 'error', 'network', 'limit', 'cut', 'time', 'unfinished', 'silent', 'died', 'engine_down', 'not_given', 'lost', 'not_started', 'not_sent', 'channel_gone', 'channel_off', 'no_device', 'workspace_gone', 'bot_gone', 'bot_old'],
  /** a run did not start: `fl.v.<why>`, else a problem of the scheme */
  skipped: ['running', 'waiting', 'missed', 'workspace_stopped', 'spending'],
  /** a refusal: `fl.r.<why>`; `graph` says what `body` does, `unreadable` is a problem, `rev` never reaches the owner (flow/edits.ts) */
  refused: ['body', 'graph', 'too_long', 'spending', 'gone', 'rev', 'many', 'unreadable', 'problems', 'running', 'waiting', 'workspace_stopped', 'late', 'busy', 'nothing', 'lost', 'workspace_away', 'store', 'not_ready', 'key'],
} as const;
const known = (list: readonly string[], code: string) => list.includes(code);

// ---------- the routes
const at = (id: string, rest = '') => `/flows/${encodeURIComponent(id)}${rest}`;
/** A request that has no answer in this time counts as one whose answer was lost. The service may have done it: all but `create` may be sent again — a save by its
 *  `rev`, a start by its `key`, an answer by its `since`. Without a limit a connection that hangs would hold every later save. */
const PATIENCE = 20_000;
const within = <T>(p: Promise<T>): Promise<T> => new Promise((ok, no) => { const c = setTimeout(() => no(new OfflineError()), PATIENCE); p.then(ok, no).finally(() => clearTimeout(c)); });
export const flowApi = {
  list: () => own<FlowsList>('GET', '/flows'),
  create: (b: NewFlow) => own<Flow>('POST', '/flows', b),
  one: (id: string) => own<Flow>('GET', at(id)),
  save: (id: string, b: SaveFlow) => within(own<FlowRow>('PUT', at(id), b)),
  remove: (id: string) => within(own<void>('DELETE', at(id))),
  start: (id: string, key: string) => within(own<RunOpen>('POST', at(id, '/start'), { key })),
  runs: (id: string, limit?: number) => own<{ runs: Run[] }>('GET', at(id, `/runs${limit ? `?limit=${limit}` : ''}`)),
  run: (id: string, n: number) => own<RunOpen>('GET', at(id, `/runs/${n}`)),
  stop: (id: string, n: number) => within(own<RunOpen>('POST', at(id, `/runs/${n}/stop`), {})),
  /** `lap` — the round of its circle, `2.1` in a circle inside another; without it the present one */
  step: (id: string, n: number, step: string, lap = '') => own<StepOpen>('GET', at(id, `/runs/${n}/steps/${encodeURIComponent(step)}${lap ? `?round=${encodeURIComponent(lap)}` : ''}`)),
  /** a new web address in place of the one there is; the key its requests are signed with — told this once —; no key any more */
  hook: (id: string) => within(own<Flow>('POST', at(id, '/hook'), {})),
  hookKey: (id: string) => within(own<{ flow: Flow; signing_key: string }>('POST', at(id, '/hook/key'), {})),
  hookFree: (id: string) => within(own<Flow>('DELETE', at(id, '/hook/key'))),
  answer: (id: string, n: number, step: string, b: Answer) => within(own<RunOpen>('POST', at(id, `/runs/${n}/steps/${encodeURIComponent(step)}/answer`), b)),
};
/** A refusal as `own` throws it (api.ts): the service's sentence, and beside it the status, the code and the body. */
export type Refused = Error & { status?: number; why?: string; field?: string; body?: Record<string, unknown> };
/** No answer of the service itself: no network, a body cut in the middle, a proxy in the place of a service that restarts. What was asked may have been done. */
export const unheard = (e: unknown): boolean => { const r = e as Refused; return e instanceof OfflineError || e instanceof SyntaxError || (typeof r?.status === 'number' && r.status >= 502 && r.status <= 504 && !r.why); };
const nap = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
/** Asks again while nothing is heard: after 1, 3 and 5 s. `again` — an answer to a second try and later. */
export async function insist<T>(ask: () => Promise<T>, again: (e: Refused) => T | null = () => null): Promise<T> {
  for (let i = 0; ; i++) {
    try { return await ask(); } catch (e) {
      const mine = i > 0 ? again(e as Refused) : null; if (mine !== null) return mine;
      if (!unheard(e) || i >= 3) throw e; await nap([1000, 3000, 5000][i]);
    }
  }
}
/** The random part of a key: `crypto.randomUUID` is there only in a secure context, the random bytes everywhere. */
export const randomKey = (n = 24): string => { const b = new Uint8Array(n); crypto.getRandomValues(b); return [...b].map((x) => 'abcdefghijklmnopqrstuvwxyz0123456789'[x % 36]).join(''); };

/** "Retry" takes the present settings of the step: what the page has not saved yet goes first (flow/open.svelte.ts sets it; it throws when it cannot). */
let beforeRetry: ((flow: string) => Promise<void>) | null = null;
export const saveBeforeRetry = (f: (flow: string) => Promise<void>) => { beforeRetry = f; };
let stillT: ReturnType<typeof setTimeout> | undefined;
/** What was answered goes, and something else stands under the same finger: the next question with the same buttons, "Delete" over a card. For half a second
 *  nothing of the workflows and of "Inbox" takes a press (the styles are in FlowAnswer.svelte): the second half of a double press is no answer to what nobody has
 *  read. `fresh` — nobody has answered anything, a question or a fall has come by itself and stands where the finger was going, to "Open the chat" as like as not:
 *  what tells of a step takes no press for longer, as long as the eye needs to see it. The page goes on scrolling under the finger then, and its bar takes
 *  presses: neither has moved. */
export function holdPresses(fresh = false): void { const root = globalThis.document?.documentElement; if (!root) return; root.setAttribute('data-flow-still', fresh ? 'fresh' : ''); clearTimeout(stillT); stillT = setTimeout(() => root.removeAttribute('data-flow-still'), fresh ? 700 : 500); }
/** The owner's answer to a step — from a card, the page or "Inbox". `since` is the one that was shown: it names the question. Two presses are one answer, and so
 *  are two tries: a `late` to a second try means that the first had arrived. `late: true` — somebody else was first; `open` is what is there now. Every other
 *  refusal is thrown (`refusalWords`). */
export async function sendAnswer(flow: string, run: number, step: string, body: Answer): Promise<{ open: RunOpen; late: boolean }> {
  // (from the press, for a frame may be faster than the reply, and again when it came)
  holdPresses(); if (body.do === 'retry') await beforeRetry?.(flow);
  const now = (e: Refused): RunOpen | null => { const b = e.why === 'late' ? (e.body as Partial<RunOpen> | undefined) : undefined; return b?.run && Array.isArray(b.steps) ? { run: b.run, graph: b.graph ?? null, steps: b.steps, circles: b.circles } : null; };
  try { return { open: await insist(() => flowApi.answer(flow, run, step, body), now), late: false }; }
  catch (e) { const open = now(e as Refused); if (open) return { open, late: true }; throw e; } finally { holdPresses(); }
}

// ---------- what comes from outside, read within bounds
/** cut to `max` characters — whole ones, not halves of an emoji */
const str = (v: unknown, max: number): string => (typeof v !== 'string' ? '' : v.length <= max ? v : Array.from(v.slice(0, max * 2)).slice(0, max).join(''));
/** one line of somebody's words: no control characters, no separators of lines */
export const oneLine = (v: unknown, max = 500): string => (typeof v === 'string' ? str(v.slice(0, max * 4).replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g, ' ').replace(/\s+/g, ' ').trim(), max) : '');
const code = (v: unknown): string => (typeof v === 'string' && /^[a-z_]{1,20}$/.test(v) ? v : '');
const num = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) ? v : 0);
const whole = (v: unknown): number => (typeof v === 'number' && Number.isSafeInteger(v) && v > 0 ? v : 0);
const plainStep = (v: unknown): v is string => typeof v === 'string' && /^[A-Za-z0-9_-]{1,24}$/.test(v);

/** `flows[]` of "Inbox": plain ids, numbers, texts within their sizes; each key once — two equal keys in a list bring the app down. A service from before sends none. */
export function readFlowCards(v: unknown): FlowCard[] {
  const out: FlowCard[] = [], seen = new Set<string>();
  for (const x of Array.isArray(v) ? v.slice(0, 500) : []) {
    if (!x || typeof x !== 'object') continue; const o = x as Record<string, unknown>;
    const s = (o.step && typeof o.step === 'object' ? o.step : {}) as Record<string, unknown>, m = (o.money && typeof o.money === 'object' ? o.money : null) as Record<string, unknown> | null;
    const r = (o.rounds && typeof o.rounds === 'object' ? o.rounds : null) as Record<string, unknown> | null, key = str(o.key, 300), run = whole(o.run);
    if (!key || seen.has(key) || !plainId(o.flow) || !plainId(o.project) || !run || !plainStep(s.id)) continue; seen.add(key);
    out.push({ key, project: o.project, flow: o.flow, name: oneLine(o.name, 80), run, step: { id: s.id, name: oneLine(s.name, 80), kind: code(s.kind) }, state: code(o.state), why: code(o.why), error: str(o.error, 500),
      question: str(o.question, 2000), preview: str(o.preview, 600), whole: o.whole === true, since: num(o.since), can: Array.isArray(o.can) ? [...new Set(o.can.map(code).filter(Boolean))].slice(0, 10) : [],
      money: m ? { of: m.of === 'day' ? 'day' : 'run', spent_usd: num(m.spent_usd), limit_usd: num(m.limit_usd), add_usd: num(m.add_usd) } : null,
      rounds: r ? { round: whole(r.round), max: whole(r.max), of: r.of === 'steps' ? 'steps' : 'rounds', steps: whole(r.steps), add: whole(r.add) } : null });
  }
  return out;
}
/** Whose step a chat is: the mark `flow` the service puts on the record of a chat; null — an ordinary chat. It may come a moment late: nothing may depend on it. */
export function stepOfChat(s: object | null | undefined): { flow: string; run: number; step: string } | null {
  const m = (s as { flow?: unknown } | null | undefined)?.flow; if (!m || typeof m !== 'object') return null;
  const { flow, run, step } = m as Record<string, unknown>; return plainId(flow) && whole(run) && plainStep(step) ? { flow, run: whole(run), step } : null;
}

// ---------- where the owner is
/** Which workflow, run, step, page or sheet is open: `fresh` — a new workflow, `runs` — all runs, `form` — the settings of the step, `add` — the chooser. */
export interface Place { flow: string | null; fresh?: boolean; runs?: boolean; run?: number; step?: string; form?: boolean; add?: boolean }
/** Our entry in the browser's history, under the key `flow` of its state: the whole place, how many entries of ours lie under it, and how many under the page of the workflow itself (what is open of
 *  the workflow — a run, a step of it — lies over that one). */
export interface Entry { at: Place; deep: number; base: number }
/** …read back (a page reloaded may be of another build). */
export function entryOf(state: unknown): Entry | null {
  const e = state && typeof state === 'object' ? (state as { flow?: unknown }).flow : null; if (!e || typeof e !== 'object') return null;
  const { at, deep, base } = e as { at?: unknown; deep?: unknown; base?: unknown }; if (!at || typeof at !== 'object') return null; const p = at as Record<string, unknown>;
  const flow = plainId(p.flow) ? p.flow : null, d = whole(deep), b = base === 0 || whole(base) ? Math.min(whole(base), d) : d;
  if (!flow) return { at: { flow: null, ...(p.fresh === true ? { fresh: true } : {}) }, deep: d, base: d };
  return { at: { flow, ...(p.runs === true ? { runs: true } : {}), ...(whole(p.run) ? { run: whole(p.run) } : {}), ...(plainStep(p.step) ? { step: p.step } : {}), ...(p.form === true ? { form: true } : {}), ...(p.add === true ? { add: true } : {}) }, deep: d, base: b };
}
/** The address of a push: `?section=bots&flow=<id>[&run=<n>[&step=<step>]]`; null — it names no workflow. */
export function readPlace(q: URLSearchParams): Place | null {
  const flow = q.get('flow'), n = q.get('run') ?? '', step = q.get('step'); if (!plainId(flow)) return null;
  const run = /^[1-9]\d{0,8}$/.test(n) ? Number(n) : 0;
  return { flow, ...(run ? { run } : {}), ...(run && plainStep(step) ? { step } : {}) };
}
/** Takes our key out of the present entry: other parts of the app copy the whole state of the entry they stand on. */
export function dropEntry() { const s = history.state as Record<string, unknown> | null; if (s && 'flow' in s) { const { flow: _gone, ...rest } = s; history.replaceState(rest, ''); } }
/** The browser's Back finds an entry of ours while another part of the app is on the screen (a chat opened from a step): the page of workflows comes back, and reads the
 *  entry itself (flow/nav.svelte.ts). Called once, by the app; a key a reload has left in the entry goes. */
export function watchFlowBack(ui: { section: string; botsTab: string; popen: boolean }): () => void {
  dropEntry();
  const pop = () => { if (entryOf(history.state) && !(ui.section === 'routines' && ui.botsTab === 'flows')) { ui.section = 'routines'; ui.botsTab = 'flows'; ui.popen = false; } };
  window.addEventListener('popstate', pop); return () => window.removeEventListener('popstate', pop);
}

// ---------- the words
const KINDS = ['start', 'agent', 'bot', 'condition', 'ask', 'send'];
export const kindWord = (kind: string): string => t(KINDS.includes(kind) ? `fl.k.${kind}` : 'fl.k.newer');
/** The name of a step, one line; none — the word of its kind. */
export const stepName = (s: { name?: unknown; kind: string }): string => oneLine(s.name, 80) || kindWord(s.kind);
/** A sum as a limit and a button say it: "$5", "$4,98" (what was spent is said by state.svelte.ts `money`, cents always). */
export const usd = (n: number): string => `$${n.toLocaleString(locale(), Number.isInteger(n) ? {} : { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
/** A sentence with somebody else's words in it (`{error}`): never two full stops in a row; with no such words it ends before the colon. */
export function withError(key: string, error: string, params: Record<string, unknown> = {}): string {
  const said = oneLine(error), raw = t(key, { ...params, error: '\u0001' }), i = raw.indexOf('\u0001'); if (i < 0) return raw;
  const head = raw.slice(0, i), tail = raw.slice(i + 1); if (!said) return head.replace(/[:\s]+$/, '') + (tail || '.');
  return head + (tail.startsWith('.') ? said.replace(/\.+$/, '') : said) + (/[!?…]$/.test(said) ? tail.replace(/^\./, '') : tail);
}
/** The owner chooses the way himself: a condition waits for his word, whatever came of its question. */
export const undecided = (c: { state: string; why: string }, kind: string): boolean => c.state === 'waiting' && kind === 'condition' && !['money', 'permission', 'rounds', 'question'].includes(c.why);
/** "No rounds left: 5 of 5" — or the steps all circles of the run may take together are used up */
export const roundsWords = (r: Rounds | null | undefined): string => (!r ? t('fl.w.noRounds') : r.of === 'steps' ? t('fl.w.roundSteps', { n: r.steps }) : t('fl.w.rounds', { n: r.round, max: r.max }));
/** What a waiting, failed or stopped step says: a card of "Inbox" as it is, or a step of a run with its `question`, its `step` and the workspace beside it. */
export function needWords(c: { state: string; why: string; error: string; question?: string; money?: Money | null; rounds?: Rounds | null; step?: { name?: string; kind: string } | null; project?: string }): string {
  if (c.state === 'waiting') {
    if (c.why === 'ask') return c.question?.trim() || t('fl.w.ask'); if (c.why === 'rounds') return roundsWords(c.rounds); if (c.why === 'question') return t('fl.w.question');
    if (known(CODES.undecided, c.why)) return withError(`fl.w.${c.why}`, c.error, { workspace: c.project ?? '' });
    // (…what somebody else has said of it — the engine, the agent — stands before the words of ours; so it does with a code this build does not know)
    if (undecided(c, c.why === 'unclear' ? 'condition' : c.step?.kind ?? '')) { const e = oneLine(c.error); return `${e ? `${e[0].toLocaleUpperCase()}${e.slice(1)}${/[.!?…]$/.test(e) ? '' : '.'} ` : ''}${t('fl.w.unclear')}`; }
    if (c.why === 'money' && c.money) return t(c.money.of === 'day' ? 'fl.w.moneyDay' : 'fl.w.moneyRun', { spent: usd(c.money.spent_usd), limit: usd(c.money.limit_usd), add: usd(c.money.add_usd) });
    return c.why === 'permission' ? t('fl.w.permission') : oneLine(c.error);
  }
  if (c.state === 'stopped') return c.why === 'owner' ? t('fl.e.owner') : '';
  if (c.state !== 'failed') return '';
  if (!known(CODES.failed, c.why)) return withError('fl.e.other', c.error);
  return withError(known(CODES.problem, c.why) ? `fl.p.${c.why}` : `fl.e.${c.why}`, c.error, { step: c.step ? stepName(c.step) : '', workspace: c.project ?? '' });
}
/** The words of a scheme's problems come with the page (flow/say.ts); without it the service's own sentence is said. */
let problemSays: ((p: Problem, ws: string) => string) | null = null;
export const hearProblems = (say: (p: Problem, ws: string) => string) => { problemSays = say; };
/** Why the service refused, in the owner's language: by its code, else in its own words; no connection — "service
unavailable". */
export function refusalWords(e: unknown, ws = ''): string {
  if (unheard(e)) return e instanceof OfflineError ? e.message : t('api.offline');
  // ("HTTP 500" is what api.ts says of an answer without words: the owner is not told a number)
  const r = e as Refused, why = r?.why ?? '', b = r?.body ?? {}, words = e instanceof Error ? e.message : String(e), own_ = /^HTTP \d+$/.test(words) ? t('api.offline') : words;
  if (why === 'graph') return t('fl.r.body');
  if (why === 'unreadable') return problemSays?.({ step: '', name: '', kind: '', code: why, holds: 'start' }, ws) ?? own_;
  if (why === 'problems') { const l = Array.isArray(b.problems) ? (b.problems as Problem[]) : [], p = l.find((x) => x?.holds === 'start') ?? l[0]; return p && problemSays ? t('fl.r.problems', { why: problemSays(p, ws) }) : own_; }
  if (why === 'rev' || !known(CODES.refused, why)) return own_;
  // (of the phrases of a check there are too many, or one is too long: the limit tells which)
  if (why === 'too_long' && b.field === 'words' && b.max === SIZE.words) return t('fl.r.phrases', { max: SIZE.words });
  return t(`fl.r.${why}`, { workspace: ws, n: whole(b.n) || '', max: num(b.max).toLocaleString(locale()) });
}

// ---------- the page
let part: Promise<Component<{ head: Snippet }>> | null = null;
/** The page of workflows — its chunk, asked once; its words come with it. One that did not come does not come until the app is reloaded: a browser keeps the failure of a
 *  module for its address, and the styles that failed would not be asked for again — the page would be drawn without them (tried in Chromium). */
export const loadFlowPage = (): Promise<Component<{ head: Snippet }>> => (part ??= import('./flow/FlowPage.svelte').then((m) => m.default));
