// The talks of a chat's feed: a row where a conversation by voice began — how long it was, how many times something was asked of the
// agent —, and after it what was said, as messages of the feed, where it was said; the row folds them. The adapter writes `voice_call`
// {phase: started | ended} and a `voice_talk` for every line; what was asked aloud is an ordinary `user` event with `voice: true` — that
// message is shown, and not the line of the owner it was said in. No Svelte here: read by node in the checks.
import type { SessionEvent } from './api';

/** The voices: who speaks, to whose servers the sound goes, whose subscription it is by — for the words of talk164.ts. */
const VOICES = { claude: { who: 'Claude', co: 'Anthropic', sub: 'Claude' }, codex: { who: 'Codex', co: 'OpenAI', sub: 'ChatGPT' }, live: { who: 'OpenAI', co: 'OpenAI', sub: 'ChatGPT' } };
/** … the third is the gate's: it has no name of its own and speaks under the bot's — or the agent's — `name`. */
export const voiceOf = (agent?: string | null, name?: string | null) => { const v = VOICES[agent === 'codex' || agent === 'live' ? agent : 'claude']; return agent === 'live' && name ? { ...v, who: name } : v; };

export interface TalkLine {
  /** the event of the line; below zero — it is being said, and is no event yet (`Words`) */
  seq: number; who: 'owner' | 'voice'; text: string;
  /** when it was said (ms) — it began, for Codex; the name the journal gives it */
  at: number; uuid?: string;
  /** the last piece of it, when a pause has cut it into several (`placed`): its event, and how long it is — it may be shown word by word
   *  (talk.svelte.ts `telling`) */
  tail: { seq: number; len: number };
  /** the message to the agent it became, as the line itself names it */
  request?: string;
  /** the engine whose voice it was with (`TalkGroup::agent`), and the name it spoke under */
  agent?: string; name?: string }
/** What is being said this moment, as far as it is known (Codex, talk.svelte.ts): `from` — when it was begun, which its line will say too. */
export interface Words { who: 'owner' | 'voice'; text: string; from: number }
export interface TalkGroup {
  /** the event the row stands at */
  seq: number;
  /** the engine whose voice it was with; undefined — its beginning is not among the events loaded, or was written by an older
  version */
  agent?: string;
  /** the bot whose name the voice of the gate spoke under */
  name?: string;
  /** what it has cost, $, by the length of it: only the gate's voice is sold by the minute */
  cost: number | null;
  /** the talk goes on */
  live: boolean;
  /** when it began (ms); null — its beginning is not among the events loaded */
  from: number | null;
  secs: number | null; asked: number; lines: TalkLine[] }

const ms = (v: unknown, or: number) => { const n = typeof v === 'string' ? Date.parse(v) : typeof v === 'number' ? v : NaN; return Number.isFinite(n) ? n : or; };
/** The clock of the line and of the beginning are one computer's, taken a moment apart. */
const SLACK_MS = 2000;
/** How long after its beginning a talk is believed to go on without the chat's record saying so: the record is read a moment later. */
const FRESH_MS = 15_000;
/** A line comes within a tenth of a second of its words being known (measured); one that comes later was held back by the engine while its agent worked,
 *  and is not being said any more. */
const LATE_MS = 600;
/** In an old journal nothing says which lines a message was said in: they are the last ones before it — or one that was being said, whose end was told so much
 *  later. */
const ASKED_MS = 3000;
/** A pause longer than this ends a phrase, whatever the next one begins with. */
const PAUSE_MS = 60_000;

/** The talks by the event each row stands at. Claude Code holds the lines of a talk back while its agent works and gives them after
 *  the turn, the last ones even after the end, or after the beginning of the next talk: each is put into the talk it was said in, in the
 *  order of the saying. A talk whose beginning is not loaded (the feed comes in pages) stands at the first event of it that is.
 *  `going` — the chat's record says that a talk goes on, or that none does; undefined — not read yet. `words` — what is being said, into the
 *  last talk, until its line is there. */
export function talksOf(events: SessionEvent[], going?: boolean, now = Date.now(), words: (Words | null)[] = []): Map<number, TalkGroup> {
  const all: TalkGroup[] = [];
  const begin = (e: SessionEvent, from: number | null): TalkGroup => { const g: TalkGroup = { seq: e.seq, agent: typeof e.agent === 'string' ? e.agent : undefined, name: typeof e.name === 'string' && e.name ? e.name : undefined, cost: null, live: from !== null, from, secs: null, asked: 0, lines: [] }; all.push(g); return g; };
  const last = () => all[all.length - 1] as TalkGroup | undefined;
  for (const e of events) {
    if (e.kind === 'voice_call' && e.phase === 'started') { const l = last(); if (l) l.live = false; begin(e, e.ts); }
    else if (e.kind === 'voice_call' && e.phase === 'ended') {
      const g = last() ?? begin(e, null);
      g.live = false; if (typeof e.secs === 'number') g.secs = e.secs;
      if (typeof e.asked === 'number') g.asked = e.asked;
      if (typeof e.cost_usd === 'number') g.cost = e.cost_usd;
    } else if (e.kind === 'voice_talk' && typeof e.text === 'string' && e.text.trim()) {
      const at = ms(e.said_at, e.ts);
      let g = last() ?? begin(e, null);
      for (let i = all.length - 1; i > 0 && all[i].from !== null && at < all[i].from! - SLACK_MS; i--) g = all[i - 1];
      g.lines.push({ seq: e.seq, who: e.who === 'owner' ? 'owner' : 'voice', text: e.text.trim(), at, tail: { seq: e.seq, len: e.text.trim().length }, uuid: typeof e.uuid === 'string' ? e.uuid : undefined, request: typeof e.request === 'string' ? e.request : undefined });
    } else if (e.kind === 'user' && e.voice === true) { const l = last(); if (l && (l.live || l.from === null)) l.asked += 1; }
    // the agent's process ended without a word about the talk (the adapter went in the middle of it): it does not go on for ever. (The gate's voice lives in no process of the chat: a bot asleep is
    // woken by the first thing he is asked, in the middle of the talk. Of one the adapter took along the chat's record says that it is over: below)
    else if (e.kind === 'exit' || (e.kind === 'spawn' && e.call !== true)) { const l = last(); if (l && l.agent !== 'live') l.live = false; }
  }
  const l = last();
  if (l && l.secs === null) { if (going === true && l.from === null) l.live = true; else if (going === false && l.live && now - (l.from ?? 0) > FRESH_MS) l.live = false; }
  if (l) for (const w of words) if (w?.text && !l.lines.some((x) => x.who === w.who && x.at === w.from)) l.lines.push({ seq: w.who === 'owner' ? -1 : -2, who: w.who, text: w.text, at: w.from, tail: { seq: 0, len: 0 } });
  for (const g of all) g.lines.sort((a, b) => a.at - b.at || a.seq - b.seq);
  return new Map(all.map((g) => [g.seq, g]));
}

/** What of a line is seen: all of it, or — while the voice says it — as much as `telling` has come to. */
export function seen(l: TalkLine, telling: { seq: number; shown: number } | null): string {
  return telling && telling.seq === l.tail.seq && l.tail.len ? l.text.slice(0, l.text.length - l.tail.len + telling.shown).trimEnd() : l.text;
}
/** The line has come long after it was said. */
export const heldBack = (e: SessionEvent) => e.ts - ms(e.said_at, e.ts) > LATE_MS;
/** A pause in the middle of a phrase cuts it into lines ("…write one word", ": hello."): what goes on with a small letter or a point is the same line. (A
 *  mark that opens — "¿", a quotation — begins one.) */
const GOES_ON = /^[\p{Ll}.,;:!?…)»%]/u;
/** The words without what is between them: one may be torn in one telling ("hea rd") and whole in another. */
const tight = (t: string) => (t.toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? []).join('');
/** What the owner or the agent does in the feed: a phrase does not go on over it. */
const WORK = new Set(['user', 'assistant', 'permission_request', 'result']);

/** The message to the agent each line of the owner has become. The two name one another — the message its lines (`spoken`), a line told later the message
 *  (`request`: its `uuid`, or `ask`) —; in an old journal they do not, and the lines are the last ones before the message as far back as their words are in
 *  it one after another. */
function became(lines: TalkLine[], asks: SessionEvent[]): Map<TalkLine, SessionEvent> {
  const out = new Map<TalkLine, SessionEvent>(); const mine = lines.filter((l) => l.who === 'owner' && l.seq > 0);
  for (const l of mine) { const e = asks.find((x) => (l.request !== undefined && (x.uuid === l.request || x.ask === l.request)) || (l.uuid !== undefined && Array.isArray(x.spoken) && x.spoken.includes(l.uuid))); if (e) out.set(l, e); }
  for (const e of asks) {
    if (Array.isArray(e.spoken)) continue;
    const words = tight((e.content ?? []).map((b: any) => (b?.type === 'text' ? b.text ?? '' : '')).join(' ')); let end = '';
    for (const l of mine.filter((x) => x.at <= e.ts + ASKED_MS).reverse()) {
      const said = tight(l.text); if (said && !out.has(l) && words.includes(said + end)) { end = said + end; out.set(l, e); }
      // (something else may have been said already by the time the message is told)
      else if (end || l.at <= e.ts) break;
    }
  }
  return out;
}

/** Where in the feed the lines stand: by the event each is shown after (`feed` — the events of the feed, in order). A line stands where it was said, not
 *  where it came — the engine may have held it back. The owner's words that became a message to the agent are that message, and what was said after them is
 *  after it; words the voice has answered before the rest was said stay a line too: its question would hang in the air.
 *  `folded` — the talks whose lines are not shown (but for a word to the agent that has no message of its own: one said in the middle of its work). */
export function placed(talks: Map<number, TalkGroup>, feed: SessionEvent[], folded?: Set<number>): Map<number, TalkLine[]> {
  const out = new Map<number, TalkLine[]>(); if (!talks.size) return out;
  const groups = [...talks.values()].sort((a, b) => a.seq - b.seq); let from = 0;
  for (const [n, g] of groups.entries()) {
    if (!g.lines.length) continue;
    while (from < feed.length && feed[from].seq < g.seq) from++;
    const end = groups[n + 1]?.seq ?? Infinity; const own: SessionEvent[] = [];
    for (let i = from; i < feed.length && feed[i].seq < end; i++) own.push(feed[i]);
    const of = became(g.lines, own.filter((e) => e.kind === 'user' && e.voice === true));
    const last = new Map<SessionEvent, number>(); g.lines.forEach((l, i) => { const e = of.get(l); if (e) last.set(e, i); });
    const gone = new Set<TalkLine>(); for (const [e, i] of last) for (let k = i; k >= 0 && g.lines[k].who === 'owner'; k--) if (of.get(g.lines[k]) === e) gone.add(g.lines[k]);
    let floor = g.seq; let prev: { line: TalkLine; at: number; place: number } | null = null;
    for (const [i, l] of g.lines.entries()) {
      const e = of.get(l);
      if (gone.has(l)) { if (last.get(e!) === i) { floor = Math.max(floor, e!.seq); prev = null; } continue; }
      let lo = 0, hi = own.length; while (lo < hi) { const m = (lo + hi) >> 1; if (own[m].ts <= l.at) lo = m + 1; else hi = m; }
      floor = Math.max(floor, lo ? own[lo - 1].seq : g.seq);
      const p = prev;
      if (p && p.line.who === l.who && p.line.request === l.request && GOES_ON.test(l.text) && l.at - p.at < PAUSE_MS && !own.some((x) => x.seq > p.place && x.seq <= floor && WORK.has(x.kind))) {
        p.line.text += (/^\p{L}/u.test(l.text) ? ' ' : '') + l.text; p.line.tail = l.tail; p.at = l.at; p.place = floor; continue;
      }
      const line: TalkLine = { ...l, agent: g.agent, name: g.name }; prev = { line, at: l.at, place: floor };
      if (folded?.has(g.seq) && (l.request === undefined || e)) continue;
      const row = out.get(floor); if (row) row.push(line); else out.set(floor, [line]);
    }
  }
  return out;
}

/** 134 → "2:14", 3725 → "1:02:05" */
export function clock(secs: number): string {
  const s = Math.max(0, Math.floor(secs)); const h = Math.floor(s / 3600); const m = Math.floor(s / 60) % 60; const two = (n: number) => String(n).padStart(2, '0');
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

/** Why a talk ended, as Claude Code names it (`end.cause`; the adapter names Codex's reasons the same way), and what the owner is told: null — nothing to tell, it was ended by a
 *  button or by saying so. A cause without words of its own is told as it is. */
const QUIET_ENDS = new Set(['hung_up', 'hang_up_unanswered', 'left_early', 'media_closed', 'model_hung_up', 'computer_sleep']);
const ENDS: Record<string, string> = {
  idle: 'idle', client_silent: 'sound', usage_limit: 'usage', engine_gone: 'gone', context_full: 'long', too_long: 'long', overloaded: 'overloaded', media_blocked: 'blocked', reply_stopped: 'stopped', agent_unavailable: 'agent',
  not_listed: 'account', access_denied: 'account', too_old: 'old',
  bad_credential: 'signin', credential_revoked: 'signin', credential_expired: 'signin', token_expired: 'signin', token_failed: 'signin', scope_expand_failed: 'signin', scope_save_failed: 'signin', scope_no_token: 'signin', scope_no_refresh: 'signin', scope_custom_client: 'signin', scope_lock_contended: 'again',
  scope_policy_disabled: 'policy', dial_failed: 'dial', media_unavailable: 'sound', media_lost_closed: 'sound', no_offer: 'sound', near_lost: 'sound', devices_lost: 'sound',
};
const REFUSALS: Record<string, string> = { policy: 'policy', regime: 'policy', provider: 'route', not_signed_in: 'signin', nonessential_traffic: 'traffic', not_available_here: 'account' };
export function endKey(end: { cause?: unknown; normal?: unknown; message?: unknown } | null | undefined, refusal?: unknown): { key: string; cause: string; message?: string } | null {
  if (typeof refusal === 'string' && refusal) return { key: REFUSALS[refusal] ?? 'other', cause: refusal };
  const cause = typeof end?.cause === 'string' ? end.cause : '';
  if (!cause || QUIET_ENDS.has(cause)) return null;
  if (cause.startsWith('gate_') || cause === 'content') return { key: cause === 'content' ? 'content' : 'gate', cause, message: typeof end?.message === 'string' ? end.message : '' };
  return { key: ENDS[cause] ?? 'other', cause };
}

/** Why the gate gives no voice, in the words of talk173.ts: a code the page knows (`gate_<code>`, agentd voicecall/live.rs `Refused`), else what the gate itself has said. */
const GATE = new Set(['no_route', 'no_signin', 'used_up', 'key', 'down', 'none']);
export function gateWhy(cause: string, words: unknown, t: (k: string, v?: Record<string, unknown>) => string): string {
  const code = cause.replace(/^gate_/, ''); const said = typeof words === 'string' ? words.trim().slice(0, 300) : '';
  return GATE.has(code) ? t(`tl.gate.${code}`) : said ? t('tl.gate.refused', { words: said }) : t('tl.gate.down');
}
