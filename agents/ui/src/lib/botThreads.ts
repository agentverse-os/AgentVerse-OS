// A bot's conversations (in the code a thread, the owner reads "chat"): the bot's record names them — `chat_session` is the common chat, `threads` the ones opened
// next to it —, and the session tree the hub keeps fresh says what each is called and what it is busy with. Here: what the record names, the state of a
// conversation in one word — the adapter's own words and order (agentd botmem.rs `threads_view`), so the list and the panel say the same —, and which conversation
// a worker stands under. A session that carries the bot's chat tag and is not named by the record is a former chat or a closed conversation: an ordinary
// conversation of the workspace. The record names the bot's places in the rooms too (`kind: "room"`, `room`). Such a chat is the bot's — it works there, waits
// there, calls from there (`liveIds`) —, but the owner has the room in its place: it is in no list of chats (`threadsOf`, `openIds`), and what leads to it leads
// to the room (`roomChats`).
import { plainId, type Bot, type BotThread, type SessionInfo } from './api';
import { bounded } from './bounds';

/** "At a time": how many of a bot's conversations are in a turn at once — the service's bounds and its default (agents
 *  bots.rs `MAX_THREADS_MAX`, `d_threads`); a record of an older service has no field and reads as the default */
export const MAX_THREADS = { min: 1, max: 8, def: 2 } as const;
export const maxThreads = (b: Pick<Bot, 'max_threads'> | null | undefined): number => {
  const n = b?.max_threads;
  return typeof n === 'number' && Number.isFinite(n) ? Math.min(MAX_THREADS.max, Math.max(MAX_THREADS.min, Math.round(n))) : MAX_THREADS.def;
};

const inRoom = (t: { kind?: unknown } | null | undefined): boolean => t?.kind === 'room';
/** The conversations open next to the common chat, as the record has them, in the order they were opened — without the bot's places in the rooms. A session's id
 *  is the workspace's word and goes into request paths: an entry whose id is not plain is left out, and so is a second entry of one session and the common chat
 *  itself. */
export function threadsOf(b: Pick<Bot, 'threads' | 'chat_session'> | null | undefined): BotThread[] {
  const seen = new Set<string>(b?.chat_session ? [b.chat_session] : []);
  const out: BotThread[] = [];
  for (const t of Array.isArray(b?.threads) ? b.threads : []) {
    if (!t || !plainId(t.session) || seen.has(t.session) || inRoom(t)) continue;
    seen.add(t.session);
    const o: BotThread = { session: t.session, kind: typeof t.kind === 'string' && t.kind ? t.kind : 'chat', created_at: typeof t.created_at === 'number' ? t.created_at : 0 };
    // one the bot opened itself — from which conversation, the task it was asked to move, its first turn (the service's words, each checked: a
    // word is a small word, a number a number)
    if (t.by === 'bot') {
      o.by = 'bot'; const word = (v: unknown) => (typeof v === 'string' && /^[a-z_]{1,32}$/.test(v) ? v : undefined);
      if (plainId(t.from)) o.from = t.from;
      if (typeof t.item === 'number' && Number.isSafeInteger(t.item) && t.item > 0) o.item = t.item;
      const f = word(t.first); if (f) o.first = f; const w = word(t.first_why); if (w) o.first_why = w;
    }
    out.push(o);
  }
  return out;
}
/** The bot's places in the rooms: from such a chat to its room; '' — the record does not say which (a service from before the rooms has changed it meanwhile) */
export function roomChats(b: Pick<Bot, 'threads' | 'chat_session'> | null | undefined): Map<string, string> {
  const out = new Map<string, string>();
  for (const t of Array.isArray(b?.threads) ? b.threads : []) if (t && inRoom(t) && plainId(t.session) && t.session !== b?.chat_session && !out.has(t.session)) out.set(t.session, plainId(t.room) ? t.room : '');
  return out;
}
/** Where a row under the bot can stand: the common chat and the ones open next to it */
export const openIds = (b: Pick<Bot, 'threads' | 'chat_session'> | null | undefined): Set<string> => new Set([...(b?.chat_session ? [b.chat_session] : []), ...threadsOf(b).map(t => t.session)]);
/** The ids of the bot's living conversations, whatever it works on, waits in or calls from: those and its places in the rooms */
export const liveIds = (b: Pick<Bot, 'threads' | 'chat_session'> | null | undefined): Set<string> => new Set([...openIds(b), ...roomChats(b).keys()]);

/** The state of a conversation in one word. `missing` — the record names a session the workspace's list does not have: on the panel the
 *  adapter's own word, in the list under a bot what the app's own reading of the tree says after a grace (state.svelte.ts
 *  `watchThreads`); `unknown` — nothing can be said yet: the workspace is stopped or not reached, or the app has only just seen the
 *  conversation without a session — opened a moment ago, the tree has not brought it. `waiting_budget` — what it spent without the
 *  owner's word reached the bot's budget of a conversation, and the bot's events wait for the owner; `waiting_wake` — a wait of the bot
 *  will wake it. `waiting_limit` — the usage limit of its account holds it; `paused` — the owner paused the bot; `waiting_settings` —
 *  after the adapter's start its own moves wait for the bot's settings from the host, two minutes at most; `waiting_host_limit` — a day
 *  limit of the core's spending is used up: the bot starts no turn by itself. `waiting_day` — the bot's day budget puts its going on off
 *  until a midnight (`waits_for: "day_budget"`; its time is `wait_until`, which is no wake of a wait then). */
export type ThreadState = 'working' | 'waiting' | 'waiting_slot' | 'waiting_budget' | 'waiting_wake' | 'waiting_limit' | 'paused' | 'waiting_settings' | 'waiting_host_limit' | 'waiting_day' | 'idle' | 'stopped' | 'missing' | 'unknown';
/** A wait will wake the conversation: its record names when (`wait_until`) — gone while its wake waits in the queue; not the time of the
 *  day budget (`waits_for: "day_budget"`: the midnight a worker's going on is put off until) */
export const waitsWake = (s: SessionInfo | null | undefined): boolean => { const v = s?.wait_until; return s?.waits_for !== 'day_budget' && typeof v === 'number' && Number.isFinite(v) && v > 0; };
/** When a wait wakes a conversation (`wait_until` of its record, seconds); null — no wait, its wake waits in the queue, or a
 *  time that cannot be true (bounds.ts: the conversation waits, and its time is not said) */
export const wakeAt = (s: SessionInfo | null | undefined): number | null => (waitsWake(s) ? bounded(s?.wait_until, 'time') : null);
/** The state of a conversation from its entry in the session tree, in the adapter's order: the bot waits for the owner
 *  (a permission request or a question) — `waiting`; a turn, or the engine's background tasks after it — `working`; at
 *  rest with messages that wait for one of the bot's slots — `waiting_slot`; at rest — `idle`; no process — `stopped`
 *  (`idle` while the owner has it open in a terminal). At rest or with no process (agentd botlimit.rs `thread_state`): the
 *  owner's pause of the bot holds it — `paused`; its settings are waited for — `waiting_settings`; the usage limit of its
 *  account holds it — `waiting_limit`; the budget of the conversation holds the bot's events — `waiting_budget`; a wait will
 *  wake it — `waiting_wake`; the core's spending stop holds it — `waiting_host_limit` (the record's word says which hold is the first:
 *  `slot` > `pause` > `host_limit` > `settings` > `limit` > `budget`). */
export function threadState(s: SessionInfo): Exclude<ThreadState, 'missing' | 'unknown'> {
  if ((s.pending ?? 0) > 0 || s.status === 'waiting') return 'waiting';
  if (s.status === 'starting' || s.status === 'working') return 'working';
  if (s.status === 'idle' && (s.background ?? 0) > 0) return 'working';
  if (s.status === 'idle' && s.waits_for === 'slot') return 'waiting_slot';
  const rest = s.status === 'idle' || s.tui ? 'idle' : 'stopped';
  return HELD.get(String(s.waits_for)) ?? (waitsWake(s) ? 'waiting_wake' : rest);
}
/** The state of a conversation at rest by the word of its record that says what holds it: a word the app does not know says
 *  nothing — as before */
const HELD = new Map<string, 'paused' | 'waiting_settings' | 'waiting_limit' | 'waiting_budget' | 'waiting_host_limit' | 'waiting_day'>([['pause', 'paused'], ['settings', 'waiting_settings'], ['limit', 'waiting_limit'], ['budget', 'waiting_budget'], ['host_limit', 'waiting_host_limit'],
  // (before the wake of a wait — `wait_until` is the midnight of the day budget here, not "waiting ↻
  // until …")
  ['day_budget', 'waiting_day']]);
/** How long a conversation the tree does not have is "just opened" and not "missing", seconds — by this device's clock,
 *  from the moment the app first saw it so (never from `created_at`: that is the service's clock): the tree comes by
 *  push, and without the hub is read every ten seconds */
export const THREAD_GRACE = 20;
/** The word of a state, as a dictionary key: a conversation without a process is free as an idle one is — a message
 *  starts it; `unknown` has no word. */
export const stateKey = (st: ThreadState): string | null => (st === 'unknown' ? null : `bots.th.st.${st === 'stopped' ? 'idle' : st}`);

/** The conversation a worker stands under: the living one that started it (`bot.by`). Null — it was started by a
 *  conversation closed since or by a former chat: no living conversation is told of what it does. */
export const workerHome = (w: SessionInfo, live: Set<string>): string | null => (w.bot?.by && live.has(w.bot.by) ? w.bot.by : null);
/** A conversation's title: the owner's own name for it, else the one it was opened with */
export const threadTitle = (s: SessionInfo | null | undefined): string => (s ? s.label || s.title || '' : '');
