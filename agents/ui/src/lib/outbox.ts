// Outbox without a network: messages sent while the connection was lost wait in the IndexedDB `agents-outbox` and go out in order when the network returns — from
// the app (the online event / a live socket) or from the service worker (Background Sync where available). The same database and the same record shape as in
// public/sw-extra.js. A message to a room of the bots goes through here always, with a network or without (below, "the messages of the rooms"). Its files go
// before it (at the end, "the files of the messages").
import { api, agents, OfflineError } from './api';
import { t } from './i18n';
import { forgetting } from './ownerData';
import { roomApi, roomNo, uploadApi, type NoRoom, type Picture, type SayBody } from './roomsLite';
import { changed, fileOf, keptAll, letFiles, LOST, progress, refusedHere, step, tidyFiles, within, type Sent } from './uploads';
import { dropWake, holdWake } from './wakelock';
import type { Refused } from './flowsLite';

/** `inbox` — a message to a conversation of a bot through the host's inbox: it goes there under its own request_id, so a send the
 *  network cut and sent again is one record (the service gives back the same one) */
export type OutboxItem = { id: string; project: string; session: string; content: unknown[]; text: string; at: number; error?: string; sending?: number; inbox?: { bot: string; chat: string; request_id: string };
  /** the word of a refusal by a spending limit — 402 with `code: "spending_stop"` — and which limit (`reason`: `workspace`,
   *  `total`): the outbox says it as a send does (botLimits.ts `stopWhy`), not by the refusal's text alone */
  code?: string; reason?: string;
  /** a message to a room: `id` — the room's; `rid` — the message's own number, the `id` of the item too: sent twice, it is one message. `project` is the workspace,
   *  `session` — `room:<id>`, the words are in `text`. `sending`: absent — on its way since the press, 0 — a try had no answer and it waits for the network, else —
   *  tried again since then (ms). `files` — pictures it carries itself, or files that go to the host before it, by their numbers there: their bytes are in
   *  uploads.ts, and a worker of before, who looks for `data` in each, stops at them and waits */
  room?: { id: string; rid: string; to: string[]; all: boolean; shown: string[]; files: Picture[] | Sent[] };
  /** …beside `why: "full"` of a file: what would make room for it */
  no?: NoRoom;
  /** …the code of the service's refusal (roomsLite.ts `roomRefusal`), beside `error`, its words: it goes no more by itself. An `error` with no code is no refusal of a room's message — a worker of
   *  before the rooms may have tried it as a message to a chat */
  why?: string };
/** the word of a refusal the outbox keeps beside its text: `code` and `reason` of a 402 — short words, else none */
export function refusalWord(status: unknown, body: unknown): { code?: string; reason?: string } {
  const b = body && typeof body === 'object' && !Array.isArray(body) ? (body as Record<string, unknown>) : null;
  const word = (v: unknown) => (typeof v === 'string' && /^[a-z_]{1,40}$/.test(v) ? v : undefined);
  const code = status === 402 ? word(b?.code) : undefined; const reason = code ? word(b?.reason) : undefined;
  return { ...(code ? { code } : {}), ...(reason ? { reason } : {}) };
}

const DB = 'agents-outbox'; const STORE = 'items';
function open(): Promise<IDBDatabase> {
  return new Promise((res, rej) => {
    if (typeof indexedDB === 'undefined') { rej(new Error(t('own.noStore'))); return; }
    const rq = indexedDB.open(DB, 1);
    rq.onupgradeneeded = () => { const db = rq.result; if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE, { keyPath: 'id' }); };
    rq.onsuccess = () => res(rq.result); rq.onerror = () => rej(rq.error);
  });
}
function tx<T>(mode: IDBTransactionMode, run: (st: IDBObjectStore) => IDBRequest<T> | void): Promise<T> {
  return open().then(db => new Promise<T>((res, rej) => {
    const t = db.transaction(STORE, mode); const st = t.objectStore(STORE); const rq = run(st); let out: T;
    if (rq) rq.onsuccess = () => { out = rq.result; };
    // (a browser out of room ends the transaction with no error of a request: `abort` alone)
    t.oncomplete = () => { db.close(); res(out!); }; t.onerror = t.onabort = () => { db.close(); rej(t.error); };
  }));
}
export const listOutbox = () => tx<OutboxItem[]>('readonly', st => st.getAll() as IDBRequest<OutboxItem[]>).then(l => (l ?? []).sort((a, b) => a.at - b.at)).catch(() => [] as OutboxItem[]);
export const putOutbox = (item: OutboxItem) => (forgetting() ? Promise.resolve() : tx<void>('readwrite', st => { st.put(item); }).catch(() => {}));
export const delOutbox = (id: string) => tx<void>('readwrite', st => { st.delete(id); }).catch(() => {});
/** Claim a record in one transaction (the worker and the app must not send it twice): when it was taken, ms; 0 — already taken by someone or failed */
function claimOutbox(id: string): Promise<number> {
  return open().then(db => new Promise<number>((res, rej) => {
    const t = db.transaction(STORE, 'readwrite'); const st = t.objectStore(STORE); const rq = st.get(id) as IDBRequest<OutboxItem | undefined>; let took = 0;
    rq.onsuccess = () => { const it = rq.result; if (!it || it.error || (it.sending && Date.now() - it.sending < 60000)) return; took = Date.now(); st.put({ ...it, sending: took }); };
    t.oncomplete = () => { db.close(); res(took); }; t.onerror = () => { db.close(); rej(t.error); };
  })).catch(() => 0);
}
/** Lets a claimed record go, with the word of a refusal if there is one — while it is the record that was claimed: the owner may have taken the message away meanwhile, and it does not come back */
const letGo = (id: string, took: number, more: Partial<OutboxItem> = {}) => (forgetting() ? Promise.resolve() : tx<void>('readwrite', st => {
  const rq = st.get(id) as IDBRequest<OutboxItem | undefined>; rq.onsuccess = () => { if (rq.result?.sending === took) st.put({ ...rq.result, sending: 0, ...more }); };
}).catch(() => {}));
/** How long a message has waited here since moment `at`, ms (what was said in its chat meanwhile the owner has not seen); 0 — it went as it was written */
export const waitedSince = (at: number): number => { const ms = Date.now() - at; return ms > 3000 ? ms : 0; };
/** Outbox version for subscribers (Chat re-reads its list) */
export const outboxVersion = { n: 0, bump() { this.n++; window.dispatchEvent(new CustomEvent('agents:outbox')); } };

/** Put a message into the outbox and ask for background sync (Chromium); the online event is enough for the others */
export async function enqueueOutbox(project: string, session: string, content: unknown[], text: string, inbox?: OutboxItem['inbox']): Promise<OutboxItem> {
  const item: OutboxItem = { id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`, project, session, content, text, at: Date.now(), ...(inbox ? { inbox } : {}) };
  await putOutbox(item); askSync();
  return item;
}
// (the background sync is asked for without waiting for it: `ready` comes only once a worker is active — never where there is none —,
// and the message is in the outbox already)
function askSync() { try { void navigator.serviceWorker?.ready.then(reg => (reg as unknown as { sync?: { register: (tag: string) => Promise<void> } }).sync?.register('agents-outbox')).catch(() => {}); } catch {} }

const waits = (it: OutboxItem): { waited?: number } => { const waited = waitedSince(it.at); return waited ? { waited } : {}; };
let flushing = false, again = false;
/** Send the queue from the app: in order, bringing up a finished session; 4xx — the record stays with an error. Asked for while it is on its way, it goes through
 *  the queue once more after that: what it has just found with nobody to answer may have its chat back by now */
export async function flushOutbox(onSent?: (item: OutboxItem) => void): Promise<number> {
  if (flushing) { again = true; return 0; } flushing = true; let sent = 0;
  try {
    /** the chats nobody answers for now: what was written to one of them waits, in its order, and holds back no other chat */
    const silent = new Set<string>();
    for (const it of await listOutbox()) {
      const chat = `${it.project}:${it.session}`;
      if (it.error || it.room || silent.has(chat)) continue;   // (the rooms' go by themselves: `flushRooms`)
      const took = await claimOutbox(it.id); if (!took) continue;
      try {
        // through the host's inbox: whatever the workspace is doing, under the item's request_id; a 5xx — again later, as without a network
        if (it.inbox) {
          try { await agents.botInboxSend(it.inbox.bot, { chat: it.inbox.chat, content: it.content, request_id: it.inbox.request_id, ...waits(it) }); }
          catch (e) { if ((e as { status?: number }).status != null && (e as { status: number }).status >= 500) { await letGo(it.id, took); break; } throw e; }
          await delOutbox(it.id); sent++; onSent?.(it); continue;
        }
        let offline = false; const info = await api.sessionGet(it.project, it.session).then(r => r.info).catch((e) => { offline = e instanceof OfflineError; return null; });
        // no network, a workspace that is stopped, one whose adapter is not back yet: it waits, and the record is let go at once — whoever tries next (the chat that comes up, the
        // hub back on the line) must not find it taken for a minute
        if (!info) { await letGo(it.id, took); if (offline) break; silent.add(chat); continue; }
        // (a chat that goes to another engine with this message: the one it leaves is not brought back for it)
        if (!info.engine_next && (info.alive === false || info.status === 'exited' || info.status === 'error')) { await api.sessionCreate(it.project, { resume: it.session }); await new Promise(r => setTimeout(r, 1500)); }
        await api.sessionPrompt(it.project, it.session, it.content, waitedSince(it.at));
        await delOutbox(it.id); sent++; onSent?.(it);
      } catch (e) {
        if (e instanceof OfflineError) { await letGo(it.id, took); break; }   // no network — retry later
        // the server refused — stays with the error text, and the word of a refusal by a spending limit
        const x = e as { status?: unknown; body?: unknown } | null;
        await letGo(it.id, took, { error: e instanceof Error ? e.message : String(e), ...refusalWord(x?.status, x?.body) }); continue;
      }
    }
  } finally { flushing = false; outboxVersion.bump(); }
  if (again) { again = false; sent += await flushOutbox(onSent); }
  return sent;
}

// ---------- the messages of the rooms One way out for every one of them: at the press it is kept here, and the field is empty; the app may be closed then. It is
// sent by the app or by the worker (public/sw-extra.js), whoever is there, one at a time in the order they were written, and leaves at its answer. An answer with
// a code (`why`) is a refusal: the message stays with it until the owner sends it again or takes it away. Anything else — no answer, a proxy's 502 while the
// service restarts, a session that has ended — is no word on the message: it waits and goes by itself. The service knows a message by its `rid`, so one sent twice
// is one, and nothing here has to be sure that a lost try did not arrive.

/** the messages of a browser that keeps nothing (no IndexedDB, no room left in it): of this page alone */
const unkept = new Map<string, OutboxItem>();
/** …and those that had their answer or were taken away, should the browser not take the change either; `spared` — of these the ones whose files are somebody
else's: in the field again, or kept for "Bring back" */
const over = new Set<string>(), spared = new Set<string>();
/** the browser's store has answered on this page: what it cannot give after that is an error — "nothing waits" would take the messages off the screen —, before it this browser keeps nothing */
let answers = false;
const kept = () => tx<OutboxItem[]>('readonly', st => st.getAll() as IDBRequest<OutboxItem[]>).then(l => { answers = true; return l ?? []; }, e => { if (answers) throw e; return [] as OutboxItem[]; });
const roomItems = async (): Promise<OutboxItem[]> => [...(await kept()), ...unkept.values()].filter(x => x.room && !over.has(x.id)).sort((a, b) => a.at - b.at);
/** the files of a message that go before it */
const filesOf = (it: OutboxItem | undefined): Sent[] => (it?.room?.files ?? []).flatMap(f => ('file' in f ? [f] : []));
/** The message is no more, and its files with it: `host` — it was taken away, what of them is there goes too; `false` — they are somebody else's now: its answer has them, or the field */
async function takeOut(rid: string, files: 'here' | 'host' | false = 'here'): Promise<void> {
  const it = files && (unkept.get(rid) ?? (await tx<OutboxItem | undefined>('readonly', st => st.get(rid) as IDBRequest<OutboxItem | undefined>).catch(() => undefined))); over.add(rid); if (files) spared.delete(rid); else spared.add(rid); unkept.delete(rid); await delOutbox(rid);
  // (the host is told of all of them: the answer of a first piece may have been lost)
  if (it) letFiles(filesOf(it).map(f => ({ file: f.file, have: 1 })), files === 'host');
}
/** Changes a message that is still here; false — it is not: the owner may have taken it away while it was on its way */
async function patchRoom(rid: string, patch: Partial<OutboxItem> | ((it: OutboxItem) => Partial<OutboxItem>)): Promise<boolean> {
  const put = (it: OutboxItem): OutboxItem => ({ ...it, ...(typeof patch === 'function' ? patch(it) : patch) }), own = unkept.get(rid); if (own) { unkept.set(rid, put(own)); return true; } let there = false;
  if (!forgetting() && !over.has(rid)) await tx<void>('readwrite', st => { const rq = st.get(rid) as IDBRequest<OutboxItem | undefined>; rq.onsuccess = () => { if (rq.result) { there = true; st.put(put(rq.result)); } }; }).catch(() => {}); return there;
}
let last = 0;
/** A message as the page writes it: its files are on this device still */
export type Written = Omit<SayBody, 'files'> & { files: Picture[] | Sent[] };
/** (a file is copied for a moment: what is written to that room behind it waits for it here, and no other room does) */
const puts = new Map<string, Promise<unknown>>();
/** Keeps message `b` of the owner to `room` of workspace `ws` and sends it. False — this browser keeps nothing, or not the files of this one: it is sent all the same, and lost if the page is closed before its answer */
export async function putRoomMessage(ws: string, room: string, b: Written): Promise<boolean> {
  if (forgetting()) return false;
  // (written in this order, whatever the clock does; plain copies: what the page holds in its state cannot be stored)
  const at = (last = Math.max(Date.now(), last + 1)); over.delete(b.rid);
  const files = b.files.map(f => ('file' in f ? { file: f.file, name: f.name, mime: f.mime, size: f.size, shown: f.shown, have: f.have } : { mime: f.mime, data: f.data })) as Picture[] | Sent[];
  const item: OutboxItem = { id: b.rid, project: ws, session: `room:${room}`, content: [], text: b.text, at, room: { id: room, rid: b.rid, to: [...b.to], all: b.all, shown: [...b.shown], files } };
  const write = async (): Promise<boolean> => {
    const whole = await keptAll(filesOf(item).map(f => f.file)); if (over.has(item.id)) { if (!spared.has(item.id)) letFiles(filesOf(item), true); return true; }
    const there = whole && await tx<void>('readwrite', st => { st.put(item); }).then(() => (answers = true), () => false); if (!there) unkept.set(item.id, item); return there;
  };
  const mine = (puts.get(room) ?? Promise.resolve()).then(write); puts.set(room, mine); const there = await mine; if (puts.get(room) === mine) puts.delete(room);
  outboxVersion.bump(); askSync(); void flushRooms(); return there;
}
/** What of a room has no answer yet, the oldest first (`outboxVersion` says when to look again). It fails when the browser cannot read what it has kept */
export const roomMessages = async (room: string): Promise<OutboxItem[]> => (await roomItems()).filter(x => x.room!.id === room);
/** `field` — it stands in its field again, with its files */
export async function dropRoomMessage(rid: string, field = false): Promise<void> { await takeOut(rid, field ? false : 'host'); outboxVersion.bump(); }
/** "Retry": the same message, to those who answer in the room as it is now */
export async function againRoomMessage(rid: string, b: Pick<SayBody, 'to' | 'all' | 'shown'>): Promise<void> {
  const it = (await roomItems()).find(x => x.id === rid); if (!it) return;
  await patchRoom(rid, { room: { ...it.room!, to: [...b.to], all: b.all, shown: [...b.shown] }, ...FRESH });
  outboxVersion.bump(); askSync(); void flushRooms();
}
const FRESH = { why: undefined, error: undefined, sending: undefined, no: undefined };
/** There may be room for files again — old ones were deleted, a room was, here or on another device, or while the app was shut —: the messages that had none for theirs go by themselves, whichever room they are to. One that has none still says so
 *  anew, with the numbers of now */
export async function againFull(): Promise<void> { const l = (await roomItems().catch(() => [])).filter(x => x.why === 'full'); for (const x of l) await patchRoom(x.id, FRESH); if (l.length) { outboxVersion.bump(); askSync(); } void flushRooms(); }
/** What of his has not reached its room yet, by the room — a refusal before a wait for the network, that before files on their way (words alone go in a moment) —, and the messages that were refused: for whoever shows no room */
export async function roomsUnsent(): Promise<{ of: Map<string, 'sending' | 'offline' | 'refused'>; refused: OutboxItem[] }> {
  const all = await roomItems(), of = new Map<string, 'sending' | 'offline' | 'refused'>(), says = (s: 'sending' | 'offline' | 'refused', is: (x: OutboxItem) => unknown) => { for (const x of all) if (is(x)) of.set(x.room!.id, s); };
  says('sending', x => dueOf(x).length); says('offline', x => x.sending === 0); says('refused', x => x.why); return { of, refused: all.filter(x => x.why) };
}
/** The messages of rooms that are gone leave: their words by room, for whoever tells the owner */
export async function takeGone(): Promise<{ room: string; texts: string[] }[]> {
  const list = await roomItems(), out: { room: string; texts: string[] }[] = [];
  for (const id of new Set(list.filter(x => x.why === 'gone').map(x => x.room!.id))) {
    const mine = list.filter(x => x.room!.id === id); for (const x of mine) await takeOut(x.id, 'host');
    out.push({ room: id, texts: mine.map(x => x.text).filter(Boolean) });
  }
  if (out.length) outboxVersion.bump(); return out;
}

/** The app hears here how many of those that had waited have gone, and of one refused (`e` — as api.ts `own` throws it) */
export const roomsTold: { sent: (n: number) => void; refused: (it: OutboxItem, e: unknown) => void } = { sent: () => {}, refused: () => {} };
/** how soon what waits is tried again while the page is there — not every loss is followed by a word that the network is back —, and, after a minute of that, how often */
const RETRY_MS = 10_000, SELDOM_MS = 60_000;
/** A try with no answer in this time counts as one that had none: half a minute, and as long as a slow phone (20 KB a second) needs for the pictures. A connection that hangs would hold every message after it. */
const patience = (it: OutboxItem) => 30_000 + it.room!.files.reduce((n, f) => n + ('data' in f ? f.data.length : 0), it.text.length) / 20;
/** One sender at a time, of all the windows and the worker: a lock goes with whoever held it, and the next one takes the message up at once. No locks (a page that is not secure) — no worker either */
const alone = async (run: () => Promise<void>, lock = 'agents-outbox-rooms'): Promise<void> => { if (typeof navigator !== 'undefined' && navigator.locks) await navigator.locks.request(lock, run); else await run(); };
let going = false, more = false, misses = 0, went = 0; let later: ReturnType<typeof setTimeout> | undefined;
/** Sends what waits, and what is put meanwhile: called at the start of the app, when the network or the service is back, after each message */
export async function flushRooms(): Promise<void> { misses = 0; rests.clear(); tidy(); void carryAnew(); await flush(); }
async function flush(): Promise<void> {
  if (going) { more = true; return; }
  going = true; clearTimeout(later); let waits = false; went = 0;
  try { await alone(async () => { do { more = false; waits = await pass(); } while (more); }); } catch { waits = true; } finally { going = false; }
  if (went) roomsTold.sent(went);
  if (more) void flush(); else if (waits) later = setTimeout(() => void flush(), ++misses > 6 ? SELDOM_MS : RETRY_MS);
}
/** True — something waits for the network */
async function pass(): Promise<boolean> {
  // (a room whose message had no word: what was written after it goes after it. No network at all — nobody's goes. Each is tried once a pass, whatever the browser does with what is written of it. One whose files are on their way
  // holds its own room alone — `busy` —, and that is no word of the network: it goes behind their last piece)
  const held = new Set<string>(), busy = new Set<string>(), tried = new Set<string>(); let none = false;
  while (!none) {
    const it = (await roomItems()).find(x => !x.why && !tried.has(x.id) && !held.has(x.room!.id) && !busy.has(x.room!.id)); if (!it || forgetting()) break; tried.add(it.id); if (dueOf(it).length) { busy.add(it.room!.id); continue; } if ((rests.get(it.id) ?? 0) > Date.now()) { held.add(it.room!.id); continue; }
    const { id, files, ...b } = it.room!, waited = it.sending === 0, own = filesOf(it), named = (own.length ? own.map(f => ({ file: f.file, name: f.name })) : files) as SayBody['files'];
    // (one that waits is said to be on its way again once the try has lasted: without a network it ends at once, every ten seconds)
    const said = waited ? setTimeout(() => void patchRoom(it.id, { sending: Date.now() }).then(() => outboxVersion.bump()), 1500) : undefined;
    // (its line is what says that the message has arrived: an empty page of a proxy with a status of success does not)
    try { if (!(await within(roomApi.say(id, { text: it.text, ...b, files: named, ...waits(it) }), patience(it)))?.line) throw new Error('no line in the answer'); }
    catch (e) {
      // (a file is not whole there after all: no refusal — the rest of it goes, and the message comes again)
      clearTimeout(said); const why = (e as Refused).why; if (why === 'upload' && (await short(it, e))) { busy.add(id); void carryAnew(); continue; }
      if (why && why !== 'upload') { await refuse(it, e); continue; } await patchRoom(it.id, { sending: 0 }); outboxVersion.bump(); if (e instanceof OfflineError) none = true; else held.add(id); continue;
    }
    clearTimeout(said); await takeOut(it.id); outboxVersion.bump(); if (own.length || waited) changed(); if (waited) went++;
  }
  // (what stands behind one that had no word waits too, and says so)
  const left = none || held.size ? (await roomItems()).filter(x => !x.why && !busy.has(x.room!.id)) : []; for (const x of left) if (x.sending !== 0) await patchRoom(x.id, { sending: 0 });
  if (left.length) outboxVersion.bump(); return left.length > 0;
}
/** The service has refused it: it stays with the reason until the owner decides */
async function refuse(it: OutboxItem, e: unknown): Promise<void> {
  const why = (e as Refused).why, no = roomNo(e); await patchRoom(it.id, { sending: 0, why, error: e instanceof Error ? e.message : String(e), no: no && 'of' in no ? { of: no.of, used: no.used, max: no.max, old: no.old, rooms: no.rooms } : undefined }); outboxVersion.bump(); changed(); roomsTold.refused(it, e);
}

// ---------- the files of the messages, and those in the fields of the chats of the workspaces (chatFiles.svelte.ts) They go to the host before the message that
// names them, in pieces, and by a sender of their own: one at a time of all the windows and the worker, under the lock `agents-files`. Behind every piece it is
// looked anew what is to go — a message taken away goes no further, and of several rooms the one with the least left is first: a photograph to one does not wait
// for a hundred megabytes to another. How far a file is stands in the record of its message: whoever goes on with it, after a loss of the network or in an app
// that is opened again, asks the host how much it has. A file of a chat goes as soon as it is chosen, among those of the rooms by the same measure: its message
// goes by itself behind it.

/** What has files on their way: a message of a room, the field of a chat. Of those that go to one place (`to`) the first comes first */
export interface Load {
  id: string; to: string; due: () => Sent[]; /** it says that it waits for the network */ waits: boolean;
  /** how far a file is; false — it is wanted no more */ far: (file: string, have: number) => Promise<boolean>;
  /** the host has refused a file, or its bytes are not here any more (`lost_file`); true — the others of it go on */ no: (f: Sent, e: unknown) => Promise<boolean>;
  /** taken away while its piece was on its way: that is to be deleted there too */ away: () => boolean; /** the last of its files is there */ whole: () => void;
}
/** …of the chats: what they have to send, and that nothing is heard, or that it goes on */
export const fields: { loads: () => Load[]; offline: (yes: boolean) => void } = { loads: () => [], offline: () => {} };
const ofRoom = (it: OutboxItem): Load => ({ id: it.id, to: it.room!.id, due: () => dueOf(it), waits: it.sending === 0, far: (file, have) => far(it, file, have), no: async (_f, e) => { await refuse(it, e); return false; }, away: () => !spared.has(it.id), whole: () => void flush() });
/** (a store of the rooms' messages that does not open holds up no file of a chat, which needs none) */
const roomLoads = async (): Promise<Load[]> => (await roomItems()).filter(x => !x.why && dueOf(x).length).map(ofRoom);
const loads = async (): Promise<Load[]> => { const own = fields.loads(); return [...(own.length ? await roomLoads().catch(() => []) : await roomLoads()), ...own]; };
const leftOf = (l: Load) => l.due().reduce((n, f) => n + f.size - on(f), 0);
/** The files of the chats go on: one was chosen, or is asked for anew */
export const carryFiles = (): void => void carryAnew();

/** (…and here, in this pass: a browser that does not take the change either would have one piece sent for ever) */
const reached = new Map<string, number>();
const on = (f: Sent) => reached.get(f.file) ?? f.have, dueOf = (it: OutboxItem) => filesOf(it).filter(f => on(f) < f.size);
async function far(it: OutboxItem, file: string, have: number): Promise<boolean> {
  reached.set(file, have); return patchRoom(it.id, x => ({ room: { ...x.room!, files: filesOf(x).map(f => (f.file === file ? { ...f, have } : f)) } }));
}
/** `upload`: false — it has said so time after time, or of a file nobody knows: then it is no word at all, and the message rests until the next try by the time */
const shorts = new Map<string, number>(), rests = new Map<string, number>();
async function short(it: OutboxItem, e: unknown): Promise<boolean> {
  const no = roomNo(e), f = no?.why === 'upload' ? filesOf(it).find(x => x.file === no.file) : undefined, n = (shorts.get(it.id) ?? 0) + 1; if (no?.why !== 'upload' || !f || n > 3) { shorts.delete(it.id); rests.set(it.id, Date.now() + RETRY_MS - 1000); return false; }
  shorts.set(it.id, n); return far(it, f.file, Math.min(no.have, f.size - 1));
}
let tidied = false;
function tidy(): void { if (tidied) return; tidied = true; void tidyFiles(async () => [...(await tx<OutboxItem[]>('readonly', st => st.getAll() as IDBRequest<OutboxItem[]>)), ...unkept.values()].flatMap(x => filesOf(x).map(f => f.file))); }
let carrying = false, anew = false, missed = 0; let next: ReturnType<typeof setTimeout> | undefined;
const carryAnew = (): Promise<void> => { missed = 0; return carry(); };
/** (put into the background, the page may be ended at any piece: the browser is asked to bring the worker then) */
const hid = () => { if (document.visibilityState === 'hidden') askSync(); };
async function carry(): Promise<void> {
  if (carrying) { anew = true; return; }
  carrying = true; clearTimeout(next); let waits = false, some = false; document.addEventListener('visibilitychange', hid);
  try { do { anew = false; if ((await loads()).length) { some = true; await alone(async () => { waits = await pieces(); }, 'agents-files'); } else waits = false; } while (anew); } catch { waits = true; }
  finally { carrying = false; document.removeEventListener('visibilitychange', hid); void dropWake('files'); }
  // (the messages behind them: another window may have had the lock, and have been shut behind its last piece)
  if (anew) void carry(); else if (waits) next = setTimeout(() => void carry(), ++missed > 6 ? SELDOM_MS : RETRY_MS); else if (some) void flush();
}
/** True — something waits for the network */
async function pieces(): Promise<boolean> {
  const bytes = new Map<string, Blob>(), asked = new Set<string>(), out = new Set<string>(); let still = 0; reached.clear();
  for (;;) {
    const all = (await loads()).filter(x => !out.has(x.id)); if (!all.length || forgetting()) return false;
    const it = all.filter((x, i) => all.findIndex(y => y.to === x.to) === i).reduce((a, b) => (leftOf(b) < leftOf(a) ? b : a)), f = it.due()[0], have = on(f), b = bytes.get(f.file) ?? (await fileOf(f.file));
    // (refused in this pass: a browser that does not take the word of it either would have its piece sent for ever)
    const no = async (e: unknown) => { if (!(await it.no(f, e))) out.add(it.id); };
    // (the browser has thrown it away: the message comes back into its field, and the file is in red there)
    if (!b) { await no(refusedHere('lost_file', LOST())); continue; } bytes.set(f.file, b); holdWake('files'); let to: number;
    // (one that waits is said to be on its way again once the try has lasted, as a message is)
    const says = it.waits ? setTimeout(() => void onAgain().catch(() => {}), 1500) : undefined;
    try { to = await step(f, have, asked.has(f.file), b); }
    catch (e) { if ((e as Refused).why) { await no(e); continue; } clearTimeout(says); await stall(); return true; } finally { clearTimeout(says); }
    const whole = to === f.size; still = whole || to !== have || !asked.has(f.file) ? 0 : still + 1; asked.add(f.file); if (still > 3) { await stall(); return true; }
    // (taken away while the piece was on its way: that one goes there too — unless it may come back)
    if (!(await it.far(f.file, to))) { if (it.away()) void uploadApi.drop(f.file).catch(() => {}); continue; } progress(f.file, to);
    if (it.waits) await onAgain(); if (whole) { bytes.delete(f.file); if (!it.due().length) it.whole(); }
  }
}
/** Nothing is heard: whoever has files on their way says that he waits; at the next piece that has gone — that they go again */
async function stall(): Promise<void> { fields.offline(true); for (const x of await roomItems().catch(() => [] as OutboxItem[])) if (!x.why && dueOf(x).length && x.sending !== 0) await patchRoom(x.id, { sending: 0 }); outboxVersion.bump(); changed(); }
async function onAgain(): Promise<void> { fields.offline(false); for (const x of await roomItems().catch(() => [] as OutboxItem[])) if (!x.why && filesOf(x).length && x.sending === 0) await patchRoom(x.id, { sending: Date.now() }); outboxVersion.bump(); changed(); }
