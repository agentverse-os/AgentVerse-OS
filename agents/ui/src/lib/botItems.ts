// A bot's items. In the code an item; the owner reads "task", and that word lives in the dictionaries only (`item.*`). The
// service keeps a copy of each bot's items — `GET /bots/{id}/items`, a stopped workspace's too —, one item with its events
// comes from the workspace (`GET /bots/{id}/items/{n}[?after=]`), and the owner closes one (`POST …/close`). Everything is
// read leniently here, the way botContext.ts reads "bot context": a field a service does not send is a block that is not
// drawn. What a bot wrote — a title, a note, a link's title, a path — is text and never markup; an address becomes a link
// only when it is http(s) by the app's own look at it. Here too: a question of the bot to the owner on an item (`ask`), the
// owner's answer (`POST …/answer`), the questions of "Inbox" (`asks[]`), the epoch of the store in the body of the owner's
// writes, the title of an item's conversation (`chat_title`) and why a copy is `supported: false` (`why`); the wait of an
// item that waits (`wait`), the bot's next wake (`next_wake_at` of the list), the feed's lines of a wait set and over.
import { own, plainId } from './api';
import { bounded } from './bounds';

export type ItemStatus = 'planned' | 'working' | 'waiting' | 'needs_owner' | 'done' | 'canceled';
export const STATUSES: readonly ItemStatus[] = ['planned', 'working', 'waiting', 'needs_owner', 'done', 'canceled'];
/** The open statuses in the order of the panel's groups: what waits for the owner first */
export const OPEN_ORDER: readonly ItemStatus[] = ['needs_owner', 'working', 'waiting', 'planned'];
export const isOpen = (s: ItemStatus) => s !== 'done' && s !== 'canceled';
export type Who = 'bot' | 'owner' | 'system';
/** `worker` — a conversation of a worker of the bot (a plain id); `url` — an address, http(s) only; `file` — a path, shown
 *  as text */
export interface ItemLink { kind: 'worker' | 'url' | 'file'; ref: string; title: string | null }
/** An option the bot offers: its name and maybe a line that explains it — the bot's words, both */
export interface AskOption { label: string; detail: string | null }
/** A question of the bot to the owner: `id` — the number of its event `asked`, what an answer names; when it was asked;
 *  the question (one line); the options — none: the owner answers in words only —; the one the bot recommends, by its
 *  place from 0; the context (several lines). Only an item that waits for the owner has one. */
export interface ItemAsk { id: number; at: number | null; question: string; options: AskOption[]; recommended: number | null; context: string }
/** A wait of the bot on an item: its number (the id of its event `wait_set`), when it was set and its time (seconds: then it
 *  wakes the bot, unless an event of a worker it names comes first), the workers it waits for (plain ids of their
 *  conversations, at most 16; none — its time alone), what it waits for in the bot's words (one line, at most 200), and what
 *  holds its wake (`day_budget` — the time was up while the bot's day budget was used up: it wakes at the workspace's local
 *  midnight; a word of a later adapter — held, by what the app does not say), and when a held wake goes (`retry_at`: this
 *  wait's own — the list's `next_wake_at` is the nearest of all the bot's waits, and says nothing of this one; null — the copy
 *  does not say); `queued` — its wake stands in the queue of the item's conversation (it waits for a slot, a turn or the
 *  owner's word; the copy says only `true`). Only an item that waits — for an event, or for the owner with a question open —
 *  has one. */
/** `conversations`: the conversations whose end of a turn the wait waits for — plain ids, four at most */
export interface ItemWait { id: number; since: number | null; until: number | null; workers: string[]; conversations: string[]; note: string | null; held: string | null; retry_at: number | null; queued: boolean }
/** An item as the panel draws it. Times are seconds (the contract sends milliseconds). `chat_title` — the title of its
 *  conversation as the workspace knows it: what names it when the tree does not have it (a stopped workspace). */
export interface Item {
  n: number; title: string; about: string; done_means: string; status: ItemStatus; chat: string; chat_title: string | null; links: ItemLink[]; version: number;
  created_at: number | null; updated_at: number | null; closed_at: number | null; closed_by: 'bot' | 'owner' | null; close_note: string | null;
  last: { at: number | null; by: Who; kind: string; text: string } | null;
  ask: ItemAsk | null;
  wait: ItemWait | null;
}
/** An event of an item: `chat` — the conversation the bot wrote from (null — the owner); `data` — by `kind`, bounded by the
 *  service; a link in it is the app's own look again */
export interface ItemEvent { id: number; ts: number | null; by: Who; chat: string | null; kind: string; data: Record<string, unknown> }
/** The copy of a bot's items. `supported` — true; false — the workspace's adapter or the core does not keep items yet
 *  (nothing of them is drawn, the panel says why); null — a service from before the items (no route: 404) or an answer of no
 *  known shape: nothing new at all. `running` — the workspace ran when the service answered; `at` — when the copy was last
 *  read well (seconds; null — not read yet: "not read", not "no items"); `epoch` — the store's: when it changes, the numbers
 *  are other items now; `failed` — the words of the last read when it failed (the items are those read last); `why` — with
 *  `supported: false`, what does not keep them yet: the workspace's adapter or the platform's core (null — not said);
 *  `next_wake_at` — the bot's next wake by its waits (a wait's time, the midnight of one the day budget holds; seconds), a
 *  stopped workspace's too — the time it would wake then; null — no wait, or an adapter from before them. `adapter` — the
 *  level of items the workspace's agent keeps (its `bot_items`, 1–99; below 3 it keeps no budget of a conversation); null —
 *  the service does not know it, or one from before. */
export interface Items { supported: boolean | null; running: boolean; at: number | null; epoch: string | null; items: Item[]; closed: Item[]; failed: string | null; why: 'agent' | 'core' | null; next_wake_at: number | null; adapter: number | null }
export const NO_ITEMS: Items = { supported: null, running: false, at: null, epoch: null, items: [], closed: [], failed: null, why: null, next_wake_at: null, adapter: null };

type Raw = Record<string, any>;
const arr = (v: unknown): Raw[] => (Array.isArray(v) ? v.filter(x => x && typeof x === 'object') : []);
/** The characters no view of a text shows — zero-width ones, the controls of the writing direction, the tag block —: a line
 *  could read as something else (the service takes them out too, agents botitems.rs `invisible`) */
const INVISIBLE = /[\u200B-\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF\u180E\u061C\u00AD\u034F\u2028\u2029\u{E0000}-\u{E007F}\u{E0100}-\u{E01EF}]/gu;
const HAS_INVISIBLE = new RegExp(INVISIBLE.source, 'u');
/** a text of several lines: no controls but the line feed and the tab, no invisible characters, at most `max` characters */
const text = (v: unknown, max: number): string => (typeof v === 'string' ? [...v.replace(/\r\n?/g, '\n').replace(INVISIBLE, '').replace(/[\u0000-\u0008\u000B-\u001F\u007F-\u009F]/g, '')].slice(0, max).join('').trim() : '');
/** a text of one line: its runs of blanks and controls are one space each */
const line = (v: unknown, max: number): string => (typeof v === 'string' ? [...v.replace(INVISIBLE, '').replace(/[\u0000-\u001F\u007F-\u009F]/g, ' ').replace(/\s+/g, ' ').trim()].slice(0, max).join('') : '');
const safe = (v: unknown): number | null => (typeof v === 'number' && Number.isSafeInteger(v) && v >= 0 ? v : null);
/** a time of the workspace in seconds, when it can be true (bounds.ts); else none — the words without the time */
const at = (v: unknown): number | null => bounded(v, 'time');
/** The limits of the model: a title, a description, "done means", a note, a path, a link's address */
const TITLE_MAX = 120, ABOUT_MAX = 2000, DONE_MAX = 500, NOTE_MAX = 2000, PATH_MAX = 300, URL_MAX = 500;
const N_MAX = 999_999_999;
/** …and of a question: the question, an option's name and its line, the context, how many options; the owner's own answer,
 *  in characters as the service counts them */
const QUESTION_MAX = 300, LABEL_MAX = 80, DETAIL_MAX = 200, CONTEXT_MAX = 1000, OPTIONS_MAX = 6;
export const ANSWER_MAX = 2000;
/** The epoch of a store: Latin letters and digits, up to 64 */
const epochOf = (v: unknown): string | null => (typeof v === 'string' && /^[A-Za-z0-9]{1,64}$/.test(v) ? v : null);
const who = (v: unknown): Who | null => (v === 'bot' || v === 'owner' || v === 'system' ? v : null);
/** An adapter's short word: the kind of an event */
const word = (v: unknown): v is string => typeof v === 'string' && /^[a-z_]{1,24}$/.test(v);

/** An address the app may make a link of: `http://` or `https://` with something after it, at most 500 characters, no
 *  blank, control or invisible character in it — the rule of agentd and of the service (`http_url`). A link of a feed's
 *  line comes from the workspace's journal unchecked, and goes through here before it is a link. */
export function httpUrl(u: unknown): u is string {
  if (typeof u !== 'string' || [...u].length > URL_MAX) return false;
  const m = /^https?:\/\/(.*)$/i.exec(u);
  return !!m && m[1].length > 0 && !m[1].startsWith('/') && !/[\s\u0000-\u001F\u007F-\u009F]/.test(u) && !HAS_INVISIBLE.test(u);
}
/** A link of an item, or of an event: a worker by a plain id, an http(s) address, a path; anything else is left out */
export function link(raw: unknown): ItemLink | null {
  if (!raw || typeof raw !== 'object') return null;
  const o = raw as Raw; const title = line(o.title, TITLE_MAX) || null;
  if (o.kind === 'worker' && plainId(o.ref)) return { kind: 'worker', ref: o.ref, title };
  if (o.kind === 'url' && httpUrl(o.ref)) return { kind: 'url', ref: o.ref, title };
  if (o.kind === 'file') { const p = line(o.ref, PATH_MAX); return p ? { kind: 'file', ref: p, title } : null; }
  return null;
}
/** A question of an item: an id, a question, and options each of which reads — an option is answered by its place, so one
 *  that does not read leaves no question at all (the way the service has it: dropping it would move the others); a
 *  recommended one only by a place there is; the bot's texts cut to their lines, without what no view shows */
export function askOf(raw: unknown): ItemAsk | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const o = raw as Raw; const id = safe(o.id); const question = line(o.question, QUESTION_MAX);
  if (!id || !question) return null;
  const list: unknown[] | null = o.options == null ? [] : Array.isArray(o.options) ? o.options : null;
  if (!list || list.length > OPTIONS_MAX) return null;
  const options: AskOption[] = [];
  for (const x of list) {
    const label = x && typeof x === 'object' ? line((x as Raw).label, LABEL_MAX) : '';
    if (!label) return null;
    options.push({ label, detail: line((x as Raw).detail, DETAIL_MAX) || null });
  }
  const r = o.recommended;
  return { id, at: at(o.at), question, options, recommended: typeof r === 'number' && Number.isInteger(r) && r >= 0 && r < options.length ? r : null, context: text(o.context, CONTEXT_MAX) };
}
/** A wait of an item: a number, and what of the rest reads — the workers by plain ids (each once, at most 16), the bot's note
 *  cut to its line without what no view shows, the word of what holds its wake */
export function waitOf(raw: unknown): ItemWait | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const o = raw as Raw; const id = safe(o.id);
  if (!id) return null;
  const workers = [...new Set((Array.isArray(o.workers) ? o.workers : []).filter((w: unknown): w is string => plainId(w)))].slice(0, 16);
  const held = typeof o.held === 'string' && /^[a-z_]{1,32}$/.test(o.held) ? o.held : null;
  const conversations = [...new Set((Array.isArray(o.conversations) ? o.conversations : []).filter((c: unknown): c is string => plainId(c)))].slice(0, 4);
  return { id, since: at(o.since), until: at(o.until), workers, conversations, note: line(o.note, 200) || null, held, retry_at: held ? at(o.retry_at) : null, queued: o.queued === true };
}
/** An item: its number, one of the six statuses, a plain id of its conversation and a title — or it is no item */
export function item(raw: unknown): Item | null {
  if (!raw || typeof raw !== 'object') return null;
  const o = raw as Raw;
  const n = safe(o.n); const status = o.status as ItemStatus; const title = line(o.title, TITLE_MAX);
  if (!n || n > N_MAX || !STATUSES.includes(status) || !plainId(o.chat) || !title) return null;
  const closed = !isOpen(status);
  const l = o.last && typeof o.last === 'object' ? (o.last as Raw) : null; const lb = who(l?.by);
  return {
    n, title, about: text(o.about, ABOUT_MAX), done_means: text(o.done_means, DONE_MAX), status, chat: o.chat, chat_title: line(o.chat_title, TITLE_MAX) || null,
    links: arr(o.links).slice(0, 200).map(link).filter((x): x is ItemLink => !!x).slice(0, 12), version: safe(o.version) ?? 0,
    created_at: at(o.created_at), updated_at: at(o.updated_at), closed_at: closed ? at(o.closed_at) : null,
    closed_by: closed && (o.closed_by === 'bot' || o.closed_by === 'owner') ? o.closed_by : null, close_note: closed ? text(o.close_note, NOTE_MAX) || null : null,
    last: l && lb && word(l.kind) ? { at: at(l.at), by: lb, kind: l.kind, text: line(l.text, 200) } : null,
    // a question stands only on an item that waits for the owner; a wait, on one that waits — for an event, or for the owner
    ask: status === 'needs_owner' ? askOf(o.ask) : null,
    wait: status === 'waiting' || status === 'needs_owner' ? waitOf(o.wait) : null,
  };
}
/** An event of item `n`: its id, who, a kind that is a short word; the conversation as a plain id only; a link in the data
 *  only as a link may be */
export function event(raw: unknown, n: number): ItemEvent | null {
  if (!raw || typeof raw !== 'object') return null;
  const o = raw as Raw; const id = safe(o.id); const by = who(o.by);
  if (!id || o.item !== n || !by || !word(o.kind)) return null;
  const data: Record<string, unknown> = o.data && typeof o.data === 'object' && !Array.isArray(o.data) ? { ...o.data } : {};
  if ('link' in data) { const l = link(data.link); if (l) data.link = l; else delete data.link; }
  return { id, ts: at(o.ts), by, chat: plainId(o.chat) ? o.chat : null, kind: o.kind, data };
}
/** The answer of `GET /bots/{id}/items`: each number once, the open items by number (at most 30), the closed ones newest
 *  first as they came (at most 20) — by their own status, whichever list they came in */
export function readItems(raw: unknown): Items {
  const o = (raw && typeof raw === 'object' ? raw : {}) as Raw;
  const supported = o.supported === true ? true : o.supported === false ? false : null;
  const seen = new Set<number>(); const open: Item[] = []; const closed: Item[] = [];
  if (supported) for (const k of ['items', 'closed']) for (const r of arr(o[k]).slice(0, 200)) {
    const i = item(r); if (!i || seen.has(i.n)) continue;
    seen.add(i.n); (isOpen(i.status) ? open : closed).push(i);
  }
  open.sort((a, b) => a.n - b.n);
  const failed = line(o.failed, 300);
  return { supported, running: o.running === true, at: at(o.at), epoch: epochOf(o.epoch), items: open.slice(0, 30), closed: closed.slice(0, 20), failed: failed || null,
    why: supported === false && (o.why === 'agent' || o.why === 'core') ? o.why : null, next_wake_at: supported ? at(o.next_wake_at) : null,
    adapter: typeof o.adapter === 'number' && Number.isInteger(o.adapter) && o.adapter >= 1 && o.adapter <= 99 ? o.adapter : null };
}
/** `GET /bots/{id}/items/{n}`: the item (null — not this one, or an adapter without items), up to 50 events old to new,
 *  `more` — earlier ones exist (without `after`) or later ones (with it) */
export interface ItemAnswer { supported: boolean; epoch: string | null; item: Item | null; events: ItemEvent[]; more: boolean }
export function readOne(raw: unknown, n: number): ItemAnswer {
  const o = (raw && typeof raw === 'object' ? raw : {}) as Raw;
  const it = item(o.item);
  const seen = new Set<number>();
  const events = arr(o.events).slice(0, 200).map(e => event(e, n)).filter((e): e is ItemEvent => !!e && !seen.has(e.id) && !!seen.add(e.id)).slice(0, 50);
  return { supported: o.supported !== false, epoch: epochOf(o.epoch), item: it && it.n === n ? it : null, events, more: o.more === true };
}
/** `POST …/close` and `POST …/answer`: the item as the workspace has it now, whether it changed (false — it was closed so already; the
 *  answer's request_id was an answer already), the store's epoch at that write; `waitsFor` — an answer recorded that waits for a
 *  living conversation of the bot (`waits_for: "chat"` — the item has none now; the bot gets the answer as soon as it has one);
 *  `inbox` — the record of the host's inbox the answer is (as the service gave it, read through botInbox.ts `entryOf` — a new app
 *  looks at it, not at `waits_for`) */
export interface Closed { item: Item | null; changed: boolean; epoch: string | null; waitsFor: 'chat' | null; inbox: unknown }
export function readClosed(raw: unknown, n: number): Closed {
  const o = (raw && typeof raw === 'object' ? raw : {}) as Raw; const it = item(o.item);
  return { item: it && it.n === n ? it : null, changed: o.changed !== false, epoch: epochOf(o.epoch), waitsFor: o.waits_for === 'chat' ? 'chat' : null, inbox: o.inbox ?? null };
}
/** What an answer sends: the question it answers, an option by its place or the owner's own words, its request_id — new for
 *  each answer, the same when the same answer is sent again after the connection broke —, and the epoch of the store the
 *  question was shown from (none — the store had none: as before) */
export type AnswerBody = { ask: number; request_id: string; epoch?: string } & ({ option: number } | { text: string });

// ---- "Inbox": the bots' questions (`asks[]` of `GET /inbox` and of the hub's frame `inbox`)
/** A question of "Inbox": `key` stands while the question is open — `ask:<bot>:<epoch>:<n>:<ask id>`, the epoch `0` when
 *  the store has none —, `epoch` is the store's: the field the service gives, and what the key names of it only when there
 *  is no field (an older service); whose (the bot, its name and portrait, its workspace), the item and its conversation,
 *  the question, whether the workspace runs (by the service's snapshot) */
export interface AskEntry { key: string; bot: string; name: string; avatar: string; project: string; n: number; title: string; chat: string; ask: ItemAsk; running: boolean; epoch: string | null }
/** The key of a question as the service makes it */
export const askKey = (bot: string, epoch: string | null, n: number, ask: number) => `ask:${bot}:${epoch ?? '0'}:${n}:${ask}`;
/** `asks[]` read as the copy is: plain ids, a number, a title, a question that reads; each key once, and one question of a task
 *  (a card of "Inbox" is its task's); an answer of no known shape — none (a service from before the questions sends no `asks`) */
export function readAsks(v: unknown): AskEntry[] {
  const out: AskEntry[] = []; const seen = new Set<string>(); const tasks = new Set<string>();
  for (const o of arr(v).slice(0, 200)) {
    const n = safe(o.n); const ask = askOf(o.ask); const title = line(o.title, TITLE_MAX); const key = typeof o.key === 'string' && o.key.length <= 300 ? o.key : '';
    if (!key || seen.has(key) || !plainId(o.bot) || !plainId(o.project) || !plainId(o.chat) || !n || n > N_MAX || !ask || !title) continue;
    const k = key.split(':');
    const named = k.length === 5 && k[0] === 'ask' && k[1] === o.bot && k[3] === String(n) && k[4] === String(ask.id);
    const epoch = o.epoch != null ? epochOf(o.epoch) : named && k[2] !== '0' ? epochOf(k[2]) : null;
    const task = `${o.bot}:${epoch ?? '0'}:${n}`;
    if (tasks.has(task)) continue;
    seen.add(key); tasks.add(task);
    out.push({ key, bot: o.bot, name: line(o.name, 80), avatar: typeof o.avatar === 'string' ? o.avatar.slice(0, 300) : '', project: o.project, n, title, chat: o.chat, ask, running: o.running === true, epoch });
  }
  return out;
}
/** A request_id of an answer: Latin letters, digits and `-`, as the service takes them — `crypto.randomUUID` is there only in a
 *  secure context, the random bytes everywhere */
export function requestId(): string {
  const b = new Uint8Array(12); crypto.getRandomValues(b);
  return `ans-${Date.now().toString(36)}-${[...b].map(x => x.toString(16).padStart(2, '0')).join('')}`;
}

// ---- the calls (OWN = /agents/api: the service; it answers the list from its copy, the rest through the workspace)
const B = (id: string) => `/bots/${encodeURIComponent(id)}/items`;
export const itemsApi = {
  list: async (bot: string) => readItems(await own<Raw>('GET', B(bot))),
  /** `after` — the id of the last event the card has: the first 50 after it come; `before` — the id of the first one it has
   * : the last 50 before it, `more` — earlier ones still. An older service does not know `before` and answers the last 50
   * again */
  one: async (bot: string, n: number, after?: number | null, before?: number | null) => readOne(await own<Raw>('GET', `${B(bot)}/${n}${after ? `?after=${after}` : before ? `?before=${before}` : ''}`), n),
  /** the owner closes an item: done or canceled, with a note or without; `epoch` — the store's the card was opened under
   *  (another one now — 409, nothing changed); the service's refusals come back as its words */
  close: async (bot: string, n: number, status: 'done' | 'canceled', note: string, epoch: string | null = null) =>
    readClosed(await own<Raw>('POST', `${B(bot)}/${n}/close`, { status, ...(note.trim() ? { note: note.trim() } : {}), ...(epoch ? { epoch } : {}) }), n),
  /** the owner answers an item's question: the service's refusals come back as its words, with their status */
  answer: async (bot: string, n: number, body: AnswerBody) => readClosed(await own<Raw>('POST', `${B(bot)}/${n}/answer`, body), n),
};

/** The word of a status, as a dictionary key: "at work", "waits for you", "waits for an event", "planned", "done",
"canceled" */
export const statusKey = (s: ItemStatus) => `item.st.${s}`;
export const isStatus = (s: unknown): s is ItemStatus => STATUSES.includes(s as ItemStatus);
/** A text of a line of a feed or of the diary as it is shown: what the workspace's journal carries is nobody's check but
 *  this one — one line, no invisible characters, at most `max` characters */
export const lineText = (v: unknown, max: number): string => line(v, max);
/** The ops of a feed's line `system/bot_item` this app tells (among them `answer_lost` — an answer that did not reach the bot,
 *  its question back; a wait set and over — on an item, or without one: a line without `n`) */
export const FEED_OPS: ReadonlySet<string> = new Set(['made', 'edited', 'status', 'commented', 'linked', 'closed', 'reopened', 'rehomed', 'asked', 'answered', 'answer_lost', 'wait_set', 'wait_over',
  // a task moved to a conversation the bot opened — the line in both conversations (`from`, `to`)
  'moved']);
/** Why an answer did not reach the bot (`why` of `answer_lost`): the engine did not take it three times, or agentd went down
 *  in the middle of its turn three times — the dictionary key of the words, or null for a word this app does not know */
export const lostWhyKey = (why: unknown) => (why === 'engine' ? 'item.lostWhy.engine' : why === 'restarts' ? 'item.lostWhy.restarts' : null);
/** The bot's tools of the items (agentd `BOT_TOOLS`): the calls are told in the app's words, never by their names */
export const ITEM_TOOLS: ReadonlySet<string> = new Set(['add_item', 'update_item', 'close_item', 'list_items', 'show_item', 'ask_owner']);
/** The mark of the owner's answer on the message that carries it to the bot (`item_answer` of a `user` event): the item,
 *  the question, the option by its place (none — the owner's own words); and what to show of it: the option's name, the
 *  owner's own words as he wrote them (lines and all), the task's title and the question at the moment of the answer —
 *  null when an older agent gives none (the app reads them from the text for the bot then) */
export interface AnswerMark { n: number; ask: number; option: number | null; label: string | null; words: string | null; title: string | null; question: string | null }
export function answerMark(v: unknown): AnswerMark | null {
  if (!v || typeof v !== 'object') return null;
  const o = v as Raw; const n = safe(o.n); const ask = safe(o.ask); const k = o.option;
  return n && n <= N_MAX && ask ? { n, ask, option: typeof k === 'number' && Number.isInteger(k) && k >= 0 && k < OPTIONS_MAX ? k : null,
    label: line(o.label, LABEL_MAX) || null, words: text(o.words, ANSWER_MAX) || null, title: line(o.title, TITLE_MAX) || null, question: line(o.question, QUESTION_MAX) || null } : null;
}
/** A text of several lines as the workspace gave it — a comment or a question in an event of an item, the owner's answer,
 *  the platform's note at the end of a message (`note` of a `user` event) —: no invisible characters, no controls but the
 *  line feed and the tab, at most `max` */
export const noteText = (v: unknown, max = 4000): string => text(v, max);
/** The fields an edit names, in the owner's words */
export const fieldKey = (f: string) => (f === 'title' || f === 'about' || f === 'done_means' ? `item.f.${f}` : null);
