// The bytes of the files the owner sends to a room or with a message in a chat of a workspace. They are kept on this device from the moment they are chosen until
// their message has its answer or is taken away: the app may be shut meanwhile, and the worker (public/sw-extra.js) reads those of the rooms too. They stand in
// Cache Storage under the address they go to, `/agents/api/uploads/<id>`: signing out takes whatever is kept under `/api/` (ownerData.ts, and the Desktop's own
// copy of it). A browser that has no such storage — a page without https —, or no room in it, has them in the page alone. Who sends them is outbox.ts, those of a
// chat — chatFiles.svelte.ts.
import { OfflineError, OWN } from './api';
import { t } from './i18n';
import { randomKey, type Refused } from './flowsLite';
import { kindOf, pictureOf } from './images';
import { forgetting } from './ownerData';
import { FILE_SIZE, uploadApi, type Upload } from './roomsLite';

/** A file of a message on its way: the number it has on the host, its name, how much of it is there already. `shown` — a picture by its first bytes, the only kind that is drawn */
export interface Sent { file: string; name: string; mime: string; size: number; shown: boolean; have: number }
/** …and one in the field. `bad` — why it cannot go, `gone` — its bytes are not on this device any more. `data`, `url` — of a picture that is carried in the message itself, for a service from before the files */
export interface Chosen extends Sent { bad: '' | 'big' | 'empty' | 'folder' | 'gone'; data: string; url: string }

// ---------- a file is chosen: by the clip, the camera, a paste, a drop
/** `folder` — it is a folder, and is not sent */
export interface Given { f: File; folder: boolean }
/** …what is pasted or let go. (A folder is told from a file by its entry, and only while the event lasts) */
export function givenBy(d: DataTransfer | null): Given[] {
  const l = Array.from(d?.items ?? []).filter((i) => i.kind === 'file').flatMap((i) => { const e = i.webkitGetAsEntry?.(), folder = !!e?.isDirectory, f = i.getAsFile() ?? (folder ? new File([], e!.name) : null); return f ? [{ f, folder }] : []; });
  return l.length ? l : Array.from(d?.files ?? []).map((f) => ({ f, folder: false }));
}
/** It as it stands in the field: one that does not fit — with the reason —, and the bytes to be sent; none — nothing of it goes. A photograph is made smaller first; one the browser cannot read goes as a file. So does a drawing — a logo without
 *  a background, a screenshot —: the agent takes the file itself into its work */
export async function chosenOf({ f, folder }: Given): Promise<{ file: Chosen; bytes: Blob | null }> {
  const small = !folder && f.type.startsWith('image/') && !/^image\/(?:png|webp|gif|svg\+xml)$/.test(f.type) ? await pictureOf(f).catch(() => null) : null, b = small ?? f; let kind = '', bad: Chosen['bad'] = folder ? 'folder' : !b.size ? 'empty' : b.size > FILE_SIZE.one ? 'big' : '';
  if (!bad) try { kind = await kindOf(b); } catch { bad = 'gone'; }
  // (the Russian letter short i of a Mac or of an iPhone is two characters, a model writes one: such a path
  // would not open)
  return { file: { file: randomKey(), name: (b.name || 'image.png').normalize('NFC'), mime: kind || b.type, size: b.size, shown: !!kind, have: 0, bad, data: '', url: '' }, bytes: bad ? null : b };
}

/** (state.svelte.ts `hardReload` leaves it alone) */
export const FILES = 'agents-files';
const at = (file: string) => `${OWN}/uploads/${file}`, ID = /^[A-Za-z0-9_-]{16,64}$/, BAD = ['big', 'empty', 'folder', 'gone'];
const store = async (): Promise<Cache | null> => (typeof caches === 'undefined' ? null : await caches.open(FILES));

/** the files this page was given: read when the browser has not kept its copy */
const here = new Map<string, Blob>(), keeping = new Map<string, Promise<boolean>>();
/** Keeps the bytes of `file`; false — this page alone has them */
export function keepFile(file: string, b: Blob): Promise<boolean> {
  here.set(file, b);
  const p = (async () => {
    try {
      const c = await store(); if (!c || forgetting()) return false; await c.put(at(file), new Response(b));
      // (let go while it was being written, or the owner has signed out: what comes after the clean-up goes too)
      if (here.has(file) && !forgetting()) return true; await c.delete(at(file)); return false;
    } catch { return false; }
  })();
  keeping.set(file, p); return p;
}
const kept = async (file: string): Promise<boolean> => { try { return !!(await (await store())?.match(at(file))); } catch { return false; } };
/** the browser has them, or this page */
export const hasFile = async (file: string): Promise<boolean> => { await keeping.get(file); return here.has(file) || (await kept(file)); };
/** null — nobody has them any more: the browser has thrown them away */
export async function fileOf(file: string): Promise<Blob | null> {
  await keeping.get(file); try { const r = await (await store())?.match(at(file)); if (r) return await r.blob(); } catch { /* what this page was given, then */ } return here.get(file) ?? null;
}
/** The browser has all of these, kept once more where it has lost one: only so may their message wait in the outbox, where another window or the worker takes it up */
export async function keptAll(files: string[]): Promise<boolean> {
  for (const f of files) { await keeping.get(f); if (await kept(f)) continue; const b = here.get(f); if (!b || !(await keepFile(f, b))) return false; } return true;
}
/** These files are nobody's any more: their message has its answer, or was taken away with them. `host` — what of them is there already goes too (one that a message names stays) */
export function letFiles(files: Pick<Sent, 'file' | 'have'>[], host = false): void {
  for (const f of files) { here.delete(f.file); keeping.delete(f.file); void store().then((c) => c?.delete(at(f.file))).catch(() => {}); if (host && f.have) void uploadApi.drop(f.file).catch(() => {}); }
}

// ---------- on its way to the host
/** A try with no answer in this time counts as one that had none: a connection that hangs would hold every file and message after it */
export const within = <T>(p: Promise<T>, ms: number): Promise<T> => new Promise((ok, no) => { const c = setTimeout(() => no(new OfflineError()), ms); p.then(ok, no).finally(() => clearTimeout(c)); });
export const LOST = () => t('own.lostFile');
/** a refusal of the page's own, as those of the service are thrown */
export const refusedHere = (why: string, words: string): Refused => Object.assign(new Error(words), { why, body: { error: words, why } });
/** One step of file `f` of the host, for whoever carries it. How much is there already the host says itself (`asked` — it has said so): then a piece goes, from there on. Its answer, as far as the file has come by it; thrown: a refusal with
 *  its code (`why`), or — without one — no word was heard of it */
export async function step(f: Pick<Sent, 'file' | 'size'>, have: number, asked: boolean, b: Blob): Promise<number> {
  let a: Upload;
  try {
    // (the piece is read here: a file that was moved or written anew since it was chosen cannot be, and as the body of a request it would look like a lost network)
    if (have && !asked) a = await within(uploadApi.have(f.file), 30_000);
    else { const bit = await b.slice(have, have + FILE_SIZE.piece).arrayBuffer().catch(() => { throw refusedHere('lost_file', LOST()); }); a = await within(uploadApi.piece(f.file, have, f.size, new Blob([bit])), 30_000 + FILE_SIZE.piece / 20); }
    if (typeof a?.have !== 'number') throw new Error('no word of the file in the answer');
  // (a 404 with no code is a service from before the files, put back under the page: it has no such address, and waiting brings none)
  } catch (e) { throw (e as { status?: number }).status === 404 && !(e as Refused).why ? refusedHere('not_ready', t('own.notReady')) : e; }
  return a.whole ? f.size : Math.max(0, Math.min(a.have, f.size - 1));
}

// ---------- the field: what is chosen and not sent outlives a reload, as the text does (rooms/kept.ts). One record for a room, among the drafts, which go when he signs out
const FIELD = 'agents.draft.files:';
export function fieldOf(room: string): Chosen[] { try { return chosen(JSON.parse(localStorage.getItem(FIELD + room) ?? '[]')); } catch { return []; } }
const chosen = (v: unknown): Chosen[] => (Array.isArray(v) ? (v as Partial<Chosen>[]).slice(0, 60) : []).flatMap((x) => (x && typeof x.file === 'string' && ID.test(x.file) && typeof x.name === 'string' && Number.isSafeInteger(x.size) ? [{ file: x.file, name: x.name, mime: typeof x.mime === 'string' ? x.mime : '', size: x.size!, shown: x.shown === true, have: Number.isSafeInteger(x.have) ? x.have! : 0, bad: BAD.includes(x.bad as string) ? x.bad! : '', data: '', url: '' }] : []));
/** Written down before the bytes are kept: `tidyFiles` of another window reads the names after the bytes */
export function keepField(room: string, files: (Sent & { bad?: string })[]): void { put(FIELD + room, files.map(({ file, name, mime, size, shown, have, bad }) => ({ file, name, mime, size, shown, have, ...(bad ? { bad } : {}) }))); }
function put(key: string, l: unknown[]): void { try { if (forgetting()) return; if (!l.length) localStorage.removeItem(key); else localStorage.setItem(key, JSON.stringify(l)); } catch { /* the device keeps nothing */ } }
/** …and the messages the outbox does not have: on their way into it — their files are being copied on this device —, or of this page alone, for the device has no room for them. By the message's own number: one that has gone all the same is
 *  known by it when the app is opened again, and is not brought back */
export interface Held { rid: string; text: string; files: Sent[] }
const HELD = 'agents.draft.held:';
export function keepHeld(room: string, l: Held[]): void { put(HELD + room, l.map(({ rid, text, files }) => ({ rid, text, files }))); }
export function heldOf(room: string): Held[] {
  try { const l = JSON.parse(localStorage.getItem(HELD + room) ?? '[]') as Partial<Held>[]; return (Array.isArray(l) ? l.slice(0, 60) : []).flatMap((x) => (typeof x?.rid === 'string' && typeof x.text === 'string' ? [{ rid: x.rid, text: x.text, files: chosen(x.files).map(({ file, name, mime, size, shown, have }) => ({ file, name, mime, size, shown, have })) }] : [])); } catch { return []; }
}
const kinds = [FIELD, HELD], fields = (): string[] => { try { return [...new Set(Object.keys(localStorage).flatMap((k) => kinds.filter((x) => k.startsWith(x)).map((x) => k.slice(x.length))))]; } catch { return []; } };
/** the rooms with such messages, as the last page has left them */
export const heldRooms = (): string[] => fields().filter((id) => heldOf(id).length);
/** `ids` — the rooms there are: the field of any other is of one that was deleted elsewhere */
export function fieldsOnly(ids: string[]): void { for (const id of fields()) if (!ids.includes(id)) { keepField(id, []); keepHeld(id, []); } }
// …and that of a chat of a workspace, by the key of its draft (codeDrafts.svelte.ts)
/** `path` — the file lies in the workspace already: it is one of a message that is written anew */
export interface ChatFile extends Chosen { path: string }
/** "Send" was pressed, and the message has not gone yet: what it says — another window may write something else in the same field —, how many pictures it has in
 *  itself — they are kept nowhere —, and the skills that go with it: by their names, with those the engine will have read by then (`sent`), and which engine that
 *  is (`to`, `at`: Chat.svelte `skillSentTo`) */
export interface Pressed { text: string; pictures: number; skills: { names: string[]; sent: string[]; to: string; at: number } | null; /** what was typed behind it since */ next: string; /** it was the edit of a message */ edit: boolean }
export interface ChatField { files: ChatFile[]; pressed: Pressed | null; /** when it was changed last (ms) */ at: number }
const CHAT = 'agents.draft.cfiles:', SENT = 'agents.draft.cpressed:', TEXT = 'agents.draft.', of = (key: string, what = CHAT): string => what + key.slice(TEXT.length), strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x) => typeof x === 'string') : []);
/** …the message that waits has a record of its own: what is put into the same field of another window of the app does not write over it. Whoever has it — wrote it down, or read it as the app was opened — takes it away */
const has = new Set<string>();
export function chatField(key: string): ChatField { const w = read(of(key, SENT)); if (!w.pressed) return read(of(key)); has.add(key); return w; }
function read(at: string): ChatField {
  try {
    const v = JSON.parse(localStorage.getItem(at) ?? 'null') as { files?: unknown; pressed?: Partial<Pressed>; at?: unknown } | null, l = (Array.isArray(v?.files) ? v!.files : []) as { file?: unknown; path?: unknown }[], p = v?.pressed, s = p?.skills;
    return { files: chosen(l).map((f) => { const at = l.find((x) => x?.file === f.file)?.path; return { ...f, path: typeof at === 'string' && at.startsWith('/') ? at : '' }; }),
      pressed: p && typeof p.text === 'string' ? { text: p.text, pictures: Number(p.pictures) || 0, skills: s && strings(s.names).length ? { names: strings(s.names), sent: strings(s.sent), to: String(s.to ?? ''), at: Number(s.at) || 0 } : null, next: typeof p.next === 'string' ? p.next : '', edit: p.edit === true } : null, at: Number(v?.at) || 0 };
  } catch { return { files: [], pressed: null, at: 0 }; }
}
export function keepChatField(key: string, files: ChatFile[], pressed: Pressed | null): void {
  try {
    if (forgetting()) return; const waits = !!pressed && files.length > 0, at = of(key, waits ? SENT : CHAT), ended = !waits && has.delete(key); if (ended) localStorage.removeItem(of(key, SENT));
    // (what another window has put into the field meanwhile stays written down: chatFiles.svelte.ts `went` brings it back)
    if (waits && !has.has(key)) { has.add(key); if (read(of(key)).files.every((x) => files.some((f) => f.file === x.file))) localStorage.removeItem(of(key)); }
    if (!files.length) return ended ? undefined : localStorage.removeItem(at);
    const is = JSON.stringify({ files: files.map(({ file, name, mime, size, shown, have, bad, path }) => ({ file, name, mime, size, shown, have, ...(bad ? { bad } : {}), ...(path ? { path } : {}) })), ...(pressed ? { pressed } : {}) }).slice(0, -1);
    // (read and written as it was is no change)
    if (!localStorage.getItem(at)?.startsWith(`${is},"at":`)) localStorage.setItem(at, `${is},"at":${Date.now()}}`);
  } catch { /* the device keeps nothing */ }
}
/** the chats whose field has files, by the keys of their drafts */
export const chatFields = (): string[] => { try { return [...new Set(Object.keys(localStorage).flatMap((k) => [CHAT, SENT].filter((x) => k.startsWith(x)).map((x) => TEXT + k.slice(x.length))))]; } catch { return []; } };
/** …and all that a field has: what waits, and what was put in beside it */
const filesOf = (key: string): ChatFile[] => [CHAT, SENT].flatMap((x) => read(of(key, x)).files);
/** Its chat is there no more */
export function forgetField(key: string): void { try { has.delete(key); for (const x of [CHAT, SENT]) localStorage.removeItem(of(key, x)); } catch { /* the device keeps nothing */ } }
/** At the start of the app: the bytes that neither a message nor a field names go. (The fields are read twice: a message may go back into its field while the outbox is read.) `outbox` fails when the browser does not give it: then all of them stay */
export async function tidyFiles(outbox: () => Promise<string[]>): Promise<void> {
  try {
    const c = await store(); if (!c) return; const keys = await c.keys(), named = new Set<string>(), look = () => { for (const id of fields()) for (const f of [...fieldOf(id), ...heldOf(id).flatMap((x) => x.files)]) named.add(f.file); for (const k of chatFields()) for (const f of filesOf(k)) named.add(f.file); }; if (!keys.length) return;
    look(); for (const f of await outbox()) named.add(f); look(); for (const k of keys) if (!named.has(new URL(k.url).pathname.split('/').pop()!)) await c.delete(k);
  } catch { /* the next start */ }
}

// ---------- how far a file is: told by whoever sends it, after every piece — this page, another window, the worker
const taps = new Set<(file: string, have: number) => void>(); let line: BroadcastChannel | null | undefined;
function wire(): BroadcastChannel | null {
  if (line !== undefined) return line; line = typeof BroadcastChannel === 'undefined' ? null : new BroadcastChannel(FILES);
  // (without a file: something has become of a message — whoever shows it looks into the outbox again)
  if (line) line.onmessage = (e) => { const m = e.data as { file?: unknown; have?: unknown; field?: FieldWord } | null; if (m?.field) for (const f of words) f(m.field); else if (typeof m?.file === 'string' && typeof m.have === 'number') hear(m.file, m.have); else window.dispatchEvent(new CustomEvent('agents:outbox')); }; return line;
}
const hear = (file: string, have: number) => { for (const f of taps) f(file, have); };
export function progress(file: string, have: number): void { hear(file, have); wire()?.postMessage({ file, have }); }
export const changed = (): void => wire()?.postMessage({});
export function onProgress(f: (file: string, have: number) => void): () => void { wire(); taps.add(f); return () => { taps.delete(f); }; }
/** …and what has become of a message in the field of a chat, for the other windows of the app: one that was opened behind the press has the same field, and waits as well */
export interface FieldWord { key: string; text: string; files: string[]; how: 'sent' | 'back' }
const words = new Set<(m: FieldWord) => void>();
export const tellField = (m: FieldWord): void => wire()?.postMessage({ field: m });
export function onField(f: (m: FieldWord) => void): void { wire(); words.add(f); }
