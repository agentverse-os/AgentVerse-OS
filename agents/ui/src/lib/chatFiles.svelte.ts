// The files of a message in a chat of a workspace. They go to the host as soon as they are chosen, in pieces, by the one sender of all files (outbox.ts `fields`).
// "Send" with a file in the field is a press that waits: when the last of them is there the service lays them in the directory of the chat and says where, and the
// message goes with their paths behind the owner's words (chatFence.ts) — by the way every message goes: the edit of a message, the queue of a chat at work, the
// host's inbox of a bot, the prompt. It goes from here, whichever chat is on the screen, and after the app was opened anew too; an open chat is only told of it.
//
// **Once, and whole.** What goes is what stood in the field at the press: a change of it calls the message back. One window of the app at a time has a message in its hands (a lock), and tells the others what has become of it. An answer that
// was lost, a page that was shut in between: the service says that these files lay there already, and then the chat is asked whether this very message stands in it. Nothing here goes into the outbox: a message waits in its field until it has gone.
import { agents, api, TimeoutError, told as toldBy, type Bot } from './api';
import { WS_DOWN, WS_NO_WORD } from './i18n/said';
import { upOf, type Place } from './answerLook.svelte';
import { againWords, entryOf, isOpen } from './botInbox';
import { spendRefusal, stopWhy } from './botLimits';
import { liveIds } from './botThreads';
import { engineNextOf } from './engineNext';
import { namesOf, withFiles, type SentFile } from './chatFence';
import { codeDraft, draftSig, inField, keepFiles, letGo, openDrafts, takeOut, type Draft, type FieldFile, type Waiting } from './codeDrafts.svelte';
import { oneLine, randomKey, unheard, type Refused } from './flowsLite';
import { t } from './i18n';
import { carryFiles, fields, listOutbox, waitedSince, type Load } from './outbox';
import { forgetting } from './ownerData';
import { FILE_SIZE, ROOM_SIZE, loadRooms, roomNo, roomRefusal, type Term } from './roomsLite';
import { keepSkills, skillsBlock, skillsOf } from './skillsNote';
import { actions, asleep, data, msg, picturesByWord, titleOf, ui } from './state.svelte';
import { toast } from './toast.svelte';
import { lookAt } from './wsFolders';
import { chatField, chatFields, chosenOf, forgetField, keepFile, letFiles, onField, onProgress, tellField, within, type Given, type Pressed } from './uploads';

/** the service has this: without it the field takes pictures alone, as before. (Not known yet — the app was opened without a network —: a file is taken, and waits. That the service has it not is said by `unfit`) */
export const takesFiles = (): boolean => data.knows('chat_files') !== false;
const PRE = 'agents.draft.', placeOf = (key: string) => { const at = key.indexOf(':'); return { ws: key.slice(PRE.length, at), id: key.slice(at + 1) }; };

// ---------- the field
/** it has to go to the host still */
const due = (f: FieldFile): boolean => !f.path && !f.bad && !f.no && f.have < f.size;
/** (…those of a draft that stands behind an edit too: it comes back) */
const dueOf = (d: Draft): FieldFile[] => [...d.files, ...(d.beforeEdit?.files ?? [])].filter(due);
let line: Promise<unknown> = Promise.resolve();
/** Files are chosen: they stand in the field in the order they were given — a photograph takes its time to grow smaller, and what is let go meanwhile waits for it —, one that does not fit in red */
export function attach(key: string, l: Given[]): Promise<void> {
  const d = codeDraft(key); d.readingImages++; if (![...openDrafts()].some(([, x]) => dueOf(x).length)) net.lost = false;
  const mine = line.then(async () => { for (const x of l) { const { file, bytes } = await chosenOf(x); d.files.push(inField({ ...file, path: '' })); if (bytes) void keepFile(file.file, bytes); } });
  line = mine.catch(() => {}); return mine.catch((e) => void toast(msg(e), 'bad')).finally(() => { d.readingImages--; carryFiles(); });
}
/** The files of a message that is written anew, or was taken out of the queue, stand in the field in place of what was there: they lie in the workspace, and stay there. One that is gone from it says so: the agent would look for it in vain */
export function laidBefore(key: string, l: SentFile[], at: Place): void {
  const d = codeDraft(key); d.files = l.map((f) => ({ file: randomKey(), name: f.name, mime: '', size: f.size, shown: false, have: f.size, bad: '', path: f.path, no: null }));
  for (const f of d.files) void lookAt(at.ws, f.path, at.dir, Date.now()).then((x) => { if (x === null || x?.dir) f.bad = 'gone'; }, () => { /* the workspace does not say: it goes as it is */ });
}
export { namesOf };
/** The pictures a message was to have in itself stand in the field as files: its engine takes none. (In one step: a message that waits goes on waiting) */
export function asFiles(key: string): void {
  const d = codeDraft(key), w = d.waits;
  for (const im of d.images) { const b = new Blob([Uint8Array.from(atob(im.data), (c) => c.charCodeAt(0))], { type: im.type }), file = randomKey(); d.files.push({ file, name: im.name.normalize('NFC'), mime: im.type, size: b.size, shown: true, have: 0, bad: b.size > FILE_SIZE.one ? 'big' : '', path: '', no: null }); void keepFile(file, b); }
  d.images = []; if (w) { w.images = []; w.pictures = 0; w.files = d.files.map((f) => f.file); keepFiles(key, d); } carryFiles();
}
/** (by its number, not by its place: the second press of a hurried finger would take the next one) */
export function detach(key: string, file: string): void { const d = codeDraft(key), i = d.files.findIndex((f) => f.file === file); if (i >= 0) away(d.files.splice(i, 1)); }
/** (the host is told of all of them: the answer of a first piece may have been lost) */
const away = (l: FieldFile[]) => letFiles(l.filter((f) => !f.path).map((f) => ({ ...f, have: 1 })), true);
export function detachAll(key: string): void { away(codeDraft(key).files.splice(0)); }
/** Why what stands in the field cannot go as it is; '' — it can. Said before the press: the service would refuse it, and a phone would have sent all of it for that */
export function unfit(d: Draft): string {
  if (d.files.some((f) => !f.path) && data.knows('chat_files') === false) return t('rm.r.not_ready');
  if (d.files.some((f) => f.bad)) return t('rm.fl.fix'); if (d.files.length > ROOM_SIZE.files) return t('rm.fl.many', { max: ROOM_SIZE.files });
  return d.files.reduce((n, f) => n + (f.path ? 0 : f.size), 0) > FILE_SIZE.all ? t('rm.fl.heavy') : '';
}
/** how much of them is on the host, of a hundred */
export function farOf(l: FieldFile[]): number { const own = l.filter((f) => !f.path && !f.bad), all = own.reduce((n, f) => n + f.size, 0); return all ? Math.floor((own.reduce((n, f) => n + Math.min(f.have, f.size), 0) / all) * 100) : 100; }
/** Something of them waits for the network */
class Net { lost = $state(false); }
export const net = new Net();

// ---------- on their way to the host: outbox.ts carries them
const found = (file: string): FieldFile | undefined => { for (const [, d] of openDrafts()) { const f = [...d.files, ...(d.beforeEdit?.files ?? [])].find((x) => x.file === file); if (f) return f; } return undefined; };
fields.offline = (yes) => { net.lost = yes; };
fields.loads = () => [...openDrafts()].filter(([, d]) => dueOf(d).length).map(([key, d]): Load => ({
  id: `chat:${key}`, to: `chat:${key}`, waits: net.lost, due: () => dueOf(d), away: () => true, whole: () => wake(),
  far: async (file, have) => { const f = found(file); if (f) f.have = have; return !!f; },
  no: async (x, e) => { const f = found(x.file), no = roomNo(e); if (f && (e as Refused).why === 'lost_file') f.bad = 'gone'; else if (f) f.no = { words: roomRefusal(e), room: no?.why === 'full' && 'of' in no ? no : null }; if (f) stays(key, f.no?.words ?? t('rm.fl.fix')); return true; },
}));
/** "Retry" of files the host had no room for, or refused */
export function anew(key: string): void { for (const f of codeDraft(key).files) f.no = null; carryFiles(); }
/** "Delete old files": asked as in a room (rooms/files.ts), then whatever had no room goes by itself */
export async function freeOld(days: Term): Promise<void> {
  try { await loadRooms(); const { askFree } = await import('./rooms/files'); if (await askFree(days)) for (const [key, d] of openDrafts()) if (d.files.some((f) => f.no?.room)) anew(key); } catch (e) { toast(msg(e), 'bad'); }
}

// ---------- the message
/** An open chat, for its message: whether nothing stands in its way — a choice of engine that is not made yet —, and that it has gone */
export interface View { ready: () => Promise<boolean>; went: () => void }
const views = new Map<string, View[]>();
export function shows(key: string, v: View): () => void { views.set(key, [...(views.get(key) ?? []), v]); return () => { views.set(key, (views.get(key) ?? []).filter((x) => x !== v)); setTimeout(() => tellDown(key), 300); }; }
const viewOf = (key: string): View | undefined => views.get(key)?.at(-1);
/** What the workspace does that a message with files waits for (`cf.w.…`), by the tree; '' — it takes them */
export const downOf = (ws: string): '' | 'stands' | 'starts' | 'silent' => ({ down: 'stands', starts: 'starts', silent: 'silent' } as const)[upOf(ws) as 'down'] ?? '';
/** The chats of a workspace that stands, or does not answer, are not on the screen, and its field with the way to start it is not either: said then in a word of its own, once for a message (as answerLook.svelte.ts `sayDown`) */
const told = new WeakSet<Waiting>();
function tellDown(key: string): void {
  const w = codeDraft(key).waits, { ws } = placeOf(key); if (!w || viewOf(key) || told.has(w) || (w.how !== 'stands' && w.how !== 'silent')) return; told.add(w);
  toast(`${titled(key)}: ${t(`cf.w.${w.how}`)}`, 'info', data.project(ws)?.kind === 'host' ? undefined : { label: t('panel.start'), run: () => void actions.startWorkspace(ws) });
}

/** "Send", with a file in the field: it waits for them and goes by itself. One press is one message, however many there are */
export function press(key: string, skills: Pressed['skills']): void {
  const d = codeDraft(key); if (d.waits || d.sending || unfit(d)) return; d.error = ''; for (const f of d.files) f.no = null;
  pressed.set(key, Date.now());
  d.waits = { text: d.text, pictures: d.images.length, skills, images: [...d.images], files: d.files.map((f) => f.file), edit: d.editing, how: d.files.some(due) ? 'files' : 'laying' }; if (d.images.length) hasThem(key, d); keepFiles(key, d); carryFiles(); void go(key);
}
/** Pictures of a message are in the memory of its window alone. As long as that is open and the message waits, it holds a lock: another window, which has the words and the files, waits for it, and does not say that the pictures are lost */
const PICTURES = 'agents-pictures:';
function hasThem(key: string, d: Draft): void { const w = d.waits; void navigator.locks?.request(PICTURES + key, async () => { while (d.waits && d.waits === w) await nap(400); }).catch(() => {}); }
/** "Do not send": it stands in the field as it was, and its files go on. (Not while it is being sent: then it has gone, or comes back with the reason) */
export function callBack(key: string): void { const d = codeDraft(key), w = d.waits; if (!w || w.how === 'going') return; letGo(d); keepFiles(key, d); tellField({ key, text: w.text, files: [...w.files], how: 'back' }); }

/** `doubt` — a message was sent, or may have been before the app was opened anew, and no word of it has come: when (ms, by a clock nobody sets); `hung` — the core had taken its request and said nothing for half a minute */
const doubt = new Map<string, number>(), hung = new Set<string>(), SETTLES = 5000;
const RETRY = 10_000, SELDOM = 60_000, moving = new Set<string>(), more = new Set<string>(), tries = new Map<string, number>(), timers = new Map<string, ReturnType<typeof setTimeout>>();
const nap = (ms: number) => new Promise<void>((ok) => setTimeout(ok, ms));
/** Nothing was heard, or its workspace stands: tried again after a while, and when the app hears that something has come up (`wake`) */
function later(key: string, ms = 0): void { const n = (tries.get(key) ?? 0) + 1; tries.set(key, n); clearTimeout(timers.get(key)); timers.set(key, setTimeout(() => void go(key), ms || (n > 6 ? SELDOM : RETRY))); }
/** The network, the service or a workspace is back (App.svelte), or the last file is on the host: whatever waits is looked at */
export function wake(): void { if (begun) for (const [key, d] of openDrafts()) if (d.waits) { tries.delete(key); void go(key); } }
/** what was sent of a message, until its answer has come; a message the feed has shown standing in its chat meanwhile */
const sentAs = new Map<string, string>(), arrived = new WeakSet<Waiting>();
/** Its chat has got a message, by the feed. When it is this very one, that is the answer: whatever has become of the request itself, there is nothing to ask */
export function seen(key: string, content: unknown, seq: number): void { const w = codeDraft(key).waits, s = sentAs.get(key); if (w && s && seq > (w.edit?.seq ?? 0) && textOf(content).startsWith(s)) { arrived.add(w); void go(key); } }
async function go(key: string): Promise<void> {
  if (moving.has(key)) { more.add(key); return; } moving.add(key); clearTimeout(timers.get(key)); const run = () => moves(key);
  try { do { more.delete(key); if (navigator.locks) await navigator.locks.request(`agents-chat:${key}`, run); else await run(); } while (more.has(key)); } catch { later(key); } finally { moving.delete(key); }
}
/** One look at the message of a field: a step further, or what it waits for */
async function moves(key: string): Promise<void> {
  const d = codeDraft(key), w = d.waits, { ws, id } = placeOf(key), mine = () => d.waits === w; if (!w || forgetting()) return;
  if (arrived.has(w)) { over(key); return went(key, d, w); }
  if (w.pictures > w.images.length) { if ((await navigator.locks?.query())?.held?.some((l) => l.name === PICTURES + key)) return later(key, 1500); if (!mine()) return; d.error = t('cf.noPictures'); return stays(key, d.error); }
  const no = unfit(d) || d.files.find((f) => f.no)?.no?.words; if (no) return stays(key, no); if (d.files.some(due)) { w.how = 'files'; return; }
  const down = downOf(ws); if (down === 'stands' || down === 'starts') { w.how = down; tellDown(key); return later(key); }
  // (what was sent a moment ago may not stand in the chat yet: it is not looked for before it can be there)
  const rest = (doubt.get(key) ?? -SETTLES) + SETTLES - performance.now(); if (rest > 0) return later(key, rest);
  // (what he wrote to this chat before it, with no network, goes before it)
  if ((await listOutbox()).some((x) => !x.room && !x.error && x.project === ws && x.session === id)) { if (mine()) w.how = 'behind'; return later(key, 1000); } if (!mine()) return;
  const v = viewOf(key); if (v && !(await v.ready())) return later(key, 1500); if (!mine()) return;
  const own = d.files.filter((f) => !f.path); w.how = 'laying';
  try {
    // (its engine may be another one by now, and take no pictures)
    if (w.images.length && !(await seesPictures(ws, id))) { if (mine()) asFiles(key); return; }
    const a = own.length ? await lay(ws, id, own, mine) : { again: false, files: [] }; if (!a || !mine()) return;
    // (a picture has become a file meanwhile — its engine is another one now —: that has to go to the host first)
    if (d.files.some((f) => !f.path && !own.includes(f))) { more.add(key); return; } const by = new Map(a.files.map((f) => [f.file, f]));
    const laid = d.files.map((f): SentFile => { const x = by.get(f.file); return x ? { name: x.name, path: x.path, size: x.size } : { name: f.name, path: f.path, size: f.size }; });
    const again = a.again || doubt.has(key), quiet = hung.has(key); w.how = 'going'; d.sending = true; doubt.set(key, performance.now()); await send(key, w, laid, again, quiet); over(key); went(key, d, w);
  } catch (e) { if (mine()) refused(key, d, w, e); } finally { d.sending = false; }
}
const over = (key: string) => { doubt.delete(key); hung.delete(key); tries.delete(key); sentAs.delete(key); };
async function seesPictures(ws: string, id: string): Promise<boolean> { const { info, caps } = await api.sessionGet(ws, id), next = engineNextOf(info); return next ? !picturesByWord(next.agent) : caps ? caps.features?.images !== false : !picturesByWord(info.agent); }
/** The files are laid in the directory of the chat: where each of them lies. A workspace may take its time, and the service answers in between; null — the message was called back meanwhile */
async function lay(ws: string, id: string, l: FieldFile[], mine: () => boolean) {
  for (;;) { const a = await within(agents.chatFiles(ws, id, l.map(({ file, name }) => ({ file, name }))), 60_000); if ('files' in a) return a; if (!mine()) return null; await nap(300); }
}

/** a number of a text: the same text, the same number */
function hash(s: string): string { let a = 0xdeadbeef, b = 0x41c6ce57; for (let i = 0; i < s.length; i++) { const c = s.charCodeAt(i); a = Math.imul(a ^ c, 2654435761); b = Math.imul(b ^ c, 1597334677); } return (a >>> 0).toString(36) + (b >>> 0).toString(36); }
const botOf = (ws: string, id: string): Bot | undefined => (data.hasInbox() ? data.bots.find((b) => b.workspace === ws && liveIds(b).has(id)) : undefined);
const textOf = (c: unknown): string => (typeof c === 'string' ? c : Array.isArray(c) ? c.filter((b) => b?.type === 'text').map((b) => String(b.text ?? '')).join('\n') : '');
/** This very message stands in the chat, or waits in its queue: the folder of its files is no other message's, and it says what this one says. (The service puts a note of its own behind some.) `behind` — the message it is written in place of */
async function stands(ws: string, id: string, said: string, folder: string, queued: { content: unknown }[], behind: number): Promise<boolean> {
  if (queued.some((q) => textOf(q.content).startsWith(said))) return true;
  const l = (await api.sessionsSearch(ws, folder)).sessions?.find((s) => s.session === id)?.hits ?? [];
  for (const h of l.slice(-5).reverse()) if (h.seq && h.seq > behind && textOf((await api.sessionEvent(ws, id, h.seq)).content).startsWith(said)) return true; return false;
}
/** When the message was pressed: what was said in the chat while it waited for its files the owner has not seen. One that outlived the page has waited nobody knows how long */
const pressed = new Map<string, number>(), waitedFor = (key: string): number => (pressed.has(key) ? waitedSince(pressed.get(key)!) : 7 * 86_400_000);
/** …the refusals of a bot's inbox that ended a number: the next press is a new message */
const ended = new Map<string, number>();
async function send(key: string, w: Waiting, laid: SentFile[], again: boolean, quiet: boolean): Promise<void> {
  const { ws, id } = placeOf(key), skills = w.skills ? skillsBlock(w.skills.names, (await agents.skills()).skills) : '', words = w.text.trim() || namesOf(laid), said = withFiles(skills ? `${skills}\n---\n${words}` : words, laid);
  const content = [...w.images.map((im) => ({ type: 'image', source: { type: 'base64', media_type: im.type, data: im.data } })), { type: 'text', text: said }], folder = laid.at(-1)!.path.split('/').at(-2)!, bot = w.edit ? undefined : botOf(ws, id);
  sentAs.set(key, said); if (bot && (await toBot(bot, id, w, content, waitedFor(key)))) return;
  const { info } = await api.sessionGet(ws, id); if (again && (await stands(ws, id, said, folder, info.queued ?? [], w.edit?.seq ?? 0))) return;
  // (it may be taken still: the owner looks for himself, as with any message)
  if (quiet) throw Object.assign(new Error(t('cmp.sendUnconfirmed')), { said: true, status: 409 });
  if (w.edit) { await within(api.sessionEdit(ws, id, { seq: w.edit.seq, content }, waitedFor(key)), 120_000); return; }
  if (['starting', 'working', 'waiting'].includes(info.status) || (info.waits_for === 'slot' && info.status === 'idle')) { await api.sessionQueue(ws, id, content, waitedFor(key)); return; }
  // (as the field does it: a chat asleep is woken by the message itself, one that goes to another engine with it is not brought back on the one it leaves)
  if (!asleep(info) && !info.engine_next && (info.status === 'exited' || info.status === 'error' || info.alive === false)) { await within(api.sessionCreate(ws, { resume: id }), 120_000); for (let i = 0; i < 20 && !(await api.sessionGet(ws, id)).info.alive; i++) await nap(500); }
  // (the owner's word does not overtake what waits for the end of a limit: it stands behind it)
  const r = (await api.sessionPrompt(ws, id, content, waitedFor(key))) as { waits_for?: unknown } | undefined; if (r?.waits_for === 'host_limit') toast(t('hl.said.behind'), 'info');
}
/** A chat of a bot: the host's inbox, under a number of the message's own — sent again it is the same record. False — the service has no such inbox */
async function toBot(bot: Bot, id: string, w: Waiting, content: unknown[], waited: number): Promise<boolean> {
  const sig = draftSig(w.text, w.images, w.files), rid = `files-${hash(sig)}-${ended.get(sig) ?? 0}`;
  try {
    const raw = await within(agents.botInboxSend(bot.id, { chat: id, content, request_id: rid, ...(waited ? { waited } : {}) }), 60_000 + w.images.reduce((n, im) => n + im.data.length, 0) / 20), e = entryOf(raw); if (e) data.noteInbox(e); else void data.loadBotInbox(bot.id);
    if (e && (raw as { again?: unknown }).again === true && !isOpen(e) && e.state !== 'delivered') { ended.set(sig, (ended.get(sig) ?? 0) + 1); throw Object.assign(new Error(againWords(e)), { said: true, status: 409 }); }
    return true;
  } catch (e) { if ((e as { status?: number }).status === 404 && msg(e) === 'HTTP 404') { data.noInboxRoute(); return false; } throw Object.assign(e as object, { inbox: true }); }
}

const titled = (key: string): string => { const { ws, id } = placeOf(key), n = titleOf({ project: ws, kind: 'session', id }); return n === '…' ? data.bots.find((b) => b.workspace === ws && liveIds(b).has(id))?.name ?? ws : n; };
function went(key: string, d: Draft, w: Waiting): void {
  const { id } = placeOf(key), s = w.skills; if (s) keepSkills(id, { selected: skillsOf(id).selected, sent: [...new Set([...s.sent, ...s.names])], to: s.to, at: s.at });
  const word = { key, text: w.text, files: [...w.files], how: 'sent' as const }; d.error = ''; letFiles(takeOut(d, w)); letGo(d); keepFiles(key, d); tellField(word);
  // (what another window has put into this field meanwhile: it stood behind the message)
  const left = chatField(key).files.filter((f) => !w.files.includes(f.file) && !d.files.some((x) => x.file === f.file)); if (left.length) { d.files.push(...left.map(inField)); carryFiles(); }
  const v = viewOf(key); if (v) v.went(); else { toast(t('cf.went', { chat: titled(key) }), 'info'); void data.loadWs(); }
}
/** The message stays in the field, for the reason `why`; `gone` — its chat is there no more: his words are all that can be had of it */
function stays(key: string, why: string, gone = false): void {
  const d = codeDraft(key); if (!d.waits) return; letGo(d); keepFiles(key, d); const { ws, id } = placeOf(key), words = d.text;
  if (!viewOf(key)) toast(t('cf.notSent', { chat: titled(key), why }), 'bad', !gone ? { label: t('rq.call.open'), run: () => ui.openPushed(ws, id) } : words.trim() ? { label: t('cf.copy'), run: () => void navigator.clipboard?.writeText(words).catch(() => {}) } : undefined);
}
/** What came in place of an answer: something it waits for, or a refusal */
function refused(key: string, d: Draft, w: Waiting, e: unknown): void {
  const no = roomNo(e), why = (e as Refused).why, words = msg(e);
  // (a file is not whole there after all — it had lain there for two days, or was cleaned away in the workspace since —: it is brought once more)
  if (no?.why === 'upload') { const f = d.files.find((x) => x.file === no.file); if (f && (tries.get(key) ?? 0) < 5) { f.have = Math.min(no.have, f.size - 1); w.how = 'files'; tries.set(key, (tries.get(key) ?? 0) + 1); return carryFiles(); } }
  const how = why === 'stands' || WS_DOWN.test(toldBy(e)) ? 'stands' : why === 'silent' || WS_NO_WORD.test(toldBy(e)) ? 'silent' : e instanceof TimeoutError || unheard(e) ? 'offline' : null;
  if (e instanceof TimeoutError) hung.add(key); if (how) { w.how = how; tellDown(key); return later(key); } over(key);
  const said = (e as { said?: boolean }).said, spent = said ? null : spendRefusal(e, w.edit ? 'hl.r.edit' : 'hl.r.message');
  d.error = said ? words : w.how === 'laying' ? (why === 'no_space' || why === 'gone_chat' ? t(`cf.r.${why}`) : !why && (e as Refused).status === 404 ? t('rm.r.not_ready') : roomRefusal(e)) : (e as { inbox?: boolean }).inbox ? t('ib.refused', { why: stopWhy(e) ?? oneLine(words, 300) }) : spent ?? `${t('cmp.sendFailed')} ${words.replace(/^agentd: \d{3} — /, '')}`;
  stays(key, d.error, why === 'gone_chat');
}

// ---------- the other windows of the app, and the app opened anew
onProgress((file, have) => { const f = found(file); if (!f || have <= f.have) return; f.have = have; if (have === f.size) wake(); });
onField((m) => {
  const d = [...openDrafts()].find(([k]) => k === m.key)?.[1]; if (!d || d.editing || !m.files.length || !m.files.every((x) => d.files.some((f) => f.file === x))) return;
  if (m.how === 'back') { if (d.waits && d.waits.how !== 'going') letGo(d); } else { takeOut(d, { text: m.text, images: [], files: m.files, edit: null }); letGo(d); d.error = ''; }
});
let begun = false;
/** The app has begun, and the service is known to have this: what stands in the fields goes on, and a message that waited waits again */
export function begin(): void {
  if (begun) return; begun = true;
  for (const key of chatFields()) if (codeDraft(key).waits) doubt.set(key, performance.now() - SETTLES);
  carryFiles(); wake();
}
/** The workspaces as they are now: what stood in the field of a chat that was deleted goes, with its files — once it has lain there for a day: a list may be short for a moment */
export function chatsOnly(): void {
  if (data.wsOffline || !data.botsLoaded) return;
  for (const key of chatFields()) {
    if (Date.now() - chatField(key).at < 86_400_000) continue; const { ws, id } = placeOf(key), p = data.project(ws); if (!p || p.status !== 'running' || p.reachable === false || !p.sessions.length || p.sessions.some((s) => s.id === id) || data.bots.some((b) => b.workspace === ws && liveIds(b).has(id))) continue;
    const d = codeDraft(key); letGo(d); detachAll(key); forgetField(key);
  }
}
